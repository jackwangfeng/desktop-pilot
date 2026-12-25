//! Session 0 owns TLS and relay only. A named pipe is created on demand,
//! after authentication, and is never shared between viewer connections.
use crate::system;
use pilot_core::direct::{Channel, Direct};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Security::{Authorization::*, SECURITY_ATTRIBUTES},
        Storage::FileSystem::*,
        System::{Pipes::*, RemoteDesktop::WTSGetActiveConsoleSessionId, Services::*},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};
const NAME: *const u16 = w!("DesktopPilotBroker");
const SYSTEM: *const u16 = w!("DesktopPilotSystem");
const PIPE: *const u16 = w!(r"\\.\pipe\DesktopPilotBroker.v1");
static STOP: AtomicBool = AtomicBool::new(false);
fn dir() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .parent()
        .ok_or_else(|| io::Error::other("missing directory"))?
        .into())
}

#[derive(Clone)]
struct Stream {
    file: Arc<File>,
    closed: Arc<AtomicBool>,
    desktop: bool,
}
impl Channel for Stream {
    fn stop(&self) {
        self.closed.store(true, Ordering::Release);
    }
}
impl Stream {
    fn new(file: File, desktop: bool) -> Self {
        Self {
            file: Arc::new(file),
            closed: Arc::default(),
            desktop,
        }
    }
    fn check(&self) -> io::Result<()> {
        if STOP.load(Ordering::Acquire) || self.closed.load(Ordering::Acquire) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        Ok(())
    }
}
impl Read for Stream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let start = Instant::now();
        loop {
            self.check()?;
            let mut available = 0;
            if unsafe {
                PeekNamedPipe(
                    self.file.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            if available != 0 {
                let size = b.len().min(available as usize);
                return (&*self.file).read(&mut b[..size]);
            }
            if start.elapsed()
                >= if self.desktop {
                    Duration::from_millis(100)
                } else {
                    Duration::from_secs(6)
                }
            {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}
impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let start = Instant::now();
        loop {
            self.check()?;
            let sent = match (&*self.file).write(&b[..b.len().min(65536)]) {
                Err(e) if e.raw_os_error() == Some(ERROR_NO_DATA as i32) => {
                    if unsafe {
                        PeekNamedPipe(
                            self.file.as_raw_handle(),
                            null_mut(),
                            0,
                            null_mut(),
                            null_mut(),
                            null_mut(),
                        )
                    } == 0
                    {
                        return Err(e);
                    }
                    0
                }
                res => res?,
            };
            match sent {
                0 if !b.is_empty() && start.elapsed() < Duration::from_secs(6) => {
                    thread::sleep(Duration::from_millis(1))
                }
                n => return Ok(n),
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn accept(sid: Option<&str>) -> io::Result<(Box<dyn Channel>, Box<dyn Channel>)> {
    // No FILE_CREATE_PIPE_INSTANCE for the interactive user.
    // In system mode, no user process may pose as the desktop worker.
    let user = sid.map_or(String::new(), |sid| format!("(A;;0x12019b;;;{sid})"));
    let acl = format!("D:P(A;;GA;;;SY)(A;;GA;;;LS){user}\0");
    let mut sd = null_mut();
    let raw = unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl.encode_utf16().collect::<Vec<_>>().as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as _,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let handle = CreateNamedPipeW(
            PIPE,
            PIPE_ACCESS_DUPLEX,
            PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            8,
            8192,
            262144,
            0,
            &sa,
        );
        LocalFree(sd);
        handle
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_handle(raw) };
    let start = Instant::now();
    loop {
        if STOP.load(Ordering::Acquire) || start.elapsed() > Duration::from_millis(650) {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if unsafe { ConnectNamedPipe(raw, null_mut()) } == 0 {
            match unsafe { GetLastError() } {
                ERROR_PIPE_LISTENING => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                ERROR_PIPE_CONNECTED => (),
                _ => return Err(io::Error::last_os_error()),
            }
        }
        let mut session = 0;
        if unsafe { GetNamedPipeClientSessionId(raw, &mut session) } == 0
            || session == 0
            || session != unsafe { WTSGetActiveConsoleSessionId() }
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let stream = Stream::new(file, false);
        return Ok((Box::new(stream.clone()), Box::new(stream)));
    }
}

unsafe extern "system" fn control(code: u32) {
    if matches!(code, SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN) {
        STOP.store(true, Ordering::Release);
    }
}
fn reporter(name: *const u16) -> Option<impl Fn(u32, u32)> {
    let status = unsafe { RegisterServiceCtrlHandlerW(name, Some(control)) };
    if status.is_null() {
        return None;
    }
    Some(move |state, flags| unsafe {
        SetServiceStatus(
            status,
            &SERVICE_STATUS {
                dwServiceType: SERVICE_WIN32_OWN_PROCESS,
                dwCurrentState: state,
                dwControlsAccepted: flags,
                dwWaitHint: if state == SERVICE_STOP_PENDING {
                    15000
                } else {
                    0
                },
                ..Default::default()
            },
        );
    })
}
unsafe extern "system" fn system_main(_: u32, _: *mut *mut u16) {
    let Some(report) = reporter(SYSTEM) else {
        return;
    };
    report(
        SERVICE_RUNNING,
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
    );
    let _ = system::supervise(&STOP, |state| {
        if let Ok(root) = dir() {
            let _ = fs::write(root.join("system.status"), state);
        }
    });
    report(SERVICE_STOPPED, 0);
}
unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let Some(report) = reporter(NAME) else {
        return;
    };
    report(
        SERVICE_RUNNING,
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
    );
    let mut host: Option<Direct> = None;
    let mut next = Instant::now();
    while !STOP.load(Ordering::Acquire) {
        if Instant::now() >= next {
            next = Instant::now() + Duration::from_secs(3);
            if !host.as_ref().is_some_and(Direct::active) {
                drop(host.take());
                match start() {
                    Ok(new) => host = Some(new),
                    Err(e) => {
                        if let Ok(root) = dir() {
                            let _ = fs::write(
                                root.join("identity/status.json"),
                                serde_json::json!({"ok":false,"error":e.to_string()}).to_string(),
                            );
                        }
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(150));
    }
    report(SERVICE_STOP_PENDING, 0);
    drop(host);
    report(SERVICE_STOPPED, 0);
}
fn start() -> io::Result<Direct> {
    let root = dir()?;
    let sid = fs::read_to_string(root.join("owner.sid"))?;
    let sid = sid.trim().to_owned();
    if !sid.starts_with("S-1-5-21-") || !sid[2..].bytes().all(|c| c == b'-' || c.is_ascii_digit()) {
        return Err(io::Error::other("bad owner SID"));
    }
    let sid = (!root.join(system::MARKER).exists()).then_some(sid);
    let host = Direct::start_resident(&root, Arc::new(move || accept(sid.as_deref())))
        .map_err(io::Error::other)?;
    let info = host.access_info(u32::MAX).map_err(io::Error::other)?;
    fs::write(
        root.join("identity/status.json"),
        serde_json::to_vec(&info)?,
    )?;
    Ok(host)
}
fn desktop_ready() -> bool {
    system::input_desktop().is_some_and(|name| name.eq_ignore_ascii_case("default"))
}
fn service_pid() -> Option<u32> {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return None;
        }
        let service = OpenServiceW(scm, NAME, SERVICE_QUERY_STATUS);
        CloseServiceHandle(scm);
        if service.is_null() {
            return None;
        }
        let mut info = SERVICE_STATUS_PROCESS::default();
        let mut n = 0;
        let ok = QueryServiceStatusEx(
            service,
            SC_STATUS_PROCESS_INFO,
            (&mut info as *mut SERVICE_STATUS_PROCESS).cast(),
            size_of_val(&info) as _,
            &mut n,
        );
        CloseServiceHandle(service);
        (ok != 0 && info.dwCurrentState == SERVICE_RUNNING && info.dwProcessId != 0)
            .then_some(info.dwProcessId)
    }
}
fn connect() -> Option<Stream> {
    unsafe {
        let raw = CreateFileW(
            PIPE,
            FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
            0,
            null(),
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
            null_mut(),
        );
        if raw == INVALID_HANDLE_VALUE {
            return None;
        }
        let file = File::from_raw_handle(raw);
        let mut pid = 0;
        if GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) == 0
            || service_pid() != Some(pid)
        {
            eprintln!("Broker unavailable: pid={pid} service={:?}", service_pid());
            return None;
        }
        if SetNamedPipeHandleState(raw, &PIPE_NOWAIT, null(), null()) == 0 {
            eprintln!("Pipe state: {}", io::Error::last_os_error());
            return None;
        }
        Some(Stream::new(file, true))
    }
}
/// Returns after the local stop hotkey.
fn desktop(system: bool) -> io::Result<()> {
    if system != dir()?.join(system::MARKER).exists() {
        return Err(io::Error::other("not the installed desktop mode"));
    }
    if system {
        system::enable();
    }
    let cfg: serde_json::Value = serde_json::from_slice(&fs::read(dir()?.join("sharing.json"))?)?;
    let writable = cfg["startup"]["control"]
        .as_bool()
        .ok_or_else(|| io::Error::other("missing grant"))?;
    if unsafe {
        RegisterHotKey(
            null_mut(),
            0x4450,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            VK_F11 as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    println!("DesktopPilot desktop agent | control={writable} | Ctrl+Alt+F11 to stop sharing");
    let notice = if system {
        Some(system::Notice::new(writable)?)
    } else {
        None
    };
    let mut active: Vec<(Stream, thread::JoinHandle<()>)> = Vec::new();
    let mut current = None;
    'share: loop {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            if msg.message == WM_HOTKEY {
                break 'share;
            }
            unsafe { DispatchMessageW(&msg) };
        }
        active.retain(|(_, worker)| !worker.is_finished());
        if let Some(notice) = &notice {
            notice.show(!active.is_empty());
        }
        let ready = if system {
            // Each stream belongs to one desktop. After a switch, the viewer
            // stays connected and asks for a full frame from a new stream.
            let input = system::input_desktop();
            let same = input == current;
            current = input;
            same && current.is_some()
        } else {
            desktop_ready()
        };
        if !ready {
            for (stream, _) in &active {
                stream.stop()
            }
        } else if active.len() < 6
            && let Some(stream) = connect()
        {
            let worker = stream.clone();
            let handle = thread::spawn(move || {
                let _ = crate::host::serve_pipe(worker, writable, system);
            });
            active.push((stream, handle));
        }
        thread::sleep(Duration::from_millis(80));
    }
    for (stream, _) in &active {
        stream.stop()
    }
    for (_, worker) in active {
        let _ = worker.join();
    }
    Ok(())
}
pub fn run() -> io::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some(mode @ ("--service" | "--system-service")) => {
            let system = mode == "--system-service";
            let table = [
                SERVICE_TABLE_ENTRYW {
                    lpServiceName: if system { SYSTEM } else { NAME }.cast_mut(),
                    lpServiceProc: Some(if system { system_main } else { service_main }),
                },
                SERVICE_TABLE_ENTRYW::default(),
            ];
            if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
        Some("--desktop") => desktop(false),
        Some("--system-desktop") => {
            desktop(true)?;
            std::process::exit(system::STOPPED_LOCALLY as i32)
        }
        // Only the opt-in logon task supervises a desktop. A normal exit
        // (including the stop hotkey) must never bring sharing back.
        Some("--supervise") => {
            let exe = std::env::current_exe()?;
            for delay in [0, 2, 5, 15] {
                thread::sleep(Duration::from_secs(delay));
                let status = std::process::Command::new(&exe).arg("--desktop").status()?;
                if status.success() || status.code() == Some(0xc000013au32 as i32) {
                    return Ok(());
                }
                eprintln!("DesktopPilot desktop exited: {status}");
            }
            Err(io::Error::other("desktop restart limit reached"))
        }
        Some("--provision-stdin") => {
            let cfg: serde_json::Value = serde_json::from_reader(io::stdin().lock().take(4096))?;
            Direct::provision_resident(&dir()?, &cfg).map_err(io::Error::other)
        }
        _ => Err(io::Error::other("pilot-service --service | --desktop")),
    }
}
