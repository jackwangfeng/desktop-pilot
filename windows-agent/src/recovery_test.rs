//! Only run in an interactive test session. Never exercises a system/security prompt.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    thread,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{POINT, RECT},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

#[test]
#[ignore = "opens and clicks a dedicated, ordinary test dialog on the interactive desktop"]
fn desktop_pause_and_modal() {
    let display = screen::select(None).unwrap();
    let (server, endpoint) = host::Server::start(0, false, true, Some(display)).unwrap();
    let (addr, token) = endpoint
        .strip_prefix("pilot://")
        .unwrap()
        .split_once('#')
        .unwrap();
    let open = || {
        let s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
        BufReader::new(s)
    };
    let call = |s: &mut BufReader<TcpStream>, mut req: Value| {
        req["token"] = json!(token);
        writeln!(s.get_mut(), "{req}").unwrap();
        let mut line = String::new();
        s.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let start = json!({"op":"live","base":null,"hd":true});
    // No global hotkey registration, production settings or LAN listener.
    *HOST.lock().unwrap() = Some(Active {
        ai: false,
        display: Some(display),
        write: true,
        server,
        endpoint: endpoint.clone(),
        direct: None,
        capture: None,
    });
    let mut first = open();
    let initial = call(&mut first, start.clone());
    assert_eq!(initial["ok"], true);
    screen::UNAVAILABLE.set(true);
    host_display_changed();
    assert_eq!(host_active(), 2);
    assert!(matches!(first.fill_buf(), Ok([]) | Err(_)));
    screen::UNAVAILABLE.set(false);
    assert_eq!(host_active(), 1);
    let mut fresh = open();
    let frame = call(
        &mut fresh,
        json!({"op":"live","hd":true,"base":initial["video"]["seq"],
        "input":[{"kind":"up","x":0,"y":0}]}),
    );
    assert_eq!(frame["inputOk"], false);
    assert_eq!(frame["video"]["kind"], "full");
    println!("Original endpoint resumed, stale input rejected and full frame received");
    // A display that is only briefly missing pauses the same share.
    screen::SIMULATED_ERROR.set(Some("display_changed"));
    host_display_changed();
    assert_eq!(host_active(), 2);
    screen::SIMULATED_ERROR.set(None);
    assert_eq!(host_active(), 1);
    let mut fresh = open();
    let frame = call(&mut fresh, start.clone());
    assert_eq!(frame["video"]["kind"], "full");

    let modal = thread::spawn(|| unsafe {
        MessageBoxW(
            None,
            w!("DesktopPilot local test only"),
            w!("DesktopPilot recovery test"),
            MB_OKCANCEL | MB_TOPMOST | MB_SETFOREGROUND,
        )
    });
    thread::sleep(Duration::from_millis(800));
    let frame = call(&mut fresh, start);
    assert_eq!(frame["ok"], true);
    let size = &frame["video"]["size"];
    unsafe {
        let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        assert!(!old.0.is_null());
        let dialog = FindWindowW(w!("#32770"), w!("DesktopPilot recovery test")).unwrap();
        let mut pid = 0;
        GetWindowThreadProcessId(dialog, Some(&mut pid));
        assert_eq!(pid, std::process::id());
        let button = GetDlgItem(Some(dialog), IDOK.0).unwrap();
        let mut rect = RECT::default();
        GetWindowRect(button, &mut rect).unwrap();
        let point = POINT {
            x: (rect.left + rect.right) / 2,
            y: (rect.top + rect.bottom) / 2,
        };
        let scale = |x: i32, i: usize, offset: i32, span: i32| {
            assert!((0..span).contains(&(x - offset)));
            (x - offset) as u64 * size[i].as_u64().unwrap() / span as u64
        };
        let x = scale(point.x, 0, display.origin.0, display.size.0);
        let y = scale(point.y, 1, display.origin.1, display.size.1);
        assert_eq!(WindowFromPoint(point), button);
        assert_eq!(GetForegroundWindow(), dialog);
        let reply = call(
            &mut fresh,
            json!({"op":"live","hd":true,"base":frame["video"]["seq"],
            "input":[{"kind":"click","button":"left","count":1,"x":x,"y":y}]}),
        );
        SetThreadDpiAwarenessContext(old);
        assert_eq!(reply["inputOk"], true);
    }
    for _ in 0..40 {
        if modal.is_finished() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(modal.is_finished());
    assert_eq!(modal.join().unwrap(), IDOK);
    println!("Modal shown and confirmed by host input; IDOK verified");
    host_stop();
    assert_eq!(host_active(), 0);
}

/// Read-only probe for a manually initiated desktop transition. Never saves
/// frames or sends input. Only the test process knows the loopback token.
#[test]
#[ignore = "requires a logged in user and a manual desktop transition"]
fn observe_desktop_transition() {
    let display = screen::select(None).unwrap();
    let (server, endpoint) = host::Server::start(0, false, false, Some(display)).unwrap();
    let (addr, token) = endpoint
        .strip_prefix("pilot://")
        .unwrap()
        .split_once('#')
        .unwrap();
    *HOST.lock().unwrap() = Some(Active {
        ai: false,
        display: Some(display),
        write: false,
        server,
        endpoint: endpoint.clone(),
        direct: None,
        capture: None,
    });
    let started = std::time::Instant::now();
    let mut previous = None;
    while started.elapsed() < Duration::from_secs(180)
        && !std::path::Path::new("dp-observe84.stop").exists()
    {
        let state = host_active();
        let socket = TcpStream::connect_timeout(&addr.parse().unwrap(), Duration::from_millis(400));
        let listening = socket.is_ok();
        let frame = socket
            .and_then(|mut s| {
                s.set_read_timeout(Some(Duration::from_secs(2)))?;
                writeln!(s, "{}", json!({"op":"live","base":null,"token":token}))?;
                let mut line = String::new();
                BufReader::new(s).read_line(&mut line)?;
                let r: Value = serde_json::from_str(&line)?;
                Ok(r["ok"] == true && r["video"]["kind"] == "full")
            })
            .unwrap_or(false);
        let result = (state, listening, frame, display.verify().err());
        if previous != Some(result) {
            println!(
                "{} ms state={state} listen={listening} frame={frame} verify={:?}",
                started.elapsed().as_millis(),
                result.3
            );
            std::io::stdout().flush().unwrap();
            previous = Some(result);
        }
        thread::sleep(Duration::from_millis(500));
    }
    host_stop();
}

// No desktop handles are changed. Log just access decisions and errors, never
// screen contents, desktop names, pointer coordinates or application text.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Probe {
    session: Option<u32>,
    console: Option<u32>,
    interactive_station: Option<bool>,
    default_thread_desktop: Option<bool>,
    cursor_error: u32,
    input_desktop_error: u32,
    same: Option<bool>,
}

fn desktop_diagnostics() -> Probe {
    use windows_sys::Win32::{
        Foundation::{GetLastError, POINT},
        System::{
            RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId},
            StationsAndDesktops::*,
            Threading::GetCurrentThreadId,
        },
        UI::WindowsAndMessaging::GetCursorPos,
    };
    let name = |h| {
        let mut buf = [0u16; 256];
        let mut len = 0;
        let ok = unsafe {
            GetUserObjectInformationW(
                h,
                UOI_NAME,
                buf.as_mut_ptr().cast(),
                size_of_val(&buf) as u32,
                &mut len,
            )
        };
        (ok != 0).then_some(buf)
    };
    let matches = |buf: &[u16; 256], expected: &str| {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end]).eq_ignore_ascii_case(expected)
    };
    unsafe {
        let mut id = 0;
        let session = (ProcessIdToSessionId(std::process::id(), &mut id) != 0).then_some(id);
        let active = WTSGetActiveConsoleSessionId();
        let station = name(GetProcessWindowStation());
        let current = name(GetThreadDesktop(GetCurrentThreadId()));
        let mut point = POINT { x: 0, y: 0 };
        let cursor_error = if GetCursorPos(&mut point) == 0 {
            GetLastError()
        } else {
            0
        };
        let input = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        let (input_desktop_error, same) = if input.is_null() {
            (GetLastError(), None)
        } else {
            let same = name(input).zip(current).map(|(a, b)| a == b);
            CloseDesktop(input);
            (0, same)
        };
        Probe {
            session,
            console: (active != u32::MAX).then_some(active),
            interactive_station: station.map(|b| matches(&b, "WinSta0")),
            default_thread_desktop: current.map(|b| matches(&b, "Default")),
            cursor_error,
            input_desktop_error,
            same,
        }
    }
}

#[test]
#[ignore = "read-only session metadata, no screen capture or input"]
fn observe_session_metadata() {
    println!("{:?}", desktop_diagnostics());
}

#[test]
#[ignore = "explicit read-only LAN TLS test; requires a private working directory and PILOT_TEST_BIND"]
fn observe_tls_transition() {
    let ip = std::env::var("PILOT_TEST_BIND").unwrap();
    let display = screen::select(None).unwrap();
    let (server, endpoint) = host::Server::start(0, false, false, Some(display)).unwrap();
    let direct = Direct::start(&endpoint, &ip).unwrap();
    let mut invitation = std::fs::File::create_new("test.invite").unwrap();
    writeln!(invitation, "{}", direct.uri()).unwrap();
    drop(invitation);
    *HOST.lock().unwrap() = Some(Active {
        ai: false,
        display: Some(display),
        write: false,
        server,
        endpoint,
        direct: Some(direct),
        capture: None,
    });
    let now = std::time::Instant::now();
    let mut last = None;
    while now.elapsed() < Duration::from_secs(150) && !std::path::Path::new("finish").exists() {
        screen::SIMULATED_ERROR.set(
            match std::fs::read_to_string("simulate-pause")
                .as_deref()
                .map(str::trim)
            {
                Ok("access") => Some("desktop_access"),
                Ok("display") => Some("display_probe"),
                Ok(_) => Some("desktop_unavailable"),
                Err(_) => None,
            },
        );
        let state = host_active();
        let diag = desktop_diagnostics();
        if last.as_ref() != Some(&(state, diag.clone())) {
            println!("{}ms state={state} {diag:?}", now.elapsed().as_millis());
            std::io::stdout().flush().unwrap();
            last = Some((state, diag));
        }
        thread::sleep(Duration::from_millis(250));
    }
    host_stop();
    let _ = std::fs::remove_file("test.invite");
}

#[test]
#[ignore = "interactive Windows clipboard interop, needs a private temporary working directory"]
fn clipboard_webdesk_interop() {
    use pilot_core::direct::Clipboard;
    use std::{fs, path::Path};
    let Ok(bind) = std::env::var("PILOT_TEST_CLIPBOARD_BIND") else { return };
    let display = screen::select(None).unwrap();
    let (server, endpoint) = host::Server::start(0, false, true, Some(display)).unwrap();
    let direct = Direct::start_invitation(&endpoint, &bind, false).unwrap();
    direct.enable_clipboard(Arc::new(clipboard::SystemClipboard));
    direct.enable_copy_out(Arc::new(clipboard::SystemClipboard));
    let local = "汉🙂\n".repeat(131072);
    let remote = "测🙂!".repeat(131072);
    fs::write("invite.tmp", direct.uri()).unwrap();
    fs::rename("invite.tmp", "invite.txt").unwrap();
    let mut verified = false;
    for _ in 0..900 {
        if Path::new("stop").exists() { break; }
        if !verified && Path::new("verify").exists() {
            if clipboard::SystemClipboard.read().is_ok_and(|t| t == local) {
                verified = true;
                fs::write("verified", b"1048576").unwrap();
                thread::sleep(Duration::from_millis(450));
                clipboard::SystemClipboard.write(&remote).unwrap();
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    drop(direct);
    server.stop();
    let _ = fs::remove_file("invite.txt");
    assert!(verified);
}
