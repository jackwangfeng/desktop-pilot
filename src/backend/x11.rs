use crate::{protocol::*, runner::Backend};
use std::{fs, os::fd::AsRawFd, time::Duration};
use x11rb::{
    connection::Connection,
    protocol::{xproto::*, xtest::ConnectionExt as _},
    rust_connection::RustConnection,
};

pub struct X11 {
    c: RustConnection,
    root: Window,
    net: Atom,
}
trait XResult<T> {
    fn x(self) -> Result<T>;
}
impl<T, E> XResult<T> for std::result::Result<T, E> {
    fn x(self) -> Result<T> {
        self.map_err(|_| "x11_error")
    }
}
pub fn display() -> Result<String> {
    let d = std::env::var("DESKTOP_PILOT_XVFB").map_err(|_| "xvfb_required")?;
    let n = d
        .strip_prefix(':')
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("xvfb_required")?;
    let pid = fs::read_to_string(format!("/tmp/.X{n}-lock"))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .ok_or("xvfb_required")?;
    if d != format!(":{n}")
        || fs::read_link(format!("/proc/{pid}/exe")).map_or(true, |p| !p.ends_with("Xvfb"))
    {
        return Err("xvfb_required");
    }
    Ok(d)
}
pub fn connect_reader() -> Result<X11> {
    let (c, s) = x11rb::connect(Some(&display()?)).x()?;
    let root = c.setup().roots[s].root;
    let net = c.intern_atom(false, b"_NET_WM_NAME").x()?.reply().x()?.atom;
    Ok(X11 { c, root, net })
}
pub fn connect() -> Result<X11> {
    let reader = connect_reader()?;
    reader
        .c
        .change_window_attributes(
            reader.root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
        )
        .x()?
        .check()
        .x()?;
    Ok(reader)
}
impl X11 {
    fn windows(&self) -> Result<Vec<Window>> {
        Ok(self.c.query_tree(self.root).x()?.reply().x()?.children)
    }
    fn matches(&self, w: Window, title: &str) -> Result<bool> {
        for atom in [self.net, AtomEnum::WM_NAME.into()] {
            let p = self
                .c
                .get_property(false, w, atom, AtomEnum::ANY, 0, 65)
                .x()?
                .reply()
                .x()?;
            if p.format != 0 {
                return Ok(p.bytes_after == 0 && p.value == title.as_bytes());
            }
        }
        Ok(false)
    }
    fn visible(&self, w: Window) -> Result<bool> {
        Ok(self.c.get_window_attributes(w).x()?.reply().x()?.map_state == MapState::VIEWABLE)
    }
    fn guarded_click(
        &mut self,
        t: &Target,
        x: i16,
        y: i16,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Option<u64>> {
        let w = t.id as Window;
        if !self.windows()?.contains(&w) {
            return Err("target_gone");
        }
        if !self.visible(w)? {
            return Err("not_visible");
        }
        if self.find(&t.title)? != Some(t.id) {
            return Err("target_changed");
        }
        let c = &self.c;
        let g = c.get_geometry(w).x()?.reply().x()?;
        if x as u16 >= g.width || y as u16 >= g.height {
            return Err("out_of_bounds");
        }
        let p = c
            .translate_coordinates(w, self.root, x, y)
            .x()?
            .reply()
            .x()?;
        let hit = c
            .translate_coordinates(self.root, self.root, p.dst_x, p.dst_y)
            .x()?
            .reply()
            .x()?;
        if hit.child != w {
            return Err("occluded");
        }
        check()?;
        c.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, self.root, p.dst_x, p.dst_y, 0)
            .x()?
            .check()
            .x()?;
        let ptr = c.query_pointer(self.root).x()?.reply().x()?;
        if ptr.child != w || ptr.root_x != p.dst_x || ptr.root_y != p.dst_y {
            return Err("miss");
        }
        check()?;
        let when = monotonic_ns();
        let press = c
            .xtest_fake_input(BUTTON_PRESS_EVENT, 1, 0, 0, 0, 0, 0)
            .x()?;
        let release = c
            .xtest_fake_input(BUTTON_RELEASE_EVENT, 1, 0, 0, 0, 0, 0)
            .x()?;
        release.check().x()?;
        press.check().x()?;
        Ok(Some(when))
    }
}
pub fn monotonic_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}
impl Backend for X11 {
    fn find(&mut self, title: &str) -> Result<Option<u64>> {
        let mut found = None;
        for w in self.windows()? {
            // Calc closes transient windows while we inspect QueryTree results.
            // Ignore only a confirmed disappearance. Never retry an input.
            let candidate = self.visible(w).and_then(|visible| {
                if visible {
                    self.matches(w, title)
                } else {
                    Ok(false)
                }
            });
            match candidate {
                Ok(true) if found.replace(w as u64).is_some() => return Err("ambiguous"),
                Ok(_) => {}
                Err(_) if !self.windows()?.contains(&w) => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(found)
    }
    fn closed(&mut self, t: &Target) -> Result<bool> {
        let w = t.id as Window;
        if !self.windows()?.contains(&w) {
            return Ok(true);
        }
        // A fast client may destroy the window between QueryTree and GetProperty.
        match self.matches(w, &t.title) {
            Ok(true) => Ok(false),
            _ if !self.windows()?.contains(&w) => Ok(true),
            Ok(false) => Err("target_changed"),
            Err(e) => Err(e),
        }
    }
    fn click(
        &mut self,
        t: &Target,
        x: i16,
        y: i16,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Option<u64>> {
        self.c.grab_server().x()?.check().x()?;
        let r = self.guarded_click(t, x, y, check);
        self.c.ungrab_server().x()?.check().x()?;
        r
    }
    fn wait(&mut self, d: Duration) -> Result<()> {
        if self.c.poll_for_event().x()?.is_none() {
            let mut fd = libc::pollfd {
                fd: self.c.stream().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&mut fd, 1, d.as_millis() as i32) };
        }
        Ok(())
    }
}

impl X11 {
    pub fn capture(&mut self, t: &Target) -> Result<crate::frame::Frame> {
        use crate::frame::*;
        if self.find(&t.title)? != Some(t.id) {
            return Err("target_changed");
        }
        let w = t.id as u32;
        let g = self.c.get_geometry(w).x()?.reply().x()?;
        if g.width > 1920
            || g.height > 1080
            || g.depth != 24
            || self.c.setup().image_byte_order != ImageOrder::LSB_FIRST
        {
            return Err("unsupported_display");
        }
        let image = self
            .c
            .get_image(ImageFormat::Z_PIXMAP, w, 0, 0, g.width, g.height, u32::MAX)
            .x()?
            .reply()
            .x()?;
        Frame::sized(image.data, g.width.into(), g.height.into())
    }
}

// Only used by isolated Xvfb workspaces. Resolve keycodes on the active
// server and validate the complete request before sending the first key.
impl X11 {
    pub fn office_focus(&mut self, target: &Target) -> Result<()> {
        if self.find(&target.title)? != Some(target.id) {
            return Err("target_changed");
        }
        let w = target.id as Window;
        self.c
            .configure_window(w, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))
            .x()?
            .check()
            .x()?;
        self.c
            .set_input_focus(InputFocus::PARENT, w, 0u32)
            .x()?
            .check()
            .x()?;
        Ok(())
    }
    pub fn office_keys(
        &mut self,
        target: &Target,
        base: &crate::frame::Frame,
        kind: &str,
        value: &str,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let setup = self.c.setup();
        let first = setup.min_keycode;
        let map = self
            .c
            .get_keyboard_mapping(first, setup.max_keycode - first + 1)
            .x()?
            .reply()
            .x()?;
        let code = |sym: u32| {
            map.keysyms
                .chunks(map.keysyms_per_keycode as usize)
                .position(|row| row[0] == sym)
                .map(|i| first + i as u8)
                .ok_or("unsupported_keyboard")
        };
        let mut strokes = match kind {
            "type" | "replace" | "fill"
                if !value.is_empty()
                    && value.len() <= 120
                    && value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b" .,-/".contains(&c))
                    && value.as_bytes()[0].is_ascii_alphanumeric() =>
            {
                let shift = code(0xffe1)?;
                value
                    .bytes()
                    .map(|c| {
                        Ok((
                            c.is_ascii_uppercase().then_some(shift),
                            code(c.to_ascii_lowercase() as u32)?,
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?
            }
            "select" if target.title == "DesktopPilot Calc" => {
                let (right, down) = cell_offset(value)?;
                let mut keys = vec![(Some(code(0xffe3)?), code(0xff50)?)]; // Ctrl+Home
                keys.extend(vec![(None, code(0xff53)?); right]);
                keys.extend(vec![(None, code(0xff54)?); down]);
                keys
            }
            "key" => vec![match value {
                "ctrl+s" | "ctrl+a" | "ctrl+z" => {
                    (Some(code(0xffe3)?), code(value.as_bytes()[5] as u32)?)
                }
                "Enter" => (None, code(0xff0d)?),
                "Escape" => (None, code(0xff1b)?),
                "Tab" => (None, code(0xff09)?),
                "BackSpace" => (None, code(0xff08)?),
                "Left" => (None, code(0xff51)?),
                "Right" => (None, code(0xff53)?),
                "Up" => (None, code(0xff52)?),
                "Down" => (None, code(0xff54)?),
                _ => return Err("invalid_key"),
            }],
            _ => return Err("invalid_input"),
        };
        match kind {
            "replace" if target.title == "DesktopPilot Writer" => {
                strokes.insert(0, (Some(code(0xffe3)?), code(b'a' as u32)?))
            }
            "fill" if target.title == "DesktopPilot Calc" => strokes.push((None, code(0xff0d)?)),
            "fill" | "replace" => return Err("invalid_input"),
            _ => {}
        }
        self.c.grab_server().x()?.check().x()?;
        let result = (|| {
            if self.c.get_input_focus().x()?.reply().x()?.focus != target.id as Window {
                return Err("focus_lost");
            }
            let current = self.capture(target)?;
            if !base.same_size(&current) || base.bounds().differs(base, &current, 80)? {
                return Err("stale_frame");
            }
            check()?;
            let send = |event, k| {
                self.c
                    .xtest_fake_input(event, k, 0, 0, 0, 0, 0)
                    .x()
                    .map(|_| ())
            };
            let mut last = None;
            for (modifier, key) in strokes {
                // X11 clients can fold consecutive equal keys at one timestamp.
                if last == Some(key) {
                    self.c.get_input_focus().x()?.reply().x()?;
                    std::thread::sleep(Duration::from_millis(5));
                    check()?;
                }
                last = Some(key);
                if let Some(m) = modifier {
                    send(KEY_PRESS_EVENT, m)?
                }
                send(KEY_PRESS_EVENT, key)?;
                send(KEY_RELEASE_EVENT, key)?;
                if let Some(m) = modifier {
                    send(KEY_RELEASE_EVENT, m)?
                }
            }
            Ok(())
        })();
        self.c.ungrab_server().x()?.check().x()?;
        result
    }
}

// Bounded keyboard navigation for the small, unfiltered Office fixture.
fn cell_offset(value: &str) -> Result<(usize, usize)> {
    let [col @ b'A'..=b'Z', row @ b'1'..=b'9', tail @ ..] = value.as_bytes() else {
        return Err("invalid_cell");
    };
    let n = match tail {
        [] => row - b'0',
        [d @ b'0'..=b'9'] => (row - b'0') * 10 + (d - b'0'),
        _ => return Err("invalid_cell"),
    };
    Ok(((col - b'A') as usize, (n - 1) as usize))
}

#[test]
fn bounded_cell_navigation() {
    assert_eq!(cell_offset("A1"), Ok((0, 0)));
    assert_eq!(cell_offset("C12"), Ok((2, 11)));
    assert_eq!(cell_offset("Z99"), Ok((25, 98)));
    for bad in ["A0", "A01", "AA1", "Z100", "B2+", ""] {
        assert!(cell_offset(bad).is_err());
    }
}
