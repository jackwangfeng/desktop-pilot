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
#[path = "screen_modes.rs"]
mod modes;
pub use modes::Modes;

type Sample<'a> = (usize, usize, &'a [u8], Value, Option<[i32; 4]>);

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
                return Err("display_probe");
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
        use pilot_core::display::DisplayOutput;
        let observed = Self::read(HMONITOR(self.handle as *mut _))?;
        if self.replacement(&[observed], false).is_none() {
            return Err("display_changed");
        }
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static SIMULATED_ERROR: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
    pub(crate) static UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn check_desktop() -> Result<()> {
    #[cfg(test)]
    if let Some(error) = SIMULATED_ERROR.get() {
        return Err(error);
    }
    #[cfg(test)]
    if UNAVAILABLE.get() {
        return Err("desktop_unavailable");
    }
    // Fail closed if this is no longer the input desktop.
    unsafe {
        GetCursorPos(&mut POINT::default()).map_err(|e| {
            if e.code() == windows::core::HRESULT::from_win32(5) {
                "desktop_access"
            } else {
                "desktop_unavailable"
            }
        })
    }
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
        return Err("display_probe");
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
        if !(1..=3840).contains(&w) || !(1..=2160).contains(&h) {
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
    fn current() -> Option<CURSORINFO> {
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: info is initialized and sized for the current ABI.
        unsafe {
            GetCursorInfo(&mut info).ok()?;
        }
        (info.flags == CURSOR_SHOWING && !info.hCursor.is_invalid()).then_some(info)
    }

    fn shape(info: CURSORINFO) -> Option<Self> {
        let mut shape = Icon(ICONINFO::default());
        let mut bitmap = BITMAP::default();
        // SAFETY: USER/GDI validate the handles and write to the supplied stack structs.
        unsafe {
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

fn stream_size((w, h): (i32, i32), hd: bool, quality: Option<u64>) -> (i32, i32) {
    let (max_w, max_h) = match quality {
        Some(720) => (1280, 720),
        Some(1080) => (1920, 1080),
        Some(1440) => (2560, 1440),
        Some(2160) => (3840, 2160),
        _ if hd => (2560, 1600),
        _ => (1600, 1200),
    };
    fit(w, h, max_w, max_h)
}

#[path = "screen_dxgi.rs"]
mod dxgi;
#[path = "screen_output.rs"]
mod output;
#[path = "screen_power.rs"]
mod power;
#[path = "screen_cursor.rs"]
mod stamp;
#[path = "screen_stream.rs"]
mod stream;
pub use stream::Stream;

// All surfaces live on the connection thread. Never share cached pixels
// across viewers, monitor generations or output size changes.
#[derive(Default)]
pub struct Capture {
    wait: bool,
    revision: u64,
    state: Option<Surfaces>,
}
struct Surfaces {
    display: Display,
    size: (i32, i32),
    surface: Dib,
    rgb: Vec<u8>,
    duplication: Option<dxgi::Duplication>,
    awake: Option<power::Awake>,
    retry_after_wake: bool,
    draw_cursor: bool,
    trial: Trial,
    cached: bool,
    cursor: Option<(HICON, std::time::Instant, Value)>,
}

// Compare active frames only. Do not add a second capture to a viewer
// request. Fast duplication paths never pay for a GDI probe.
#[derive(Default)]
struct Trial {
    samples: [u128; 6],
    count: usize,
}
impl Trial {
    fn probing_gdi(&self) -> bool {
        (3..6).contains(&self.count)
    }
    fn observe(&mut self, micros: u128) -> bool {
        if self.count >= 6 {
            return false;
        }
        self.samples[self.count] = micros;
        self.count += 1;
        if self.count == 3 {
            self.samples[..3].sort_unstable();
            if self.samples[1] < 25_000 {
                self.count = 6;
            }
        } else if self.count == 6 {
            self.samples[3..].sort_unstable();
            return self.samples[4] * 4 < self.samples[1] * 3;
        }
        false
    }
}

fn convert(bgra: &[u8], rgb: &mut [u8]) {
    assert_eq!(bgra.len() % 4, 0);
    assert_eq!(bgra.len() / 4 * 3, rgb.len());
    #[cfg(target_arch = "x86_64")]
    if bgra.len() >= 64 && std::arch::is_x86_feature_detected!("ssse3") {
        // SAFETY: feature detected; complete 16-pixel groups only.
        let groups = bgra.len() / 64;
        unsafe {
            convert_packed(bgra, rgb, groups);
        }
        return convert_scalar(&bgra[groups * 64..], &mut rgb[groups * 48..]);
    }
    convert_scalar(bgra, rgb);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn convert_packed(src: &[u8], dst: &mut [u8], groups: usize) {
    use std::arch::x86_64::*;
    let rgb = _mm_setr_epi8(2, 1, 0, 6, 5, 4, 10, 9, 8, 14, 13, 12, -1, -1, -1, -1);
    for i in 0..groups {
        // Four 16-byte loads each become twelve RGB bytes. Pack them
        // into exactly three unaligned stores, with no row overrun.
        unsafe {
            let from = src.as_ptr().add(i * 64);
            let to = dst.as_mut_ptr().add(i * 48);
            let a = _mm_shuffle_epi8(_mm_loadu_si128(from.cast()), rgb);
            let b = _mm_shuffle_epi8(_mm_loadu_si128(from.add(16).cast()), rgb);
            let c = _mm_shuffle_epi8(_mm_loadu_si128(from.add(32).cast()), rgb);
            let d = _mm_shuffle_epi8(_mm_loadu_si128(from.add(48).cast()), rgb);
            _mm_storeu_si128(to.cast(), _mm_or_si128(a, _mm_slli_si128::<12>(b)));
            _mm_storeu_si128(
                to.add(16).cast(),
                _mm_or_si128(_mm_srli_si128::<4>(b), _mm_slli_si128::<8>(c)),
            );
            _mm_storeu_si128(
                to.add(32).cast(),
                _mm_or_si128(_mm_srli_si128::<8>(c), _mm_slli_si128::<4>(d)),
            );
        }
    }
}

fn convert_scalar(bgra: &[u8], rgb: &mut [u8]) {
    for (src, dst) in bgra.chunks_exact(4).zip(rgb.chunks_exact_mut(3)) {
        dst.copy_from_slice(&[src[2], src[1], src[0]]);
    }
}

impl Capture {
    #[cfg(test)]
    pub fn backend(&self) -> &'static str {
        if self.state.as_ref().is_some_and(|s| s.duplication.is_some()) {
            "DXGI"
        } else {
            "GDI"
        }
    }
    pub fn capture(
        &mut self,
        expected: Display,
        hd: bool,
        quality: Option<u64>,
        draw_cursor: bool,
    ) -> Result<Sample<'_>> {
        let _dpi = Dpi::enter()?;
        expected.verify()?;
        let (w, h) = stream_size(expected.size, hd, quality);
        if self.state.as_ref().is_none_or(|s| {
            s.display != expected || s.size != (w, h) || s.draw_cursor != draw_cursor
        }) {
            self.state = None;
            let awake = power::Awake::for_display(expected);
            self.state = Some(Surfaces {
                display: expected,
                size: (w, h),
                surface: Dib::new(w, h, 0)?,
                rgb: vec![0; (w * h * 3) as usize],
                duplication: dxgi::Duplication::open(expected),
                retry_after_wake: awake.is_some(),
                awake,
                draw_cursor,
                trial: Trial::default(),
                cached: false,
                cursor: None,
            });
        }
        let state = self.state.as_mut().unwrap();
        if let Some(awake) = state.awake.as_mut() {
            awake.tick();
        }
        let (sw, sh) = expected.size;
        let (x, y) = expected.origin;
        let start = std::time::Instant::now();
        // Monitor power messages are asynchronous. Allow one fresh DXGI
        // attempt after a GDI frame if the initial acquisition timed out.
        if state.duplication.is_none() && state.retry_after_wake {
            state.retry_after_wake = false;
            state.duplication = dxgi::Duplication::open(expected);
        }
        let probe = state.trial.probing_gdi();
        let direct = (w, h) == expected.size && !draw_cursor;
        let had_reference = state.cached;
        let updated = if probe {
            None
        } else {
            let result = state.duplication.as_mut().and_then(|dup| {
                dup.update(
                    self.wait,
                    direct.then_some(state.rgb.as_mut_slice()),
                    state.cached,
                )
            });
            if result.is_none() {
                state.duplication = None;
            } else {
                state.retry_after_wake = false;
            }
            result
        };
        let redraw = updated.is_none()
            || (!direct && (updated == Some(true) || draw_cursor || !state.cached));
        // Clear before drawing, so failures and GDI probes cannot make
        // DXGI report old RGB data as a fresh image.
        state.cached = false;
        let surface = &mut state.surface;
        if redraw {
            // SAFETY: the source is either the matching monitor's current
            // DXGI bitmap or the selected rectangle of the input desktop.
            unsafe {
                let desktop;
                let (src, sx, sy, rop) =
                    if let Some(dup) = state.duplication.as_ref().filter(|_| !probe) {
                        (
                            dup.pixels.as_ref().ok_or("capture_failed")?.dc,
                            0,
                            0,
                            SRCCOPY,
                        )
                    } else {
                        let dc = GetDC(None);
                        if dc.is_invalid() {
                            return Err("capture_failed");
                        }
                        desktop = Desktop(dc);
                        (desktop.0, x, y, SRCCOPY | CAPTUREBLT)
                    };
                if (w, h) == expected.size {
                    BitBlt(surface.dc, 0, 0, w, h, Some(src), sx, sy, rop)
                        .map_err(|_| "capture_failed")?;
                } else if SetStretchBltMode(surface.dc, HALFTONE) == 0
                    || !SetBrushOrgEx(surface.dc, 0, 0, None).as_bool()
                    || !StretchBlt(surface.dc, 0, 0, w, h, Some(src), sx, sy, sw, sh, rop).as_bool()
                {
                    return Err("capture_failed");
                }
            }
        }
        let mut packet = json!([]);
        if let Some(info) = Cursor::current() {
            if draw_cursor {
                if let Some(mut cursor) = Cursor::shape(info) {
                    cursor.pos.x -= x;
                    cursor.pos.y -= y;
                    if (0..sw).contains(&cursor.pos.x) && (0..sh).contains(&cursor.pos.y) {
                        let scale = |n: i32, output: i32, input: i32| {
                            (n as f64 * output as f64 / input as f64).round() as i32
                        };
                        cursor.draw(
                            surface,
                            scale(cursor.pos.x - cursor.hx, w, sw),
                            scale(cursor.pos.y - cursor.hy, h, sh),
                            scale(cursor.w, w, sw).max(1),
                            scale(cursor.h, h, sh).max(1),
                        )?;
                    }
                }
            } else {
                // GetIconInfo allocates new GDI bitmaps. Refresh periodically
                // for animated cursors or recycled handles, and on shape change.
                let icon = HICON(info.hCursor.0);
                if let Some((_, _, value)) = state.cursor.as_ref().filter(|(old, at, _)| {
                    *old == icon && at.elapsed() < std::time::Duration::from_millis(250)
                }) {
                    packet = value.clone();
                } else if let Some(shape) = Cursor::shape(info).and_then(|c| c.packet()) {
                    state.cursor = Some((icon, std::time::Instant::now(), shape.clone()));
                    packet = shape;
                } else {
                    state.cursor = None;
                }
            }
        } else {
            state.cursor = None;
        }
        if redraw {
            convert(surface.read()?, &mut state.rgb);
        }
        expected.verify()?;
        // After a GDI probe DXGI can return an unchanged presentation
        // while still rebuilding all RGB rows. Invalidate recycled buffers.
        if updated != Some(false) || redraw || !had_reference {
            self.revision = self.revision.wrapping_add(1);
        }
        state.cached = updated.is_some();
        if state
            .duplication
            .as_ref()
            .is_some_and(|d| !direct || !d.system_memory)
            && updated != Some(false)
            && state.trial.observe(start.elapsed().as_micros())
        {
            state.duplication = None;
        }
        let damage = state
            .duplication
            .as_ref()
            .and_then(|d| d.damage)
            .filter(|_| direct && updated == Some(true))
            .map(|r| [r.left, r.top, r.right, r.bottom]);
        Ok((w as usize, h as usize, &state.rgb, packet, damage))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bench_prefers_fast_duplication_and_rejects_gdi_noise() {
        let mut fast = Trial::default();
        for t in [130_000, 4000, 5000] {
            assert!(!fast.observe(t));
        }
        assert!(!fast.probing_gdi());
        for (gdi, switch) in [(30_000, true), (59_000, false)] {
            let mut slow = Trial::default();
            for t in [50_000, 60_000, 90_000] {
                assert!(!slow.observe(t));
            }
            assert!(slow.probing_gdi());
            assert!(!slow.observe(gdi));
            assert!(!slow.observe(200_000));
            assert_eq!(slow.observe(gdi), switch);
            assert!(!slow.probing_gdi());
        }
    }
    #[test]
    fn vector_tail_and_unaligned_rows_match_scalar() {
        for n in (0..80).chain([2559, 2560, 2561]) {
            let input: Vec<_> = (0..n * 4 + 1).map(|i| (i * 31 + 7) as u8).collect();
            let mut actual = vec![144; n * 3 + 7];
            let mut expected = actual.clone();
            convert(&input[1..], &mut actual[3..3 + n * 3]);
            convert_scalar(&input[1..], &mut expected[3..3 + n * 3]);
            assert_eq!(actual, expected);
        }
    }
    #[test]
    fn pixel_order_ignores_alpha() {
        let mut rgb = [0; 6];
        convert(&[1, 2, 3, 4, 5, 6, 7, 8], &mut rgb);
        assert_eq!(rgb, [3, 2, 1, 7, 6, 5]);
    }
    #[test]
    fn scale_and_bounds() {
        for (quality, size) in [
            (720, (1280, 720)),
            (1080, (1920, 1080)),
            (1440, (2560, 1440)),
            (2160, (3840, 2160)),
        ] {
            assert_eq!(stream_size((3840, 2160), true, Some(quality)), size);
            assert_eq!(stream_size((640, 480), true, Some(quality)), (640, 480));
        }
        assert_eq!(stream_size((3840, 2160), true, None), (2560, 1440));
        assert_eq!(stream_size((3840, 2160), false, None), (1600, 900));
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

#[cfg(test)]
#[test]
#[ignore = "requires an interactive desktop; only prints timing data"]
fn compare_capture() {
    let display = select(None).unwrap();
    let mut capture = Capture::default();
    let t = std::time::Instant::now();
    capture.capture(display, true, None, false).unwrap();
    println!(
        "{} setup and first frame {:?}",
        capture.backend(),
        t.elapsed()
    );
    let available = capture.backend() == "DXGI";
    for mode in ["normal", "force readback", "GDI"] {
        if !available && mode != "normal" {
            break;
        }
        if mode == "GDI" {
            capture.state.as_mut().unwrap().duplication = None;
        }
        let mut samples = vec![];
        for _ in 0..14 {
            // Force a full staging-to-RGB conversion even when DXGI reports
            // no changes. This is not a GPU rendering or encoding benchmark.
            if mode == "force readback" {
                capture.state.as_mut().unwrap().cached = false;
            }
            let start = std::time::Instant::now();
            capture.capture(display, true, None, false).unwrap();
            samples.push(start.elapsed());
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        samples.sort_unstable();
        println!(
            "{} {mode} min {:?} p50 {:?} max {:?}",
            capture.backend(),
            samples[0],
            samples[7],
            samples[13]
        );
    }
}
