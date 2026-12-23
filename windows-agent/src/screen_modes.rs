//! Temporary resolution changes bound to the selected GDI device. Never update the registry.
use super::{Display, monitors};
use pilot_core::display::{DisplayOutput, ModeRequest, OutputKind};
use serde_json::{Value, json};
use windows::{
    Win32::Graphics::Gdi::{
        CDS_TEST, CDS_TYPE, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
        DM_BITSPERPEL, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
        ENUM_DISPLAY_SETTINGS_MODE, EnumDisplaySettingsW,
    },
    core::PCWSTR,
};

type Size = (i32, i32);

fn mode(display: Display, index: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // MONITORINFOEXW provides a null-terminated GDI device name.
    if !display.device.contains(&0) || display.device[0] == 0 {
        return None;
    }
    unsafe {
        EnumDisplaySettingsW(PCWSTR(display.device.as_ptr()), index, &mut mode)
            .as_bool()
            .then_some(mode)
    }
}

fn size(m: DEVMODEW) -> Size {
    (m.dmPelsWidth as i32, m.dmPelsHeight as i32)
}

fn candidates(display: Display, depth: u32) -> impl Iterator<Item = DEVMODEW> {
    (0..4096)
        .map_while(move |i| mode(display, ENUM_DISPLAY_SETTINGS_MODE(i)))
        .filter(move |m| {
            m.dmBitsPerPel == depth
                && (1..=8192).contains(&m.dmPelsWidth)
                && (1..=8192).contains(&m.dmPelsHeight)
        })
}

fn apply(display: Display, mut next: DEVMODEW) -> bool {
    next.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
    let change = |flags| unsafe {
        ChangeDisplaySettingsExW(
            PCWSTR(display.device.as_ptr()),
            Some(&next),
            None,
            flags,
            None,
        ) == DISP_CHANGE_SUCCESSFUL
    };
    change(CDS_TEST) && change(CDS_TYPE(0))
}

fn request(event: &Value, original: Size, modes: &[Size]) -> Option<Size> {
    match ModeRequest::parse(event)? {
        ModeRequest::Restore => Some(original),
        ModeRequest::Set(w, h) => modes.contains(&(w, h)).then_some((w, h)),
    }
}

// Shared by all viewers. A generation invalidates stale input even on an A -> B -> A change.
pub struct Modes {
    pub current: Display,
    output: OutputKind,
    original: Option<DEVMODEW>,
    choices: Vec<Size>,
    pub generation: u64,
}

impl Modes {
    pub fn new(display: Display) -> Self {
        let original = mode(display, ENUM_CURRENT_SETTINGS).filter(|&m| size(m) == display.size);
        let mut choices = vec![display.size];
        if let Some(m) = original {
            choices.extend(candidates(display, m.dmBitsPerPel).map(size));
            choices.sort_unstable_by(|a, b| b.cmp(a));
            choices.dedup();
            choices.truncate(64);
            if !choices.contains(&display.size) {
                *choices.last_mut().unwrap() = display.size;
            }
        }
        Self {
            current: display,
            output: display.kind(),
            original,
            choices,
            generation: 0,
        }
    }

    pub fn packet(&self) -> Value {
        json!({
            "current":self.current.size,
            "output":self.output.name(),
            "pixels":self.current.size,
            "original":self.original.map(size).unwrap_or(self.current.size),
            "modes":self.choices
        })
    }

    pub fn change(&mut self, event: &Value) -> bool {
        let Some(original) = self.original else {
            return false;
        };
        let Some(wanted) = request(event, size(original), &self.choices) else {
            return false;
        };
        let before = self.current;
        if before.verify().is_err() {
            return false;
        }
        if wanted == before.size {
            return true;
        }
        let Some(previous) =
            mode(before, ENUM_CURRENT_SETTINGS).filter(|&m| size(m) == before.size)
        else {
            return false;
        };
        let next = if wanted == size(original) {
            original
        } else {
            let Some(m) = candidates(before, original.dmBitsPerPel)
                .filter(|&m| size(m) == wanted)
                .min_by_key(|m| m.dmDisplayFrequency.abs_diff(original.dmDisplayFrequency))
            else {
                return false;
            };
            m
        };
        if !apply(before, next) {
            return false;
        }
        self.generation += 1;
        // HMONITOR may be recreated. Do not switch to a different output on failure.
        let rebound = || {
            monitors()
                .ok()?
                .into_iter()
                .find(|m| m.device == before.device && m.primary == before.primary)
        };
        // A driver can commit the new mode before EnumDisplayMonitors refreshes.
        for attempt in 0..6 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            if let Some(updated) = rebound().filter(|d| d.size == wanted) {
                self.current = updated;
                return true;
            }
        }
        // Roll back only while our requested mode still owns that output.
        if let Some(updated) = rebound()
            && mode(updated, ENUM_CURRENT_SETTINGS).is_some_and(|m| size(m) == wanted)
        {
            apply(updated, previous);
        }
        if let Some(restored) = rebound().filter(|d| d.size == before.size) {
            self.current = restored;
        }
        false
    }

    pub fn restore(&mut self, lease: u64) {
        if self.generation == lease {
            self.change(&json!({"kind":"resolution","restore":true}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_display_request() {
        let original = (1920, 1080);
        let choices = [original, (1280, 720)];
        let parse = |v| request(&v, original, &choices);
        assert_eq!(
            parse(json!({"kind":"resolution","restore":true})),
            Some(original)
        );
        assert_eq!(
            parse(json!({"kind":"resolution","width":1280,"height":720})),
            Some((1280, 720))
        );
        for bad in [
            json!({"kind":"resolution","width":1280,"height":721}),
            json!({"kind":"resolution","width":4294968576u64,"height":720}),
            json!({"kind":"resolution","width":1280,"height":720,"restore":true}),
            json!({"kind":"resolution","restore":false}),
        ] {
            assert!(parse(bad).is_none());
        }
    }
}

#[test]
#[ignore = "requires an interactive Windows session"]
fn inspect_current_output() {
    let display = super::select(None).unwrap();
    display.verify().unwrap();
    let packet = Modes::new(display).packet();
    assert_eq!(packet["output"], display.kind().name());
    assert_eq!(packet["current"], json!(display.size));
    assert!(
        packet["modes"]
            .as_array()
            .unwrap()
            .contains(&packet["current"])
    );
    println!("output={} current={}", packet["output"], packet["current"]);
}
