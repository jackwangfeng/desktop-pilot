use crate::{protocol::*, runner::Backend};
use std::{ptr::null_mut, time::Duration};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::ClientToScreen, UI::WindowsAndMessaging::*,
};
pub const CLASS: &[u8] = b"DesktopPilotFixtureV1\0";
pub struct Win;
pub fn connect() -> Result<Win> {
    Ok(Win)
}
fn identity(h: HWND, title: &str) -> bool {
    let mut class = [0; 64];
    let mut text = [0; 258];
    unsafe {
        let n = GetClassNameA(h, class.as_mut_ptr(), 64);
        let m = GetWindowTextA(h, text.as_mut_ptr(), 258);
        class[..n as usize] == CLASS[..CLASS.len() - 1] && &text[..m as usize] == title.as_bytes()
    }
}
impl Backend for Win {
    fn find(&mut self, title: &str) -> Result<Option<u64>> {
        let mut h = null_mut();
        let mut found = None;
        unsafe {
            loop {
                h = FindWindowExA(null_mut(), h, CLASS.as_ptr(), std::ptr::null());
                if h.is_null() {
                    return Ok(found);
                }
                if IsWindowVisible(h) != 0
                    && identity(h, title)
                    && found.replace(h as u64).is_some()
                {
                    return Err("ambiguous");
                }
            }
        }
    }
    fn closed(&mut self, t: &Target) -> Result<bool> {
        let h = t.id as HWND;
        if unsafe { IsWindow(h) } == 0 {
            return Ok(true);
        }
        if !identity(h, &t.title) {
            if unsafe { IsWindow(h) } == 0 {
                return Ok(true);
            }
            return Err("target_changed");
        }
        Ok(false)
    }
    fn click(
        &mut self,
        t: &Target,
        x: i16,
        y: i16,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Option<u64>> {
        let h = t.id as HWND;
        if self.closed(t)? {
            return Err("target_gone");
        }
        if self.find(&t.title)? != Some(t.id) {
            return Err("not_visible");
        }
        let mut r = RECT::default();
        let mut p = POINT {
            x: x.into(),
            y: y.into(),
        };
        unsafe {
            if GetClientRect(h, &mut r) == 0 || p.x >= r.right || p.y >= r.bottom {
                return Err("out_of_bounds");
            }
            if ClientToScreen(h, &mut p) == 0 || WindowFromPoint(p) != h {
                return Err("occluded");
            }
            check()?;
            // Deliver only to our fixture. Never move the user's pointer.
            let pos = ((y as isize) << 16) | x as isize;
            if PostMessageA(h, WM_LBUTTONDOWN, 1, pos) == 0
                || PostMessageA(h, WM_LBUTTONUP, 0, pos) == 0
            {
                return Err("input_error");
            }
        }
        Ok(None)
    }
    fn wait(&mut self, d: Duration) -> Result<()> {
        std::thread::sleep(d);
        Ok(())
    }
}

impl Win {
    pub fn capture(&mut self, t: &Target) -> Result<crate::frame::Frame> {
        use crate::frame::*;
        use windows_sys::Win32::Graphics::Gdi::*;
        if self.find(&t.title)? != Some(t.id) {
            return Err("target_changed");
        }
        // Ask the owned fixture to paint into memory, never read the user's screen.
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: WIDTH as i32,
                biHeight: -(HEIGHT as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err("capture_failed");
            }
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() {
                DeleteDC(dc);
                return Err("capture_failed");
            }
            let old = SelectObject(dc, bmp);
            let mut result = 0;
            let ok = !old.is_null()
                && SendMessageTimeoutA(
                    t.id as HWND,
                    WM_PRINTCLIENT,
                    dc as usize,
                    0,
                    SMTO_ABORTIFHUNG,
                    250,
                    &mut result,
                ) != 0
                && result == 1;
            let frame = if ok {
                GdiFlush();
                Frame::bgrx(std::slice::from_raw_parts(bits.cast::<u8>(), BYTES).to_vec())
            } else {
                Err("capture_failed")
            };
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            frame
        }
    }
}
pub use connect as connect_reader;
