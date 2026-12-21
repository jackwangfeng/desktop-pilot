use super::*;
use desktop_pilot::backend::CLASS;
use std::{
    ffi::CString,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleA,
    UI::WindowsAndMessaging::*,
};
struct Surface(HDC);
fn rgb(v: u32) -> u32 {
    v.swap_bytes() >> 8
}
impl Canvas for Surface {
    fn rect(&self, x: i16, y: i16, w: u16, h: u16, color: u32) {
        unsafe {
            let b = CreateSolidBrush(rgb(color));
            FillRect(
                self.0,
                &RECT {
                    left: x.into(),
                    top: y.into(),
                    right: x as i32 + w as i32,
                    bottom: y as i32 + h as i32,
                },
                b,
            );
            DeleteObject(b);
        }
    }
    fn text(&self, x: i16, y: i16, s: &str, color: u32, big: bool) {
        unsafe {
            let size = if big { 24 } else { 16 };
            let f = CreateFontA(
                -size,
                0,
                0,
                0,
                if big { 700 } else { 400 },
                0,
                0,
                0,
                1,
                0,
                0,
                4,
                0,
                c"Segoe UI".as_ptr().cast(),
            );
            let prev = SelectObject(self.0, f);
            SetBkMode(self.0, TRANSPARENT as i32);
            SetTextColor(self.0, rgb(color));
            TextOutA(
                self.0,
                x.into(),
                y as i32 - size,
                s.as_ptr(),
                s.len() as i32,
            );
            SelectObject(self.0, prev);
            DeleteObject(f);
        }
    }
}
// State bits are local to this window and accessed only on its message thread.
const PRESSED: isize = 1;
const DONE: isize = 2;
const SLOW: isize = 4;
unsafe extern "system" fn procedure(h: HWND, m: u32, w: usize, l: isize) -> isize {
    unsafe {
        let state = GetWindowLongPtrA(h, GWLP_USERDATA);
        match m {
            WM_PRINTCLIENT => {
                draw(&Surface(w as HDC), state & DONE != 0);
                GdiFlush();
                return 1;
            }
            WM_PAINT => {
                let mut p = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut p);
                draw(&Surface(dc), state & DONE != 0);
                EndPaint(h, &p);
            }
            WM_LBUTTONDOWN if hit(l as i16, (l >> 16) as i16, state & DONE != 0) => {
                SetWindowLongPtrA(h, GWLP_USERDATA, state | PRESSED);
            }
            WM_LBUTTONUP => {
                if state & PRESSED != 0 && hit(l as i16, (l >> 16) as i16, state & DONE != 0) {
                    if interactive() {
                        SetWindowLongPtrA(h, GWLP_USERDATA, (state & !PRESSED) ^ DONE);
                        InvalidateRect(h, null(), 0);
                        UpdateWindow(h);
                        return 0;
                    }
                    SetWindowLongPtrA(h, GWLP_USERDATA, state | DONE);
                    if state & SLOW != 0 {
                        InvalidateRect(h, null(), 0);
                        UpdateWindow(h);
                        SetTimer(h, 1, 900, None);
                    } else {
                        DestroyWindow(h);
                    }
                } else if interactive() {
                    SetWindowLongPtrA(h, GWLP_USERDATA, state & !PRESSED);
                } else {
                    DestroyWindow(h);
                }
            }
            WM_TIMER => {
                DestroyWindow(h);
            }
            WM_DESTROY => PostQuitMessage((state & DONE != 0) as i32),
            _ => return DefWindowProcA(h, m, w, l),
        }
        0
    }
}
pub fn start_window(
    title: String,
    right: bool,
) -> Result<(std::thread::JoinHandle<()>, u64), &'static str> {
    let _ = SIDE.set(Some(right));
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        if let Err(e) = open(&title, false, Some(tx)) {
            eprintln!("{e}");
        }
    });
    let id = rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "fixture_error")?;
    Ok((handle, id))
}
pub fn window(title: &str, slow: bool) -> Result<bool, Box<dyn std::error::Error>> {
    open(title, slow, None)
}
fn open(
    title: &str,
    slow: bool,
    ready: Option<std::sync::mpsc::Sender<u64>>,
) -> Result<bool, Box<dyn std::error::Error>> {
    let name = CString::new(title)?;
    unsafe {
        let instance = GetModuleHandleA(null());
        let class = WNDCLASSA {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: CLASS.as_ptr(),
            ..Default::default()
        };
        if RegisterClassA(&class) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let style = WS_POPUP;
        let mut r = RECT {
            right: 480,
            bottom: 280,
            ..Default::default()
        };
        AdjustWindowRect(&mut r, style, 0);
        let h = CreateWindowExA(
            WS_EX_NOACTIVATE,
            CLASS.as_ptr(),
            name.as_ptr().cast(),
            style,
            120,
            110,
            r.right - r.left,
            r.bottom - r.top,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if h.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        if slow {
            SetWindowLongPtrA(h, GWLP_USERDATA, SLOW);
        }
        ShowWindow(h, SW_SHOWNOACTIVATE);
        UpdateWindow(h);
        if let Some(sender) = ready {
            sender.send(h as u64)?;
        } else {
            println!("ready {}", h as usize);
        }
        let mut msg = MSG::default();
        loop {
            match GetMessageA(&mut msg, null_mut(), 0, 0) {
                -1 => return Err(std::io::Error::last_os_error().into()),
                0 => return Ok(msg.wParam == 1),
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageA(&msg);
                }
            }
        }
    }
}
