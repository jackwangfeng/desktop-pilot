//! Explicitly shared Windows monitor. All coordinates are physical pixels.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ptr, slice,
};
use windows::Win32::{
    Foundation::{LPARAM, POINT, RECT},
    Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
        CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush,
        GetDC, GetMonitorInfoW, GetObjectW, HALFTONE, HBITMAP, HDC, HGDIOBJ, HMONITOR,
        MONITORINFOEXW, ReleaseDC, SRCCOPY, SelectObject, SetBrushOrgEx, SetStretchBltMode,
        StretchBlt,
    },
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE,
            GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
        },
        WindowsAndMessaging::{
            CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetCursorPos,
            GetIconInfo, GetSystemMetrics, HICON, ICONINFO, MONITORINFOF_PRIMARY,
            SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        },
    },
};
use windows::core::BOOL;

type Result<T> = std::result::Result<T, &'static str>;
type Sample = (usize, usize, Vec<u8>, Value);

struct Dpi(DPI_AWARENESS_CONTEXT);
impl Dpi {
    fn enter() -> Result<Self> {
        // SAFETY: only this capture thread changes its context. -1 is a valid old context.
        for mode in [
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
            DPI_AWARENESS_CONTEXT_SYSTEM_AWARE,
        ] {
            let old = unsafe { SetThreadDpiAwarenessContext(mode) };
            if !old.0.is_null() {
                return Ok(Self(old));
            }
        }
        Err("dpi_unavailable")
    }
}
impl Drop for Dpi {
    fn drop(&mut self) {
        unsafe {
            let _ = SetThreadDpiAwarenessContext(self.0);
        }
    }
}

/// Device coordinates refer to the whole virtual desktop. A new layout
/// invalidates the immutable geometry used for both capture and input.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Display {
    handle: isize,
    device: [u16; 32],
    primary: bool,
    pub origin: (i32, i32),
    pub size: (i32, i32),
    pub virtual_origin: (i32, i32),
    pub span: (i32, i32),
    dpi: (u32, u32),
}

impl Display {
    fn read(handle: HMONITOR) -> Result<Self> {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: monitorInfo is the leading field and cbSize names the full buffer.
        unsafe {
            if !GetMonitorInfoW(handle, &mut info.monitorInfo).as_bool() {
                return Err("display_changed");
            }
            let rect = info.monitorInfo.rcMonitor;
            let (mut dx, mut dy) = (0, 0);
            GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dx, &mut dy)
                .map_err(|_| "dpi_unavailable")?;
            let current = Self {
                handle: handle.0 as isize,
                device: info.szDevice,
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                origin: (rect.left, rect.top),
                size: (rect.right - rect.left, rect.bottom - rect.top),
                virtual_origin: (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                ),
                span: (
                    GetSystemMetrics(SM_CXVIRTUALSCREEN),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN),
                ),
                dpi: (dx, dy),
            };
            if !current.valid() {
                return Err("desktop_unavailable");
            }
            Ok(current)
        }
    }

    fn valid(self) -> bool {
        let fits = |origin: i32, size: i32, start: i32, span: i32| {
            (1..=65536).contains(&span)
                && size > 0
                && origin >= start
                && origin as i64 + size as i64 <= start as i64 + span as i64
        };
        fits(
            self.origin.0,
            self.size.0,
            self.virtual_origin.0,
            self.span.0,
        ) && fits(
            self.origin.1,
            self.size.1,
            self.virtual_origin.1,
            self.span.1,
        )
    }

    fn key(self) -> u64 {
        // A local selection id only. Never used as an authentication token.
        let mut hash = DefaultHasher::new();
        self.hash(&mut hash);
        hash.finish() & i64::MAX as u64
    }

    pub fn verify(self) -> Result<()> {
        let _dpi = Dpi::enter()?;
        check_desktop()?;
        if Self::read(HMONITOR(self.handle as *mut _))? != self {
            return Err("display_changed");
        }
        Ok(())
    }
}

fn check_desktop() -> Result<()> {
    // Fail closed if this is no longer the input desktop.
    unsafe { GetCursorPos(&mut POINT::default()).map_err(|_| "desktop_unavailable") }
}

fn monitors() -> Result<Vec<Display>> {
    unsafe extern "system" fn collect(
        handle: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: EnumDisplayMonitors calls us synchronously with this Vec.
        let list = unsafe { &mut *(data.0 as *mut Vec<Display>) };
        let Ok(item) = Display::read(handle) else {
            return BOOL(0);
        };
        list.push(item);
        BOOL(1)
    }
    let _dpi = Dpi::enter()?;
    check_desktop()?;
    let mut items = Vec::<Display>::new();
    if !unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(ptr::from_mut(&mut items) as isize),
        )
    }
    .as_bool()
    {
        return Err("desktop_unavailable");
    }
    items.sort_by_key(|d| (!d.primary, d.origin));
    Ok(items)
}

pub fn options() -> Result<Vec<Value>> {
    Ok(monitors()?
        .iter()
        .map(|d| json!({"key":d.key(),"primary":d.primary,"size":d.size,"origin":d.origin}))
        .collect())
}

pub fn select(key: Option<u64>) -> Result<Display> {
    let mut matches = monitors()?
        .into_iter()
        .filter(|d| key.map_or(d.primary, |k| d.key() == k));
    let selected = matches.next().ok_or("display_changed")?;
    if matches.next().is_some() {
        return Err("display_changed");
    }
    Ok(selected)
}

pub fn dimensions() -> Result<(i32, i32)> {
    Ok(select(None)?.size)
}

fn fit(w: i32, h: i32, max_w: i32, max_h: i32) -> (i32, i32) {
    let scale = 1.0_f64
        .min(max_w as f64 / w as f64)
        .min(max_h as f64 / h as f64);
    (
        ((w as f64 * scale).round() as i32).max(1),
        ((h as f64 * scale).round() as i32).max(1),
    )
}

struct Desktop(HDC);
impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseDC(None, self.0);
        }
    }
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pixels: *mut u8,
    len: usize,
}
impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: Restore the previous bitmap before releasing our owned resources.
        unsafe {
            if !self.old.is_invalid() {
                let _ = SelectObject(self.dc, self.old);
            }
            let _ = DeleteDC(self.dc);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
        }
    }
}
impl Dib {
    fn new(w: i32, h: i32, background: u8) -> Result<Self> {
        if !(1..=2560).contains(&w) || !(1..=1600).contains(&h) {
            return Err("invalid_size");
        }
        let info = BITMAPINFO {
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
        // SAFETY: bounded 32-bit top-down DIB has exactly w*h*4 writable bytes.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err("capture_failed");
            }
            let mut surface = Self {
                dc,
                bitmap: HBITMAP::default(),
                old: HGDIOBJ::default(),
                pixels: ptr::null_mut(),
                len: (w * h * 4) as usize,
            };
            let mut data = ptr::null_mut();
            surface.bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut data, None, 0)
                .map_err(|_| "capture_failed")?;
            if data.is_null() {
                return Err("capture_failed");
            }
            surface.pixels = data.cast();
            surface.pixels.write_bytes(background, surface.len);
            surface.old = SelectObject(dc, surface.bitmap.into());
            if surface.old.is_invalid() {
                return Err("capture_failed");
            }
            Ok(surface)
        }
    }
    fn read(&mut self) -> Result<&[u8]> {
        // SAFETY: Flush pending GDI writes. The exclusive borrow keeps the DIB alive
        // and prevents subsequent writes through the memory DC while the slice is used.
        unsafe {
            if !GdiFlush().as_bool() {
                return Err("capture_failed");
            }
            Ok(slice::from_raw_parts(self.pixels, self.len))
        }
    }
}

struct Icon(ICONINFO);
impl Drop for Icon {
    fn drop(&mut self) {
        // GetIconInfo allocates copies. The original system cursor is borrowed.
        for bitmap in [self.0.hbmColor, self.0.hbmMask] {
            if !bitmap.is_invalid() {
                unsafe {
                    let _ = DeleteObject(bitmap.into());
                }
            }
        }
    }
}

struct Cursor {
    icon: HICON,
    pos: POINT,
    w: i32,
    h: i32,
    hx: i32,
    hy: i32,
}

impl Cursor {
    fn current() -> Option<Self> {
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let mut shape = Icon(ICONINFO::default());
        let mut bitmap = BITMAP::default();
        // SAFETY: USER/GDI validate the handles and write to the supplied stack structs.
        unsafe {
            GetCursorInfo(&mut info).ok()?;
            if info.flags != CURSOR_SHOWING || info.hCursor.is_invalid() {
                return None;
            }
            let icon = HICON(info.hCursor.0);
            GetIconInfo(icon, &mut shape.0).ok()?;
            let mono = shape.0.hbmColor.is_invalid();
            let handle = if mono {
                shape.0.hbmMask
            } else {
                shape.0.hbmColor
            };
            let len = size_of::<BITMAP>() as i32;
            if GetObjectW(handle.into(), len, Some(ptr::from_mut(&mut bitmap).cast())) != len {
                return None;
            }
            let w = bitmap.bmWidth;
            let h = if mono {
                bitmap.bmHeight / 2
            } else {
                bitmap.bmHeight
            };
            if !(1..=4096).contains(&w)
                || !(1..=4096).contains(&h)
                || shape.0.xHotspot >= w as u32
                || shape.0.yHotspot >= h as u32
            {
                return None;
            }
            Some(Self {
                icon,
                pos: info.ptScreenPos,
                w,
                h,
                hx: shape.0.xHotspot as i32,
                hy: shape.0.yHotspot as i32,
            })
        }
    }

    fn draw(&self, dst: &mut Dib, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
        unsafe { DrawIconEx(dst.dc, x, y, self.icon, w, h, 0, None, DI_NORMAL) }
            .map_err(|_| "cursor_unavailable")
    }

    fn packet(&self) -> Option<Value> {
        let (w, h) = fit(self.w, self.h, 96, 96);
        let mut black = Dib::new(w, h, 0).ok()?;
        let mut white = Dib::new(w, h, 255).ok()?;
        self.draw(&mut black, 0, 0, w, h).ok()?;
        self.draw(&mut white, 0, 0, w, h).ok()?;
        let pixels = cursor_bgra(black.read().ok()?, white.read().ok()?)?;
        let hx = ((self.hx * w + self.w / 2) / self.w).min(w - 1);
        let hy = ((self.hy * h + self.h / 2) / self.h).min(h - 1);
        Some(json!([w, h, hx, hy, STANDARD.encode(pixels)]))
    }
}

/// Across black and white backdrops, the channel difference is 255-alpha.
/// Background-dependent XOR cursors cannot be represented by a fixed overlay.
fn cursor_bgra(black: &[u8], white: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(black.len());
    for (b, w) in black.chunks_exact(4).zip(white.chunks_exact(4)) {
        let diff = [
            w[0].checked_sub(b[0])?,
            w[1].checked_sub(b[1])?,
            w[2].checked_sub(b[2])?,
        ];
        let low = *diff.iter().min()?;
        if *diff.iter().max()? - low > 1 {
            return None;
        }
        out.extend_from_slice(&[b[0], b[1], b[2], 255 - low]);
    }
    Some(out)
}

pub fn capture(expected: Display, hd: bool, draw_cursor: bool) -> Result<Sample> {
    let _dpi = Dpi::enter()?;
    expected.verify()?;
    let (sw, sh) = expected.size;
    let (x, y) = expected.origin;
    let (w, h) = if hd {
        fit(sw, sh, 2560, 1600)
    } else {
        fit(sw, sh, 1600, 1200)
    };
    let mut surface = Dib::new(w, h, 0)?;
    // SAFETY: the source is the selected rectangle of the desktop DC.
    // The destination is a live 32-bit DIB of the specified output size.
    unsafe {
        let dc = GetDC(None);
        if dc.is_invalid() {
            return Err("desktop_unavailable");
        }
        let src = Desktop(dc);
        let rop = SRCCOPY | CAPTUREBLT;
        if (w, h) == expected.size {
            BitBlt(surface.dc, 0, 0, w, h, Some(src.0), x, y, rop).map_err(|_| "capture_failed")?;
        } else if SetStretchBltMode(surface.dc, HALFTONE) == 0
            || !SetBrushOrgEx(surface.dc, 0, 0, None).as_bool()
            || !StretchBlt(surface.dc, 0, 0, w, h, Some(src.0), x, y, sw, sh, rop).as_bool()
        {
            return Err("capture_failed");
        }
    }
    let mut packet = json!([]);
    if let Some(mut cursor) = Cursor::current() {
        cursor.pos.x -= x;
        cursor.pos.y -= y;
        if draw_cursor {
            if (0..sw).contains(&cursor.pos.x) && (0..sh).contains(&cursor.pos.y) {
                let scale = |n: i32, output: i32, input: i32| {
                    (n as f64 * output as f64 / input as f64).round() as i32
                };
                cursor.draw(
                    &mut surface,
                    scale(cursor.pos.x - cursor.hx, w, sw),
                    scale(cursor.pos.y - cursor.hy, h, sh),
                    scale(cursor.w, w, sw).max(1),
                    scale(cursor.h, h, sh).max(1),
                )?;
            }
        } else if let Some(shape) = cursor.packet() {
            packet = shape;
        }
    }
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in surface.read()?.chunks_exact(4) {
        rgb.extend_from_slice(&[px[2], px[1], px[0]]);
    }
    expected.verify()?;
    Ok((w as usize, h as usize, rgb, packet))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_and_bounds() {
        assert_eq!(fit(3840, 2160, 2560, 1600), (2560, 1440));
        assert_eq!(fit(1920, 1080, 1600, 1200), (1600, 900));
        assert_eq!(fit(768, 1024, 1600, 1200), (768, 1024));
        assert_eq!(fit(192, 96, 96, 96), (96, 48));
    }
    #[test]
    fn alpha_and_mask() {
        assert_eq!(
            cursor_bgra(
                &[0, 32, 80, 255, 0, 0, 0, 0],
                &[127, 159, 207, 0, 255, 255, 255, 255]
            )
            .unwrap(),
            [0, 32, 80, 128, 0, 0, 0, 0]
        );
        assert!(cursor_bgra(&[255, 255, 255, 0], &[0, 0, 0, 0]).is_none());
    }
}
