use super::{DisplayOutput, OutputKind, unique};
use std::ffi::c_char;

/// Core Graphics identifiers stay local, including on headless transitions.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct MacOutput {
    id: u32,
    vendor: u32,
    model: u32,
    serial: u32,
    primary: u32,
}

impl DisplayOutput for MacOutput {
    fn kind(&self) -> OutputKind {
        // Observed on a headless Mac Studio. Do not infer this from resolution.
        if (self.vendor, self.model, self.serial) == (0x756e6b6e, 0x76697274, 0) {
            OutputKind::Headless
        } else {
            OutputKind::System
        }
    }
    fn replacement(&self, outputs: &[Self], single_at_start: bool) -> Option<usize> {
        let same_panel =
            |d: &Self| (d.vendor, d.model, d.serial) == (self.vendor, self.model, self.serial);
        if let Some(i) = unique(outputs, |d| d.id == self.id && same_panel(d)) {
            return Some(i);
        }
        if self.serial != 0
            && let Some(i) = unique(outputs, same_panel)
        {
            return Some(i);
        }
        let [only] = outputs else { return None };
        (single_at_start
            && self.primary == 1
            && only.primary == 1
            && (self.kind() == OutputKind::Headless || only.kind() == OutputKind::Headless))
            .then_some(0)
    }
}

#[unsafe(no_mangle)]
extern "C" fn dp_mac_output_kind(output: MacOutput) -> *const c_char {
    match output.kind() {
        OutputKind::Headless => c"headless",
        _ => c"system",
    }
    .as_ptr()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_mac_output_replacement(
    original: MacOutput,
    outputs: *const MacOutput,
    count: usize,
    single: u32,
) -> i32 {
    if outputs.is_null() || !(1..=128).contains(&count) {
        return -1;
    }
    // SAFETY: the Swift caller borrows a contiguous array for this call.
    let screens = unsafe { std::slice::from_raw_parts(outputs, count) };
    original
        .replacement(screens, single == 1)
        .map_or(-1, |i| i as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headless_handoff_is_limited_to_one_primary() {
        let panel = MacOutput {
            id: 1,
            vendor: 1,
            model: 2,
            serial: 7,
            primary: 1,
        };
        let other = MacOutput {
            id: 2,
            serial: 8,
            ..panel
        };
        let virt = MacOutput {
            id: 3,
            vendor: 0x756e6b6e,
            model: 0x76697274,
            serial: 0,
            primary: 1,
        };
        assert_eq!(panel.replacement(&[virt], true), Some(0));
        assert_eq!(virt.replacement(&[panel], true), Some(0));
        assert_eq!(panel.replacement(&[virt], false), None);
        assert_eq!(panel.replacement(&[virt, other], true), None);
        assert_eq!(panel.replacement(&[other], true), None);
        assert_eq!(
            panel.replacement(&[MacOutput { serial: 1, ..virt }], true),
            None
        );
        assert_eq!(
            panel.replacement(&[MacOutput { primary: 0, ..virt }], true),
            None
        );
        assert_eq!(
            panel.replacement(&[MacOutput { id: 4, ..panel }, other], false),
            Some(0)
        );
        assert_eq!(
            panel.replacement(
                &[MacOutput { id: 4, ..panel }, MacOutput { id: 5, ..panel }],
                false
            ),
            None
        );
    }
}
