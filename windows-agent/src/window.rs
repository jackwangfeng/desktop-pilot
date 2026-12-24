//! Single-HWND Windows capture. The memory DC never samples the desktop.
use serde_json::{Value, json};
use std::{ffi::c_void, ptr, slice};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HGDIOBJ, SelectObject,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        UI::WindowsAndMessaging::{
            EnumWindows, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetDesktopWindow,
            GetForegroundWindow, GetShellWindow, GetWindowDisplayAffinity, GetWindowLongW,
            GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
            IsHungAppWindow, IsIconic, IsWindowVisible, SetForegroundWindow, WDA_NONE, WS_CHILD,
            WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
        },
    },
    core::BOOL,
};

fn hwnd(xid: u32) -> HWND {
    // USER handles use the low 32 bits even for a 64-bit agent.
    HWND(xid as i32 as isize as *mut c_void)
}

#[derive(PartialEq, Eq)]
struct Target {
    xid: u32,
    pid: u32,
    title: String,
    rect: [i32; 4],
}

impl Target {
    fn read(xid: u32) -> Result<Self, &'static str> {
        let handle = hwnd(xid);
        let mut pid = 0;
        let mut rect = RECT::default();
        // SAFETY: USER validates HWNDs. All output pointers and UTF-16 buffers live
        // until the corresponding synchronous call returns.
        unsafe {
            if xid == 0
                || GetWindowThreadProcessId(handle, Some(&mut pid)) == 0
                || pid == 0
                || pid == std::process::id()
                || handle == GetDesktopWindow()
                || handle == GetShellWindow()
                || GetAncestor(handle, GA_ROOT) != handle
                || !IsWindowVisible(handle).as_bool()
                || IsIconic(handle).as_bool()
                || GetWindowLongW(handle, GWL_STYLE) as u32 & WS_CHILD.0 != 0
            {
                return Err("window_unavailable");
            }
            let style = GetWindowLongW(handle, GWL_EXSTYLE) as u32;
            if style & WS_EX_TOOLWINDOW.0 != 0 && style & WS_EX_APPWINDOW.0 == 0 {
                return Err("window_unavailable");
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                handle,
                DWMWA_CLOAKED,
                ptr::from_mut(&mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return Err("window_unavailable");
            }
            let mut affinity = 0;
            if GetWindowDisplayAffinity(handle, &mut affinity).is_ok() && affinity != WDA_NONE.0 {
                return Err("protected_window");
            }
            GetWindowRect(handle, &mut rect).map_err(|_| "window_unavailable")?;
            let w = rect.right.saturating_sub(rect.left);
            let h = rect.bottom.saturating_sub(rect.top);
            let len = GetWindowTextLengthW(handle);
            if w <= 0 || h <= 0 || !(1..=32767).contains(&len) {
                return Err("window_unavailable");
            }
            let mut buf = vec![0u16; len as usize + 2];
            let n = GetWindowTextW(handle, &mut buf);
            if n <= 0 || n > len {
                return Err("window_changed");
            }
            let title = String::from_utf16_lossy(&buf[..n as usize]);
            if title.trim().is_empty() {
                return Err("window_unavailable");
            }
            Ok(Self {
                xid,
                pid,
                title,
                rect: [rect.left, rect.top, w, h],
            })
        }
    }

    fn fits(&self) -> bool {
        self.rect[2] <= 1600 && self.rect[3] <= 1200
    }
}

pub fn info(xid: u32) -> Result<Value, &'static str> {
    let t = Target::read(xid)?;
    Ok(json!({"xid":xid,"pid":t.pid,"title":t.title,"rect":t.rect,"fits":t.fits()}))
}

pub fn list() -> Result<Vec<Value>, &'static str> {
    unsafe extern "system" fn collect(window: HWND, param: LPARAM) -> BOOL {
        // SAFETY: EnumWindows invokes this callback synchronously on the calling thread.
        let ids = unsafe { &mut *(param.0 as *mut Vec<u32>) };
        ids.push(window.0 as u32);
        BOOL(1)
    }
    let mut ids = Vec::<u32>::new();
    // SAFETY: ids is exclusively available to collect until EnumWindows returns.
    unsafe { EnumWindows(Some(collect), LPARAM(ptr::from_mut(&mut ids) as isize)) }
        .map_err(|_| "enumeration_failed")?;
    Ok(ids.into_iter().filter_map(|id| info(id).ok()).collect())
}

pub fn focus(xid: u32) -> Result<(), &'static str> {
    let target = Target::read(xid)?;
    let handle = hwnd(xid);
    // SAFETY: USER validates the HWND. Honor foreground restrictions and verify the result.
    unsafe {
        if GetForegroundWindow() != handle
            && (!SetForegroundWindow(handle).as_bool() || GetForegroundWindow() != handle)
        {
            return Err("focus_denied");
        }
    }
    if Target::read(xid)?.pid != target.pid {
        return Err("window_changed");
    }
    Ok(())
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: the bitmap and memory DC are owned here. Restore the stock
        // bitmap first; release the DC even if a prior allocation failed.
        unsafe {
            if !self.previous.is_invalid() {
                let _ = SelectObject(self.dc, self.previous);
            }
            let _ = DeleteDC(self.dc);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
        }
    }
}

fn rgb(bgrx: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bgrx.len() / 4 * 3);
    for px in bgrx.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0]]);
    }
    out
}

pub fn capture(xid: u32) -> Result<(usize, usize, Vec<u8>), &'static str> {
    let target = Target::read(xid)?;
    if !target.fits() {
        return Err("unsupported_window_size");
    }
    let [_, _, w, h] = target.rect;
    let len = (w * h * 4) as usize;
    let handle = hwnd(xid);
    let dib = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: 32-bit rows have no padding, w and h were bounded above. The
    // initialized section remains selected and alive until after RGB copy.
    let pixels = unsafe {
        if IsHungAppWindow(handle).as_bool() {
            return Err("window_unresponsive");
        }
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Err("capture_failed");
        }
        let mut surface = Surface {
            dc,
            bitmap: HBITMAP::default(),
            previous: HGDIOBJ::default(),
        };
        let mut data = ptr::null_mut();
        surface.bitmap = CreateDIBSection(Some(dc), &dib, DIB_RGB_COLORS, &mut data, None, 0)
            .map_err(|_| "capture_failed")?;
        if data.is_null() {
            return Err("capture_failed");
        }
        data.cast::<u8>().write_bytes(0, len);
        surface.previous = SelectObject(dc, surface.bitmap.into());
        if surface.previous.is_invalid() {
            return Err("capture_failed");
        }
        // PW_RENDERFULLCONTENT includes non-client chrome. No BitBlt fallback.
        if !PrintWindow(handle, dc, PRINT_WINDOW_FLAGS(2)).as_bool() || !GdiFlush().as_bool() {
            return Err("capture_failed");
        }
        // Some compatibility layers acknowledge cross-process WM_PRINT without
        // touching the DIB. Distinguish this from a genuinely black window by
        // retrying an entirely untouched buffer with a contrasting fill.
        if slice::from_raw_parts(data.cast::<u8>(), len)
            .iter()
            .all(|&b| b == 0)
        {
            data.cast::<u8>().write_bytes(0xA5, len);
            if !PrintWindow(handle, dc, PRINT_WINDOW_FLAGS(2)).as_bool()
                || !GdiFlush().as_bool()
                || slice::from_raw_parts(data.cast::<u8>(), len)
                    .iter()
                    .all(|&b| b == 0xA5)
            {
                return Err("capture_failed");
            }
        }
        rgb(slice::from_raw_parts(data.cast::<u8>(), len))
    };
    if Target::read(xid)? != target {
        return Err("window_changed");
    }
    Ok((w as usize, h as usize, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn converts_top_down_bgrx_without_alpha() {
        assert_eq!(rgb(&[3, 2, 1, 99, 6, 5, 4, 0]), [1, 2, 3, 4, 5, 6]);
    }
    #[test]
    fn refuses_null_target() {
        assert!(info(0).is_err());
        assert!(capture(0).is_err());
    }
}

/// Local UIA only. Do not capture key values or move focus. Pin the interactive
/// application's process in background mode and the exact HWND in front.
pub(crate) enum Arbitration {
    Background,
    Foreground(u32),
}
impl Arbitration {
    fn tick() -> Result<u32, &'static str> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut input = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: initialized size and live output storage; no key data.
        if unsafe { GetLastInputInfo(&mut input) }.as_bool() {
            Ok(input.dwTime)
        } else {
            Err("input_unavailable")
        }
    }
    pub(crate) fn local() -> Result<Option<Self>, &'static str> {
        match std::env::var("PILOT_UIA_MODE").as_deref() {
            Ok("foreground") => Ok(Some(Self::Foreground(Self::tick()?))),
            Ok("background") => Ok(Some(Self::Background)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            _ => Err("invalid_action"),
        }
    }
    pub(crate) fn check(&self, xid: u32) -> Result<(), &'static str> {
        // SAFETY: USER validates the handles. Only same-session PID and input time are read.
        unsafe {
            let front = GetForegroundWindow();
            let mut current = 0;
            let mut target = 0;
            if GetWindowThreadProcessId(front, Some(&mut current)) == 0
                || GetWindowThreadProcessId(hwnd(xid), Some(&mut target)) == 0
            {
                return Err("window_changed");
            }
            match self {
                Self::Background if target != current => Ok(()),
                Self::Foreground(tick) if front == hwnd(xid) && *tick == Self::tick()? => Ok(()),
                _ => Err("user_takeover"),
            }
        }
    }
}
