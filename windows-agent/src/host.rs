//! Authenticated loopback JSONL. Each client owns a pinned UIA tree and frame history.
use crate::{input::Input, screen, uia::Tree, window};
use pilot_core::{Session, direct::DesktopPause, display::Grace};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: u64 = 8192 + 6 * pilot_core::direct::MAX_CLIPBOARD_BYTES as u64;

#[derive(Default)]
struct Revocation {
    paused: AtomicBool,
    stopped: AtomicBool,
    active: Mutex<Vec<std::sync::Weak<TcpStream>>>,
}

impl Revocation {
    fn check(&self) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            Err("stopped")
        } else {
            Ok(())
        }
    }

    fn register(&self, socket: &Arc<TcpStream>) -> Result<()> {
        let mut guard = self.active.lock().unwrap_or_else(|p| p.into_inner());
        self.check()?;
        if self.paused.load(Ordering::Acquire) {
            return Err("desktop_unavailable");
        }
        guard.retain(|s| s.strong_count() > 0);
        if guard.len() >= 6 {
            return Err("busy");
        }
        guard.push(Arc::downgrade(socket));
        Ok(())
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.disconnect();
    }

    fn disconnect(&self) {
        for socket in self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter_map(std::sync::Weak::upgrade)
        {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

type SharedDisplay = Arc<Mutex<screen::Modes>>;
pub struct Server {
    modes: Option<SharedDisplay>,
    missing: Grace,
    revoke: Arc<Revocation>,
    worker: JoinHandle<()>,
}

struct FastInput {
    display: SharedDisplay,
    revoke: Arc<Revocation>,
    input: Input,
}

impl pilot_core::direct::DesktopInput for FastInput {
    fn apply(&mut self, generation: u64, size: (usize, usize), events: &[Value]) -> bool {
        let Ok(modes) = self.display.lock() else {
            return false;
        };
        for e in events {
            if modes.generation != generation
                || self.revoke.paused.load(Ordering::Acquire)
                || self.revoke.check().is_err()
                || modes.current.verify().is_err()
                || self.input.apply(e, size, modes.current).is_err()
            {
                self.input.release();
                return false;
            }
        }
        true
    }
    fn release(&mut self) {
        self.input.release();
    }
    fn tick(&mut self) {
        self.input.tick();
    }
}

impl Server {
    pub fn enable_input(&self, direct: &pilot_core::direct::Direct) {
        if let Some(display) = &self.modes {
            direct.enable_input(Box::new(FastInput {
                display: display.clone(),
                revoke: self.revoke.clone(),
                input: Input::default(),
            }));
        }
    }

    pub fn start(
        xid: u32,
        desktop: bool,
        writable: bool,
        display: Option<screen::Display>,
    ) -> Result<(Self, String)> {
        let initial = if let Some(d) = display {
            if xid != 0 || desktop {
                return Err("invalid_options");
            }
            d.verify()?;
            Value::Null
        } else {
            let info = window::info(xid)?;
            if info["fits"] != true {
                return Err("unsupported_window_size");
            }
            info
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| "bind_failed")?;
        listener.set_nonblocking(true).map_err(|_| "bind_failed")?;
        let addr = listener.local_addr().map_err(|_| "bind_failed")?;
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| "entropy_unavailable")?;
        let token = format!(
            "{:032x}{:032x}",
            u128::from_be_bytes(random[..16].try_into().unwrap()),
            u128::from_be_bytes(random[16..].try_into().unwrap())
        );
        let uri = format!("pilot://{addr}#{token}");
        let revoke = Arc::new(Revocation::default());
        let control = revoke.clone();
        let modes = display.map(|d| Arc::new(Mutex::new(screen::Modes::new(d))));
        let shared = modes.clone();
        let worker = thread::Builder::new()
            .name("pilot-host".into())
            .spawn(move || {
                let mut clients = Vec::<JoinHandle<()>>::new();
                while control.check().is_ok() {
                    clients.retain(|h| !h.is_finished());
                    match listener.accept() {
                        Ok((socket, peer)) if peer.ip().is_loopback() => {
                            let Ok(copy) = socket.try_clone() else {
                                continue;
                            };
                            let copy = Arc::new(copy);
                            if control.register(&copy).is_err() {
                                continue;
                            }
                            let display = shared.clone();
                            let initial = initial.clone();
                            let token = token.clone();
                            let control = control.clone();
                            if let Ok(worker) = thread::Builder::new()
                                .name("pilot-view".into())
                                .spawn(move || {
                                    let _keep = copy;
                                    let mut session =
                                        Connection::new(xid, initial, desktop, writable);
                                    session.allow_uia_only = !desktop
                                        && display.is_none()
                                        && xid != 0
                                        && std::env::var_os("PILOT_UIA_REMOTE_CONTROLS").as_deref()
                                            == Some(std::ffi::OsStr::new("1"));
                                    session.flat_forms = session.allow_uia_only
                                        && std::env::var_os("PILOT_UIA_FLAT_FORMS").as_deref()
                                            == Some(std::ffi::OsStr::new("1"));
                                    session.display = display;
                                    let _ = serve(socket, &token, &control, &mut session);
                                })
                            {
                                clients.push(worker)
                            }
                        }
                        Ok(_) => continue,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(20))
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                control.stop();
                for client in clients {
                    let _ = client.join();
                }
            })
            .map_err(|_| "worker_unavailable")?;
        Ok((
            Self {
                revoke,
                worker,
                modes,
                missing: Grace::default(),
            },
            uri,
        ))
    }

    // WM_DISPLAYCHANGE can be delivered synchronously during a worker's mode
    // change. Never wait on that worker from the UI thread.
    pub fn display_state(&self) -> Result<Option<DesktopPause>> {
        let Some(display) = &self.modes else {
            return Ok(None);
        };
        match display.try_lock() {
            Ok(m) => {
                let state = m.current.verify();
                if state != Err("display_changed") {
                    self.missing.clear();
                }
                match state {
                    Ok(()) => Ok(None),
                    Err("desktop_access") => Ok(Some(DesktopPause::Access)),
                    Err("desktop_unavailable") => Ok(Some(DesktopPause::Unavailable)),
                    Err("display_probe" | "dpi_unavailable") => Ok(Some(DesktopPause::Display)),
                    // Wait briefly for the same monitor, with capture and input
                    // paused. Never silently retarget a different one.
                    Err("display_changed") if !self.missing.expired(Instant::now()) => {
                        Ok(Some(DesktopPause::Display))
                    }
                    Err(error) => Err(error),
                }
            }
            Err(std::sync::TryLockError::WouldBlock) => Err("probe_busy"),
            Err(_) => Err("display_changed"),
        }
    }

    pub fn paused(&self) -> bool {
        self.revoke.paused.load(Ordering::Acquire)
    }

    pub fn pause(&self, paused: bool) {
        if !self.revoke.paused.swap(paused, Ordering::AcqRel) && paused {
            self.revoke.disconnect();
        }
    }

    pub fn stop(self) {
        self.revoke.stop();
        // Ensure native calls, listener and COM objects are gone before DLL unload.
        let _ = self.worker.join();
    }
}

fn request(
    reader: &mut impl BufRead,
    token: &str,
    revoke: &Revocation,
    timeout: Duration,
    mut tick: impl FnMut(),
) -> Result<Option<Value>> {
    let mut bytes = Vec::new();
    let start = Instant::now();
    let mut limited = reader.take(LIMIT + 1);
    loop {
        revoke.check()?;
        tick();
        if start.elapsed() >= timeout {
            return Err("connection_closed");
        }
        match limited.read_until(b'\n', &mut bytes) {
            Ok(0) if bytes.is_empty() => return Ok(None),
            Ok(_) => break,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            Err(_) => return Err("connection_closed"),
        }
    }
    if bytes.len() as u64 > LIMIT || bytes.last() != Some(&b'\n') {
        return Err("invalid_length");
    }
    let mut req: Value = serde_json::from_slice(&bytes).map_err(|_| "bad_request")?;
    let given = req
        .as_object_mut()
        .and_then(|m| m.remove("token"))
        .ok_or("unauthorized")?;
    if given.as_str() != Some(token) {
        return Err("unauthorized");
    }
    Ok(Some(req))
}

// Start one local frame while the viewer receives and decodes its predecessor.
// No speculative response crosses the wire until its exact request arrives.
type Grant = Option<(u64, (usize, usize), Instant, Option<[usize; 5]>)>;
struct Prepared {
    grant: Grant,
    cursor: Option<Value>,
    request: Value,
    reply: Value,
    ready: Instant,
}

fn next_request(mut req: Value, reply: &Value) -> Option<Value> {
    if req["op"] != "live"
        || req["cacheBackground"] != true
        || req["motionCopy"] != true
        || req["fastDesktop"] != true
        || req.get("input").is_some()
        || reply["desktop"] != true
        || !matches!(reply["video"]["kind"].as_str(), Some("patch" | "mjpeg"))
    {
        return None;
    }
    req["base"] = json!(reply["video"]["seq"].as_u64()?);
    Some(req)
}

// A speculative frame has already advanced the encoder's reference. A
// compact JPEG hint may change between requests. Finish the pending frame
// before applying the new hint so that a quality switch doesn't force a
// full lossless resync. All other request fields must match exactly.
fn prepared_matches(mut prepared: Value, requested: &Value) -> bool {
    if prepared == *requested {
        return true;
    }
    if !prepared.is_object() || !requested.is_object() {
        return false;
    }
    match (
        prepared.get("compactPreview"),
        requested.get("compactPreview"),
    ) {
        (None, Some(Value::Bool(true))) => prepared["compactPreview"] = Value::Bool(true),
        (Some(Value::Bool(true)), None) => {
            prepared.as_object_mut().unwrap().remove("compactPreview");
        }
        _ => return false,
    }
    prepared == *requested
}

fn serve(
    socket: TcpStream,
    token: &str,
    revoke: &Revocation,
    session: &mut Connection,
) -> std::io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    socket.set_write_timeout(Some(Duration::from_secs(8)))?;
    socket.set_read_timeout(Some(Duration::from_millis(150)))?;
    serve_stream(socket, token, revoke, session)
}

fn serve_stream(
    socket: impl Read + Write,
    token: &str,
    revoke: &Revocation,
    session: &mut Connection,
) -> std::io::Result<()> {
    let mut input = BufReader::new(socket);
    let mut timeout = Duration::from_secs(5);
    let pipeline = std::env::var_os("PILOT_PIPELINE").as_deref() != Some(std::ffi::OsStr::new("0"));
    let mut pending: Option<Prepared> = None;

    while revoke.check().is_ok() {
        let mut next = None;
        let (reply, close) =
            match request(&mut input, token, revoke, timeout, || session.input.tick()) {
                Ok(None) => break,
                Err(error) => (json!({"ok":false,"error":error}), true),
                Ok(Some(req)) => {
                    timeout = Duration::from_secs(120);
                    let cached = pending.take().and_then(|frame| {
                        let modes = session.display.as_ref()?.lock().ok()?;
                        if prepared_matches(frame.request, &req)
                            && frame.ready.elapsed() < Duration::from_millis(250)
                            && modes.generation == session.generation
                            && modes.current.verify().is_ok()
                        {
                            session.last_frame = frame.grant;
                            session.last_cursor = frame.cursor;
                            Some(frame.reply)
                        } else {
                            // Never grant input on an unseen sequence. The encoder
                            // emits a full frame on the resulting base mismatch.

                            session.last_cursor = None;
                            None
                        }
                    });
                    let reply = cached
                        .map(Ok)
                        .unwrap_or_else(|| session.dispatch(req.clone(), revoke))
                        .unwrap_or_else(|error| {
                            session.input.release();
                            session.last_frame = None;
                            session.core.reset();
                            json!({"ok":false,"error":error,"desktop":session.display.is_some()})
                        });
                    if pipeline {
                        next = next_request(req, &reply);
                    }
                    (reply, false)
                }
            };
        if revoke.check().is_err() {
            break;
        }
        let mut bytes = serde_json::to_vec(&reply)?;
        bytes.push(b'\n');
        input.get_mut().write_all(&bytes)?;
        if close {
            break;
        }
        if let Some(req) = next {
            let published = session.last_frame;
            let cursor = session.last_cursor.clone();
            let generation = session.generation;
            if let Ok(reply) = session.dispatch(req.clone(), revoke)
                && session.generation == generation
            {
                let grant = std::mem::replace(&mut session.last_frame, published);
                let cursor = std::mem::replace(&mut session.last_cursor, cursor);
                pending = Some(Prepared {
                    request: req,
                    reply,
                    ready: Instant::now(),
                    grant,
                    cursor,
                });
            } else {
                session.last_frame = None;
                session.last_cursor = None;
            }
        }
    }
    Ok(())
}

fn identity(expected: &Value, actual: &Value) -> Result<()> {
    if ["xid", "pid", "title"]
        .iter()
        .all(|k| !expected[k].is_null() && expected[k] == actual[k])
    {
        Ok(())
    } else {
        Err("window_changed")
    }
}

/// One UIA apartment per local session. No server, network or desktop input.
pub struct LocalWindow {
    connection: Connection,
    revoke: Revocation,
}

impl LocalWindow {
    pub fn open(xid: u32, writable: bool) -> Result<Self> {
        let pin = window::info(xid)?;
        if pin["fits"] != true {
            return Err("unsupported_window_size");
        }
        let mut connection = Connection::new(xid, pin, false, writable);
        connection.arbitration = window::Arbitration::local()?;
        Ok(Self {
            connection,
            revoke: Revocation::default(),
        })
    }

    pub fn dispatch(&mut self, request: Value) -> Value {
        match self.connection.dispatch(request, &self.revoke) {
            Ok(reply) => reply,
            Err(error) => {
                if error == "user_takeover" {
                    self.revoke.stopped.store(true, Ordering::Release);
                }
                self.connection.core.reset();
                json!({"ok":false, "error":error})
            }
        }
    }
}

// The viewer only receives a per-connection change counter, never HWNDs or titles.
fn desktop_focus() -> Option<[usize; 5]> {
    use windows::Win32::UI::WindowsAndMessaging::{GUITHREADINFO, GetGUIThreadInfo};
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(0, &mut info) }.ok()?;
    if info.hwndActive.0.is_null() || info.hwndFocus.0.is_null() {
        return None;
    }
    Some([
        info.hwndActive.0 as usize,
        info.hwndFocus.0 as usize,
        info.hwndMenuOwner.0 as usize,
        info.hwndCapture.0 as usize,
        info.hwndMoveSize.0 as usize,
    ])
}

// Report only the visible client area of the focused control, in the
// same pixel space as the frame. No HWND, title or control text is sent.
fn client_rect(handle: usize, display: screen::Display, w: usize, h: usize) -> Option<[usize; 4]> {
    use windows::Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::GetClientRect,
    };
    let hwnd = HWND(handle as *mut _);
    let mut rect = RECT::default();
    let mut origin = POINT::default();
    unsafe {
        GetClientRect(hwnd, &mut rect).ok()?;
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
    }
    let axis = |position: i32, extent: i32, offset: i32, span: i32, out: usize| {
        if span <= 0 || extent <= 0 {
            return None;
        }
        let start = i64::from(position) - i64::from(offset);
        let span = i64::from(span);
        let a = start.clamp(0, span) * out as i64 / span;
        let b = ((start + i64::from(extent)).clamp(0, span) * out as i64 + span - 1) / span;
        (b > a).then_some((a as usize, (b - a) as usize))
    };
    let (x, width) = axis(origin.x, rect.right, display.origin.0, display.size.0, w)?;
    let (y, height) = axis(origin.y, rect.bottom, display.origin.1, display.size.1, h)?;
    Some([x, y, width, height])
}

// Bound automatic browser work to the foreground client. Prefer the visible
// renderer surface when Chromium exposes one. Never infer bounds from a title.
fn browser_rect(root: usize, display: screen::Display, w: usize, h: usize) -> Option<[usize; 4]> {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM},
            UI::WindowsAndMessaging::{
                EnumChildWindows, GetClassNameW, GetForegroundWindow, IsWindowVisible,
            },
        },
        core::BOOL,
    };
    if unsafe { GetForegroundWindow() }.0 as usize != root {
        return None;
    }
    let bounds = client_rect(root, display, w, h)?;
    unsafe extern "system" fn collect(child: HWND, arg: LPARAM) -> BOOL {
        let mut name = [0u16; 64];
        if unsafe { IsWindowVisible(child) }.as_bool() {
            let n = unsafe { GetClassNameW(child, &mut name) } as usize;
            if name[..n]
                .iter()
                .copied()
                .eq("Chrome_RenderWidgetHostHWND".encode_utf16())
            {
                // EnumChildWindows calls the callback synchronously.
                let list = unsafe { &mut *(arg.0 as *mut Vec<usize>) };
                list.push(child.0 as usize);
                return BOOL::from(list.len() < 32);
            }
        }
        BOOL::from(true)
    }
    let mut children = vec![];
    unsafe {
        let _ = EnumChildWindows(
            Some(HWND(root as *mut _)),
            Some(collect),
            LPARAM(std::ptr::from_mut(&mut children) as isize),
        );
    }
    let [left, top, bw, bh] = bounds;
    let surface = children
        .into_iter()
        .filter_map(|child| client_rect(child, display, w, h))
        .filter(|&[x, y, cw, ch]| {
            x >= left
                && y >= top
                && x + cw <= left + bw
                && y + ch <= top + bh
                && cw >= bw / 2
                && ch >= bh / 3
        })
        .max_by_key(|r| r[2] * r[3]);
    (unsafe { GetForegroundWindow() }.0 as usize == root).then_some(surface.unwrap_or(bounds))
}

struct Connection {
    /// A LocalSystem worker offers pixels and input, never UI Automation.
    screen_only: bool,
    allow_uia_only: bool,
    flat_forms: bool,
    uia_lease: bool,
    arbitration: Option<window::Arbitration>,
    capture: screen::Stream,
    display: Option<SharedDisplay>,
    ai_display: Option<SharedDisplay>,
    generation: u64,
    lease: Option<u64>,
    last_frame: Grant,
    guided_window: Option<Box<Connection>>,
    web: Option<(u64, Tree)>,
    web_identity: Vec<(String, String, String, Value)>,
    web_revision: u64,
    web_bindings: Vec<u64>,
    web_cursor: Option<crate::uia::WebCursor>,
    required_focus: Option<[usize; 5]>,
    focus: Option<[usize; 5]>,
    focus_epoch: u64,
    last_cursor: Option<Value>,
    input: Input,
    xid: u32,
    pin: Value,
    desktop: bool,
    writable: bool,
    listed: Vec<Value>,
    tree: Option<Tree>,
    core: Session,
    reads: u64,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.input.release();
        if let (Some(display), Some(lease)) = (&self.display, self.lease)
            && let Ok(mut modes) = display.lock()
        {
            modes.restore(lease);
        }
    }
}

impl Connection {
    fn new(xid: u32, pin: Value, desktop: bool, writable: bool) -> Self {
        Self {
            screen_only: false,
            allow_uia_only: false,
            flat_forms: false,
            uia_lease: false,
            arbitration: None,
            capture: screen::Stream::default(),
            display: None,
            ai_display: None,
            generation: 0,
            lease: None,
            last_frame: None,
            guided_window: None,
            web: None,
            web_identity: vec![],
            web_revision: 0,
            web_bindings: vec![],
            web_cursor: None,
            required_focus: None,
            focus: None,
            focus_epoch: 0,
            last_cursor: None,
            input: Input::default(),
            xid,
            pin,
            desktop,
            writable,
            listed: Vec::new(),
            tree: None,
            core: Session::new(writable),
            reads: 0,
        }
    }

    // A display password cannot authorize windows on other monitors.
    fn allowed_window(&self, w: &Value) -> bool {
        let Some(shared) = &self.ai_display else {
            return true;
        };
        let Ok(modes) = shared.lock() else {
            return false;
        };
        let d = modes.current;
        let Ok([x, y, width, height]) = serde_json::from_value::<[i32; 4]>(w["rect"].clone())
        else {
            return false;
        };
        d.verify().is_ok()
            && width > 0
            && height > 0
            && x >= d.origin.0
            && y >= d.origin.1
            && i64::from(x) + i64::from(width) <= i64::from(d.origin.0) + i64::from(d.size.0)
            && i64::from(y) + i64::from(height) <= i64::from(d.origin.1) + i64::from(d.size.1)
    }

    fn info(&self) -> Result<Value> {
        let current = window::info(self.xid)?;
        if !self.allowed_window(&current) {
            return Err("outside_scope");
        }
        identity(&self.pin, &current)?;
        Ok(current)
    }

    fn list(&mut self) -> Result<Value> {
        self.listed.clear();
        self.listed = if self.desktop {
            window::list()?
                .into_iter()
                .filter(|w| self.allowed_window(w))
                .collect()
        } else {
            vec![self.info()?]
        };
        Ok(
            json!({"ok":true,"scope":if self.desktop{"desktop"}else{"single"},"selected":self.xid,"windows":self.listed,"writable":self.writable}),
        )
    }

    fn select(&mut self, req: &Value) -> Result<Value> {
        self.uia_lease = false;
        self.core = Session::new(self.writable);
        let id = req["xid"]
            .as_u64()
            .and_then(|x| u32::try_from(x).ok())
            .filter(|x| *x != 0)
            .ok_or("invalid_window")?;
        let expected = if self.desktop {
            self.listed
                .iter()
                .find(|w| w["xid"] == id)
                .ok_or("window_not_listed")?
        } else if id == self.xid {
            &self.pin
        } else {
            return Err("outside_scope");
        };
        let actual = window::info(id)?;
        if !self.allowed_window(&actual) {
            return Err("outside_scope");
        }
        identity(expected, &actual)?;
        if actual["fits"] != true {
            return Err("unsupported_window_size");
        }
        self.xid = id;
        self.pin = actual;
        self.tree = None;
        self.reads = 0;
        Ok(json!({"ok":true,"window":self.pin}))
    }

    // Only the remote host of a pinned window can opt in. An action inherits
    // its observation mode, never a flag supplied by the action request.
    fn begin_uia_request(&mut self, live: bool, req: &Value) -> bool {
        let previous = std::mem::take(&mut self.uia_lease);
        self.allow_uia_only
            && !self.desktop
            && !self.screen_only
            && self.display.is_none()
            && self.ai_display.is_none()
            && self.arbitration.is_none()
            && self.required_focus.is_none()
            && self.xid != 0
            && if live {
                req["controls_only"] == true
            } else {
                previous
            }
    }

    fn snapshot(&mut self, live: bool, flat: bool) -> Result<Value> {
        let current = self.info()?;
        let pid = current["pid"].as_u64().ok_or("window_changed")? as u32;
        let controls = match self.tree.as_mut() {
            Some(tree) if flat => tree.flat_form(self.xid as i32 as isize, pid),
            Some(tree) => tree.snapshot(self.xid as i32 as isize, pid),
            None => Err("uia_unavailable"),
        };
        // Capture-only fallback. An empty control table grants no actions.
        let controls = match controls {
            Ok(rows) => rows,
            Err(_) if live => Vec::new(),
            Err(e) => return Err(e),
        };
        if self.info()? != current {
            return Err("unstable_window");
        }
        Ok(json!({"window":current,"controls":controls}))
    }

    fn inspect_browser(
        &mut self,
        focus: [usize; 5],
        display: screen::Display,
        seq: u64,
        frame_size: [usize; 2],
        offset: usize,
    ) -> Option<Value> {
        if focus[2..] != [0, 0, 0] || desktop_focus() != Some(focus) {
            return None;
        }
        let xid = focus[0] as u32;
        if xid as i32 as isize as usize != focus[0] {
            return None;
        }
        let window = window::info(xid).ok()?;
        let pid = window["pid"].as_u64()? as u32;
        let [l, t, w, h] = browser_rect(
            focus[0],
            display,
            display.size.0 as usize,
            display.size.1 as usize,
        )?;
        let x = display.origin.0 + l as i32;
        let y = display.origin.1 + t as i32;
        let mut tree = Tree::new().ok()?;
        let (mut controls, partial) = tree
            .web_page(
                windows::Win32::Foundation::HWND(focus[0] as _),
                pid,
                [x, y, x + w as i32, y + h as i32],
                offset,
                &mut self.web_cursor,
            )
            .ok()?;
        if controls.is_empty()
            || desktop_focus() != Some(focus)
            || window::info(xid).ok()? != window
        {
            return None;
        }
        // Export only frame-relative geometry. The window may span displays.
        for row in &mut controls {
            let rect: [i64; 4] = serde_json::from_value(row["rect"].clone()).ok()?;
            let mut bounds = [0usize; 4];
            for (axis, (origin, size)) in [
                (display.origin.0, display.size.0),
                (display.origin.1, display.size.1),
            ]
            .into_iter()
            .enumerate()
            {
                let start = usize::try_from(rect[axis].checked_sub(origin as i64)?).ok()?;
                let end = start.checked_add(usize::try_from(rect[axis + 2]).ok()?)?;
                let size = size as usize;
                if end > size || start >= end {
                    return None;
                }
                bounds[axis] = start.checked_mul(frame_size[axis])? / size;
                bounds[axis + 2] = end.checked_mul(frame_size[axis])?.div_ceil(size) - bounds[axis];
            }
            row["frame_rect"] = json!(bounds);
        }
        // Keep native identities local across grant refreshes, including
        // intervening video-only frames. Same labels can refer to a new tab.
        let identity = controls
            .iter()
            .map(|c| {
                (
                    c["document"].as_str().unwrap_or_default().to_owned(),
                    c["frame_document"].as_str().unwrap_or_default().to_owned(),
                    c["id"].as_str().unwrap_or_default().to_owned(),
                    c["caption_path"].clone(),
                )
            })
            .collect::<Vec<_>>();
        if self.web_identity != identity {
            self.web_revision = self.web_revision.checked_add(1)?;
            // A local generation per slot. Never expose runtime IDs, URLs or document IDs.
            self.web_bindings.resize(identity.len(), self.web_revision);
            for (index, key) in identity.iter().enumerate() {
                if self.web_identity.get(index) != Some(key) {
                    self.web_bindings[index] = self.web_revision;
                }
            }
            self.web_identity = identity;
        }
        for (row, generation) in controls.iter_mut().zip(&self.web_bindings) {
            row["binding"] = json!(generation);
        }
        self.web = Some((seq, tree));
        Some(
            json!({"ok":true,"controls_only":true,"web":true,"partial":partial,"controlStart":offset,"controlNext":self.web_cursor.as_ref()?.next(),"revision":self.web_revision,"window":window,"frame":seq.to_string(),"controls":controls}),
        )
    }

    fn inspect_foreground(
        &mut self,
        focus: [usize; 5],
        shared: &SharedDisplay,
        revoke: &Revocation,
    ) -> Option<Value> {
        if focus[2..] != [0, 0, 0] || !crate::desktop_apps::available() {
            return None;
        }
        let xid = focus[0] as u32;
        if xid as i32 as isize as usize != focus[0] {
            return None;
        }
        let pin = window::info(xid).ok()?;
        if pin["fits"] != true {
            return None;
        }
        let mut child = Box::new(Self::new(xid, pin, false, true));
        child.ai_display = Some(shared.clone());
        child.required_focus = Some(focus);
        child.generation = self.generation;
        let result = child
            .dispatch(
                json!({"op":"live","controls_only":true,"base":null}),
                revoke,
            )
            .ok()?;
        if desktop_focus() != Some(focus) || result["ok"] != true {
            return None;
        }
        self.guided_window = Some(child);
        Some(result)
    }

    fn check_guided(&self) -> Result<()> {
        if let Some(expected) = self.required_focus {
            let shared = self.ai_display.as_ref().ok_or("display_changed")?;
            if desktop_focus() != Some(expected)
                || shared.lock().map_err(|_| "display_changed")?.generation != self.generation
            {
                return Err("focus_changed");
            }
        }
        Ok(())
    }

    fn screen_frame(
        &mut self,
        shared: SharedDisplay,
        req: &Value,
        revoke: &Revocation,
    ) -> Result<Value> {
        if req["op"] != "live" {
            return Err("invalid_action");
        }
        let mut modes = shared.lock().map_err(|_| "display_changed")?;
        let display = modes.current;
        display.verify()?;
        let stale = self.generation != modes.generation;
        if stale {
            self.input.release();
            self.last_frame = None;
        }
        let guided = self.writable && !self.screen_only && req["guidedControls"] == true;
        if stale || req.get("input").is_some() {
            self.web_cursor = None;
        }
        let old_window = self.guided_window.take();
        let old_web = self.web.take();
        let mut accepted = None;
        let mut app_error = None;
        if let Some(events) = req.get("input") {
            if !self.writable {
                return Err("read_only");
            }
            let events = events
                .as_array()
                .filter(|e| (1..=8).contains(&e.len()))
                .ok_or("invalid_input")?;
            accepted = Some(false);
            if let Some((seq, source, time, prior_focus)) = self.last_frame.take()
                && req["base"].as_u64() == Some(seq)
                && time.elapsed() < Duration::from_secs(3)
            {
                let event = &events[0];
                if event["kind"] == "fillField" {
                    use windows::Win32::Foundation::{HWND, POINT};
                    let focus = prior_focus.ok_or("invalid_input")?;
                    let (w, h) = source;
                    let x = event["x"]
                        .as_u64()
                        .filter(|x| *x < w as u64)
                        .ok_or("invalid_input")? as usize;
                    let y = event["y"]
                        .as_u64()
                        .filter(|y| *y < h as u64)
                        .ok_or("invalid_input")? as usize;
                    let value = event["value"]
                        .as_str()
                        .filter(|s| {
                            !s.trim().is_empty()
                                && s.chars().count() <= 256
                                && !s.chars().any(char::is_control)
                        })
                        .ok_or("invalid_input")?;
                    if stale
                        || self.screen_only
                        || events.len() != 1
                        || focus[2..] != [0, 0, 0]
                        || !crate::desktop_apps::available()
                        || desktop_focus() != Some(focus)
                    {
                        return Err("invalid_input");
                    }
                    let pt = POINT {
                        x: display.origin.0
                            + ((2 * x + 1) * display.size.0 as usize / (2 * w)) as i32,
                        y: display.origin.1
                            + ((2 * y + 1) * display.size.1 as usize / (2 * h)) as i32,
                    };
                    let guard = || {
                        revoke.check()?;
                        display.verify()?;
                        if revoke.paused.load(Ordering::Acquire)
                            || time.elapsed() >= Duration::from_secs(3)
                            || !desktop_focus()
                                .is_some_and(|f| f[0] == focus[0] && f[2..] == [0, 0, 0])
                            || crate::desktop_apps::foreground() != "browser"
                            || !browser_rect(focus[0], display, w, h).is_some_and(|[l, t, r, b]| {
                                x >= l && x - l < r && y >= t && y - t < b
                            })
                        {
                            return Err("focus_changed");
                        }
                        Ok(())
                    };
                    let result = Tree::new().map_err(|_| "field_not_found").and_then(|tree| {
                        tree.fill_web_edit(HWND(focus[0] as _), pt, value, None, guard)
                    });
                    accepted = Some(result.is_ok());
                    app_error = result.err();
                } else if event["kind"] == "control" {
                    if !guided
                        || stale
                        || events.len() != 1
                        || prior_focus.is_none()
                        || prior_focus != desktop_focus()
                        || !matches!(event["op"].as_str(), Some("invoke" | "set_text"))
                    {
                        return Err("invalid_input");
                    }
                    drop(modes);
                    let result = if let Some((bound, tree)) = old_web {
                        if bound != seq || event["frame"] != seq.to_string() {
                            return Err("expired_frame");
                        }
                        let guard = || {
                            revoke.check()?;
                            display.verify()?;
                            if revoke.paused.load(Ordering::Acquire)
                                || time.elapsed() >= Duration::from_secs(3)
                                || shared.lock().map_err(|_| "display_changed")?.generation
                                    != self.generation
                                || crate::desktop_apps::foreground() != "browser"
                                || !desktop_focus().is_some_and(|f| {
                                    Some(f) == prior_focus
                                        || (event["op"] == "set_text"
                                            && f[2..] == [0, 0, 0]
                                            && prior_focus.is_some_and(|old| old[0] == f[0]))
                                })
                            {
                                return Err("focus_changed");
                            }
                            Ok(())
                        };
                        tree.web_action(event, guard).map(|()| json!({"ok":true}))
                    } else {
                        old_window
                            .ok_or("expired_frame")?
                            .dispatch(event.clone(), revoke)
                    };
                    modes = shared.lock().map_err(|_| "display_changed")?;
                    match result {
                        Ok(r) if r["ok"] == true => accepted = Some(true),
                        Err(
                            reason @ ("field_not_empty" | "field_not_editable" | "field_not_found"
                            | "stale_image" | "stale_controls" | "unstable_window"
                            | "focus_changed"),
                        ) => app_error = Some(reason),
                        _ => {}
                    }
                } else if events.len() == 1
                    && matches!(
                        event["kind"].as_str(),
                        Some("openApp" | "focusApp" | "runDialog")
                    )
                {
                    revoke.check()?;
                    display.verify()?;
                    self.input.release();
                    let app = event["app"].as_str().unwrap_or("");
                    let result = if self.screen_only || !crate::desktop_apps::available() {
                        Err("unsupported_input")
                    } else {
                        match event["kind"].as_str() {
                            Some("openApp") => crate::desktop_apps::open(app)
                                .then_some(())
                                .ok_or("launch_failed"),
                            Some("focusApp") => crate::desktop_apps::focus(app),
                            _ => self.input.apply(event, source, display),
                        }
                    };
                    accepted = Some(result.is_ok());
                    app_error = result.err();
                } else if events.iter().any(|e| e["kind"] == "resolution") {
                    self.input.release();
                    revoke.check()?;
                    if events.len() == 1 && modes.change(&events[0]) {
                        self.lease = Some(modes.generation);
                        accepted = Some(true);
                    }
                } else {
                    accepted = Some(true);
                    let submit = events.len() > 1
                        && events
                            .last()
                            .is_some_and(|v| v["kind"] == "key" && v["key"] == "enter")
                        && events[..events.len() - 1]
                            .iter()
                            .all(|v| v["kind"] == "text");
                    for (index, e) in events.iter().enumerate() {
                        revoke.check()?;
                        display.verify()?;
                        let keyboard = matches!(
                            e["kind"].as_str(),
                            Some(
                                "text"
                                    | "key"
                                    | "shortcut"
                                    | "pasteText"
                                    | "physical"
                                    | "switchIme"
                                    | "toggleIme"
                            )
                        );
                        if (submit || (keyboard && prior_focus.is_some()))
                            && (prior_focus.is_none() || desktop_focus() != prior_focus)
                        {
                            if index == 0 {
                                app_error = Some("focus_changed");
                            }
                            accepted = Some(false);
                            break;
                        }
                        if self.input.apply(e, source, display).is_err() {
                            self.input.release();
                            accepted = Some(false);
                            break;
                        }
                    }
                }
            }
        }
        revoke.check()?;
        let changed = self.generation != modes.generation;
        self.generation = modes.generation;
        let packet = modes.packet();
        // Never hold the display lock over GDI readback. A concurrent mode
        // change invalidates the capture and its input grant.
        let current = modes.current;
        drop(modes);
        let before = if self.writable { desktop_focus() } else { None };
        let (w, h, rgb, cursor, damage) = self.capture.read(
            current,
            req["hd"] == true,
            req["quality"].as_u64(),
            !self.writable,
            self.generation,
            req["cacheBackground"] == true,
            changed || req.get("input").is_some() || req["base"].is_null(),
        )?;
        if shared.lock().map_err(|_| "display_changed")?.generation != self.generation {
            return Err("display_changed");
        }
        revoke.check()?;
        let base = if changed { &Value::Null } else { &req["base"] };
        let sample = json!({"width":w,"height":h,"request":{"op":"encode","base":base,"fastDesktop":req["fastDesktop"] == true,"adaptiveMotion":req["adaptiveMotion"]==true,"cacheBackground":req["cacheBackground"]==true,"previewRepair":req["previewRepair"]==true,"compactPreview":req["compactPreview"]==true,"motionCopy":req["motionCopy"]==true,"damage":damage}});
        let mut reply = self.core.process(&sample, rgb, &mut |_, _| None)?;
        self.capture.active = matches!(reply["video"]["kind"].as_str(), Some("patch" | "mjpeg"));
        reply["window"] = json!({"title":"DesktopPilot","xid":0,"rect":[0,0,w,h]});
        reply["controls"] = json!([]);
        reply["desktop"] = json!(true);
        reply["displayModes"] = packet;
        if self.writable {
            let seq = reply["video"]["seq"].as_u64().ok_or("capture_failed")?;
            if !self.screen_only && crate::desktop_apps::available() {
                reply["windowsApp"] = json!(crate::desktop_apps::foreground());
            }
            if let Some(reason) = app_error {
                reply["appError"] = json!(reason);
            }
            reply["control"] = json!(true);
            reply["instant"] = json!(true);
            reply["ime"] = json!(true);
            reply["winIme"] = json!(true);
            reply["pasteText"] = json!(true);
            let focus = before.filter(|v| Some(*v) == desktop_focus());
            self.last_frame = Some((seq, (w, h), Instant::now(), focus));
            if self.focus != focus || changed {
                self.focus_epoch = self.focus_epoch.wrapping_add(1);
                self.focus = focus;
            }
            if let Some(target) = focus {
                if let Some(rect) = client_rect(target[1], current, w, h) {
                    reply["focusRect"] = json!(rect);
                }
                if reply["windowsApp"] == "browser"
                    && let Some(rect) = browser_rect(target[0], current, w, h)
                {
                    reply["browserRect"] = json!(rect);
                    reply["browserFill"] = json!(true);
                }
                reply["focusEpoch"] = json!(self.focus_epoch);
                if guided {
                    let tree = if reply["windowsApp"] == "browser" {
                        self.inspect_browser(
                            target,
                            current,
                            seq,
                            [w, h],
                            req["controlStart"].as_u64().unwrap_or_default() as usize,
                        )
                    } else {
                        self.inspect_foreground(target, &shared, revoke)
                    };
                    if let Some(tree) = tree {
                        revoke.check()?;
                        reply["guidedWindow"] = tree;
                    }
                }
            }
            reply["displayGeneration"] = json!(self.generation);
            if let Some(ok) = accepted {
                reply["inputOk"] = json!(ok);
            }
            if req["base"].is_null() || self.last_cursor.as_ref() != Some(&cursor) {
                reply["cursor"] = cursor.clone();
                self.last_cursor = Some(cursor);
            }
        }
        Ok(reply)
    }

    fn dispatch(&mut self, req: Value, revoke: &Revocation) -> Result<Value> {
        revoke.check()?;
        if revoke.paused.load(Ordering::Acquire) {
            return Err("desktop_unavailable");
        }
        if self.screen_only && req["op"] != "live" {
            return Err("outside_scope");
        }
        if req["op"] == "password_ai"
            && self.arbitration.is_none()
            && self.lease.is_none()
            && self.reads == 0
        {
            if let Some(display) = self.display.take() {
                self.ai_display = Some(display);
                self.desktop = true;
            }
            return Ok(
                json!({"ok":true,"scope":if self.desktop{"desktop"}else{"single"},"writable":self.writable}),
            );
        }
        if let Some(display) = self.display.clone() {
            return self.screen_frame(display, &req, revoke);
        }
        if let Some(a) = &self.arbitration {
            if !matches!(req["op"].as_str(), Some("live" | "invoke" | "set_text")) {
                return Err("outside_scope");
            }
            if self.writable {
                a.check(self.xid)?;
            }
        }
        let live = match req["op"].as_str() {
            Some("list_windows") => return self.list(),
            Some("select_window") => return self.select(&req),
            Some("focus_window") => {
                self.uia_lease = false;
                self.core = Session::new(self.writable);
                if !self.writable {
                    return Err("read_only");
                }
                self.info()?;
                revoke.check()?;
                window::focus(self.xid)?;
                return Ok(json!({"ok":true,"window":self.info()?}));
            }
            Some("live") => true,
            Some("invoke" | "set_text") if self.writable => false,
            Some("invoke" | "set_text") => return Err("read_only"),
            _ => return Err("invalid_action"),
        };
        if self.tree.is_none() {
            self.tree = Tree::new().ok();
        }
        let mut perf = ControlTimer::start(live);
        let uia_only = self.begin_uia_request(live, &req);
        let before = self.snapshot(live && !uia_only, uia_only && self.flat_forms)?;
        if uia_only && before["window"]["fits"] != true {
            return Err("unsupported_window_size");
        }
        perf.mark("tree1");
        revoke.check()?;
        let reply = if uia_only || matches!(self.arbitration, Some(window::Arbitration::Background))
        {
            let command = if live {
                if req["controls_only"] != true {
                    return Err("outside_scope");
                }
                json!({"op":"observe"})
            } else {
                req.clone()
            };
            // A write already compares the full fresh snapshot with its
            // observation in Session, then Tree::act revalidates live ancestry.
            if live && !uia_only && self.snapshot(false, false)? != before {
                return Err("unstable_window");
            }
            revoke.check()?;
            let mut reply = self.core.process(
                &json!({"request":command,"state":before}),
                &[],
                &mut |_, _| None,
            )?;
            if live {
                reply["controls_only"] = json!(true);
                if uia_only {
                    self.uia_lease = true;
                    reply["validation"] = json!("uia");
                }
            }
            reply
        } else {
            let (width, height, mut rgb) = window::capture(self.xid)?;
            perf.mark("capture");
            if !live {
                // Frequent WM_PRINT calls can repeatedly sample the same caret
                // phase. Wait a blink interval before requesting another image.
                // Only an exact pixel match may pass Session::process below.
                let deadline = Instant::now() + Duration::from_millis(1700);
                // SAFETY: this only reads the user session's blink interval.
                let blink = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCaretBlinkTime() };
                let interval = Duration::from_millis(match blink {
                    100..=750 => u64::from(blink),
                    _ => 535,
                });
                while self.core.wait_for_caret(&req, &before, &rgb)
                    && std::time::Instant::now() < deadline
                {
                    let next = (Instant::now() + interval).min(deadline);
                    while let Some(left) = next.checked_duration_since(Instant::now()) {
                        revoke.check()?;
                        thread::sleep(left.min(Duration::from_millis(30)));
                    }
                    revoke.check()?;
                    let (w, h, pixels) = window::capture(self.xid)?;
                    if (w, h) != (width, height) {
                        return Err("unstable_window");
                    }
                    self.reads += 1;
                    rgb = pixels;
                }
            }
            revoke.check()?;
            perf.mark("caret");
            let after = self.snapshot(live, false)?;
            perf.mark("tree2");
            self.reads += 1;
            let input = json!({"request":req,"state":&before,"after":after,"width":width,"height":height,"reads":self.reads,"damage":false});
            self.core.process(&input, &rgb, &mut |_, _| None)?
        };
        perf.mark("core");
        if live {
            return Ok(reply);
        }
        if reply["ok"] != true || reply["execute"] != true {
            return Err("invalid_action");
        }
        if self.info()? != before["window"] {
            return Err("unstable_window");
        }
        revoke.check()?;
        self.check_guided()?;
        perf.mark("check");
        self.tree.as_ref().ok_or("uia_unavailable")?.act(
            reply["id"].as_str().ok_or("invalid_action")?,
            reply["op"].as_str().ok_or("invalid_action")?,
            reply["value"].as_str(),
            matches!(self.arbitration, Some(window::Arbitration::Background)),
            || {
                revoke.check()?;
                self.check_guided()?;
                if let Some(a) = &self.arbitration {
                    a.check(self.xid)?;
                }
                Ok(())
            },
        )?;
        perf.mark("act");
        Ok(json!({"ok":true}))
    }
}

// Host-local, opt-in timing only. Do not log window names, values or frame tokens.
struct ControlTimer(Option<(std::ffi::OsString, Instant, Value)>);
impl ControlTimer {
    fn start(read: bool) -> Self {
        Self(
            std::env::var_os("PILOT_UIA_TRACE")
                .filter(|p| std::path::Path::new(p).is_absolute())
                .map(|path| (path, Instant::now(), json!({"read":read}))),
        )
    }
    fn mark(&mut self, stage: &str) {
        if let Some((_, t, m)) = &mut self.0 {
            m[stage] = json!(t.elapsed().as_micros());
            *t = Instant::now();
        }
    }
}
impl Drop for ControlTimer {
    fn drop(&mut self) {
        if let Some((path, _, metrics)) = &self.0
            && let Ok(mut f) = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)
        {
            let _ = writeln!(f, "{metrics}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_window_uia_mode_requires_opt_in_and_one_fresh_observation() {
        let mut c = Connection::new(42, json!({}), false, true);
        let read = json!({"op":"live","controls_only":true});
        let write = json!({"op":"invoke","controls_only":true});
        assert!(!c.begin_uia_request(true, &read));
        c.allow_uia_only = true;
        assert!(c.begin_uia_request(true, &read));
        // A failed read never sets the lease. Action flags cannot authorize it.
        assert!(!c.begin_uia_request(false, &write));
        c.uia_lease = true;
        assert!(c.begin_uia_request(false, &write));
        assert!(!c.begin_uia_request(false, &write));
        c.uia_lease = true;
        assert!(!c.begin_uia_request(true, &json!({"op":"live"})));
        assert!(!c.begin_uia_request(false, &write));
        c.desktop = true;
        assert!(!c.begin_uia_request(true, &read));
        c.desktop = false;
        c.screen_only = true;
        assert!(!c.begin_uia_request(true, &read));
        c.screen_only = false;
        c.required_focus = Some([0; 5]);
        assert!(!c.begin_uia_request(true, &read));
    }

    #[test]
    #[ignore = "changes resolution; run only on an isolated test desktop with multiple modes"]
    fn isolated_mode_switch_and_disconnect() {
        let initial = screen::select(None).unwrap();
        let shared = Arc::new(Mutex::new(screen::Modes::new(initial)));
        let mut controller = Connection::new(0, Value::Null, false, true);
        controller.display = Some(shared.clone());
        let mut observer = Connection::new(0, Value::Null, false, true);
        observer.display = Some(shared.clone());
        let revoke = Revocation::default();
        let first = json!({"op":"live","quality":720});
        let old = observer.dispatch(first.clone(), &revoke).unwrap();
        let reply = controller.dispatch(first, &revoke).unwrap();
        let modes = &reply["displayModes"];
        println!("{modes}");
        let target = modes["modes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| **m != modes["current"])
            .unwrap();
        let update = json!({
            "op":"live","quality":2160,"base":reply["video"]["seq"],
            "input":[{"kind":"resolution","width":target[0],"height":target[1]}]
        });
        let mut read_only = Connection::new(0, Value::Null, false, false);
        read_only.display = Some(shared.clone());
        assert_eq!(
            read_only.dispatch(update.clone(), &revoke),
            Err("read_only")
        );
        let next = controller.dispatch(update, &revoke).unwrap();
        assert_eq!(next["inputOk"], true);
        assert_eq!(next["displayModes"]["current"], *target);
        if target[0].as_u64().unwrap() <= 3840 && target[1].as_u64().unwrap() <= 2160 {
            assert_eq!(next["video"]["size"], *target);
        }
        assert_eq!(next["video"]["kind"], "full");
        let stale = json!({"op":"live","base":old["video"]["seq"],"input":[{"kind":"resolution","restore":true}]});
        let blocked = observer.dispatch(stale, &revoke).unwrap();
        assert_eq!(blocked["inputOk"], false);
        assert_eq!(blocked["displayModes"]["current"], *target);
        let resized = observer
            .dispatch(json!({"op":"live","quality":720}), &revoke)
            .unwrap();
        assert!(resized["video"]["size"][0].as_u64().unwrap() <= 1280);
        assert!(resized["video"]["size"][1].as_u64().unwrap() <= 720);
        assert_eq!(resized["displayModes"]["current"], *target);
        drop(controller);
        assert_eq!(screen::select(None).unwrap().size, initial.size);
    }
    #[test]
    fn authenticates_each_line_and_enforces_bound() {
        let mut input = &b"{\"token\":\"abc\",\"op\":\"live\"}\n{\"op\":\"live\"}\n"[..];
        assert_eq!(
            request(
                &mut input,
                "abc",
                &Revocation::default(),
                Duration::from_secs(1),
                || {}
            )
            .unwrap(),
            Some(json!({"op":"live"}))
        );
        assert_eq!(
            request(
                &mut input,
                "abc",
                &Revocation::default(),
                Duration::from_secs(1),
                || {}
            )
            .unwrap_err(),
            "unauthorized"
        );
        let long = vec![b'x'; 8193];
        assert_eq!(
            request(
                &mut long.as_slice(),
                "abc",
                &Revocation::default(),
                Duration::from_secs(1),
                || {}
            )
            .unwrap_err(),
            "invalid_length"
        );
        assert_eq!(
            request(
                &mut &b"{}"[..],
                "abc",
                &Revocation::default(),
                Duration::from_secs(1),
                || {}
            )
            .unwrap_err(),
            "invalid_length"
        );
    }
    #[test]
    fn rejects_identity_changes() {
        let pin = json!({"xid":99,"pid":123,"title":"Pinned"});
        for field in ["xid", "pid", "title"] {
            let mut next = pin.clone();
            next[field] = Value::Null;
            assert_eq!(identity(&pin, &next), Err("window_changed"));
        }
    }
    #[test]
    fn boundaries_before_native_access() {
        let mut s = Connection::new(7, json!({}), false, false);
        let revoke = Revocation::default();
        for op in ["encode", "observe", "focus", "act"] {
            assert_eq!(s.dispatch(json!({"op":op}), &revoke), Err("invalid_action"));
        }
        for op in ["focus_window", "invoke", "set_text"] {
            assert_eq!(s.dispatch(json!({"op":op}), &revoke), Err("read_only"));
        }
        let req = json!({"op":"select_window","xid":8});
        assert_eq!(s.dispatch(req.clone(), &revoke), Err("outside_scope"));
        s.desktop = true;
        assert_eq!(s.dispatch(req.clone(), &revoke), Err("window_not_listed"));
        s.screen_only = true;
        for op in [
            "password_ai",
            "list_windows",
            "select_window",
            "focus_window",
            "invoke",
            "set_text",
        ] {
            assert_eq!(s.dispatch(json!({"op":op}), &revoke), Err("outside_scope"));
        }
        revoke.stop();
        assert_eq!(s.dispatch(req, &revoke), Err("stopped"));
    }
}

#[cfg(test)]
#[test]
#[ignore = "benchmarks the interactive desktop; only reports timings and byte counts"]
fn measure_desktop_frames() {
    let display = screen::select(None).unwrap();
    for quality in [None, Some(1080), Some(720)] {
        let mut session = Session::new(false);
        let mut grabber = screen::Capture::default();
        let mut base = Value::Null;
        let mut samples = vec![];
        for n in 0..31 {
            let start = Instant::now();
            let (w, h, rgb, _, _) = grabber.capture(display, true, quality, false).unwrap();
            let capture = start.elapsed();
            let sample = json!({"width":w,"height":h,"request":{"op":"encode","base":base}});
            let reply = session.process(&sample, rgb, &mut |_, _| None).unwrap();
            base = reply["video"]["seq"].clone();
            assert!(base.is_number());
            let bytes = serde_json::to_vec(&reply).unwrap().len();
            let total = start.elapsed();
            if n == 0 {
                println!("{w}x{h} first {total:?} {bytes} bytes");
            } else {
                samples.push((total, capture, total - capture, bytes));
            }
        }
        samples.sort_unstable();
        println!(
            "quality {quality:?} {} (total, capture, encode+json, bytes) p50 {:?} p95 {:?}",
            grabber.backend(),
            samples[15],
            samples[28]
        );
    }
}

#[cfg(test)]
#[test]
fn desktop_roundtrip() {
    use pilot_core::Encoder;
    let (w, h) = (577, 393);
    let mut enc = Encoder::default();
    let mut decoder = pilot_web::Decoder::default();
    let mut data = vec![17; w * h * 3];
    for (i, kind) in ["full", "patch", "same", "full", "full"]
        .into_iter()
        .enumerate()
    {
        if i == 1 {
            for (n, p) in data.iter_mut().enumerate() {
                *p = n as u8;
            }
        }
        let base = Some(i as u64);
        let video = if i == 3 {
            enc.encode(&data, w, h, base, &[], &mut |_, _| None)
                .unwrap()
        } else {
            enc.encode_fast(&data, w, h, base).unwrap()
        };
        assert_eq!(video["kind"], kind);
        let msg = json!({"ok":true,"desktop":true,"window":{"xid":0,"title":"DesktopPilot","rect":[0,0,w,h]},"controls":[],"video":video});
        if i == 1 {
            for (field, bad) in [
                (0, json!(u64::MAX)),
                (2, json!(0)),
                (3, json!(h + 1)),
                (4, json!("AAAA")),
            ] {
                let mut broken = msg.clone();
                broken["video"]["blocks"][0][field] = bad;
                assert!(decoder.decode(&broken.to_string()).is_err());
            }
            let mut broken = msg.clone();
            broken["video"]["blake3"] = json!("bad");
            assert!(decoder.decode(&broken.to_string()).is_err());
        }
        let frame = decoder.decode(&msg.to_string()).unwrap();
        assert!(
            frame
                .rgba
                .chunks_exact(4)
                .zip(data.chunks_exact(3))
                .all(|(a, b)| &a[..3] == b && a[3] == 255)
        );
    }
}

#[cfg(test)]
#[test]
#[ignore = "uses one local desktop snapshot in memory, reports only timings and sizes"]
fn measure_drag() {
    let display = screen::select(None).unwrap();
    let mut grabber = screen::Capture::default();
    let (w, h, background, _, _) = grabber.capture(display, true, None, false).unwrap();
    let (ww, wh) = (1000.min(w / 2), 700.min(h / 2));
    for fast in [false, true] {
        let mut session = Session::new(false);
        let mut decoder = pilot_web::Decoder::default();
        let mut stats = [vec![], vec![], vec![], vec![]];
        for i in 0..=20 {
            let mut rgb = background.to_vec();
            let x = (w - ww) / 4 + i * (w - ww) / 50;
            for y in 0..wh {
                let pos = ((y + h / 4) * w + x) * 3;
                let row = &mut rgb[pos..pos + ww * 3];
                row.fill(if y < 35 { 77 } else { 242 });
                if y >= 45 && y % 19 < 10 {
                    for (j, p) in row.chunks_exact_mut(3).enumerate() {
                        if j % 9 < 5 && j < ww - 40 && (j / 9 + y) % 5 != 0 {
                            p.fill((j % 128) as u8);
                        }
                    }
                }
            }
            let sample =
                json!({"width":w,"height":h,"request":{"op":"encode","base":i,"fastDesktop":fast}});
            let start = Instant::now();
            let mut msg = session.process(&sample, &rgb, &mut |_, _| None).unwrap();
            msg["window"] = json!({"title":"DesktopPilot","xid":0,"rect":[0,0,w,h]});
            msg["controls"] = json!([]);
            let s = msg.to_string();
            let encode = start.elapsed().as_micros();
            let frame = decoder.decode(&s).unwrap();
            let total = start.elapsed().as_micros();
            assert!(
                frame
                    .rgba
                    .chunks_exact(4)
                    .zip(rgb.chunks_exact(3))
                    .all(|(a, b)| &a[..3] == b)
            );
            if i > 0 {
                for (stat, v) in
                    stats
                        .iter_mut()
                        .zip([encode, total - encode, total, s.len() as u128])
                {
                    stat.push(v);
                }
            }
        }
        for (label, mut s) in ["encode_us", "decode_us", "total_us", "bytes"]
            .into_iter()
            .zip(stats)
        {
            s.sort_unstable();
            println!("{w}x{h} fast={fast} {label} p50={} p95={}", s[9], s[18]);
        }
    }
}

#[cfg(test)]
#[test]
fn desktop_motion_roundtrip() {
    motion_roundtrip(697, 481);
}

#[cfg(test)]
#[test]
fn desktop_parallel_motion_roundtrip() {
    // Exercise early hashing, partial last tiles and edits outside the hint.
    motion_roundtrip(1291, 787);
}

#[cfg(test)]
fn motion_roundtrip(w: usize, h: usize) {
    let mut session = Session::new(false);
    let mut decoder = pilot_web::Decoder::default();
    let mut seed = 42u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 24) as u8
    };
    let background: Vec<_> = (0..w * h * 3).map(|_| noise()).collect();
    let window: Vec<_> = (0..430 * 320 * 3).map(|_| noise()).collect();
    let mut last = (62usize, 52usize);
    for (seq, (x, y)) in [
        (62, 52),
        (97, 82),
        (83, 46),
        (83, 100),
        (24, 100),
        (35, 30),
        (32, 55),
    ]
    .into_iter()
    .enumerate()
    {
        let mut rgb = background.clone();
        for i in 0..320 {
            let pos = ((y + i) * w + x) * 3;
            rgb[pos..pos + 430 * 3].copy_from_slice(&window[i * 430 * 3..(i + 1) * 430 * 3]);
        }
        // Also change a pixel outside the motion hint.
        rgb[0] = seq as u8;
        let hint = [
            last.0.min(x),
            last.1.min(y),
            last.0.max(x) + 430,
            last.1.max(y) + 320,
        ];
        let sample = json!({"width":w,"height":h,"request":{"op":"encode","base":seq,"fastDesktop":true,"motionCopy":seq!=6,"damage":hint}});
        let mut msg = session.process(&sample, &rgb, &mut |_, _| None).unwrap();
        msg["window"] = json!({"title":"DesktopPilot","xid":0,"rect":[0,0,w,h]});
        msg["controls"] = json!([]);
        let copy = &msg["video"]["copyRect"];
        if (1..6).contains(&seq) {
            assert_eq!(copy, &json!([last.0, last.1, x, y, 430, 320]));
            for invalid in [
                json!([0, 0, 0, 0, 0, 3]),
                json!([0, 0, u64::MAX, 0, 10, 10]),
                json!([w, 0, 0, 0, 1, 1]),
                json!([0, 0, 1, 1, 2, 2]),
                json!([]),
            ] {
                let mut bad = msg.clone();
                bad["video"]["copyRect"] = invalid;
                assert!(decoder.decode(&bad.to_string()).is_err());
            }
        } else {
            assert!(copy.is_null());
        }
        let frame = decoder.decode(&msg.to_string()).unwrap();
        assert!(
            frame
                .rgba
                .chunks_exact(4)
                .zip(rgb.chunks_exact(3))
                .all(|(a, b)| &a[..3] == b && a[3] == 255)
        );
        last = (x, y);
    }
}

#[cfg(test)]
#[test]
fn desktop_adaptive_video() {
    for (w, h) in [(853usize, 511usize), (1921, 1081)] {
        let mut session = Session::new(false);
        let mut decoder = pilot_web::Decoder::default();
        let mut pixels = vec![0; w * h * 3];
        let mut seed = 432u32;
        // Random RGB exceeds the 1.5 MB patch limit even at 853x511.
        // Exercise immediate preview and the subsequent lossless repair.
        for (i, expected) in ["full", "mjpeg", "mjpeg", "mjpeg", "patch", "same"]
            .into_iter()
            .enumerate()
        {
            if i == 4 {
                // Wait beyond the 85 ms motion grace period.
                std::thread::sleep(Duration::from_millis(100));
            }
            if (1..4).contains(&i) {
                for p in &mut pixels {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *p = (seed >> 24) as u8;
                }
            }
            let req = json!({"width":w,"height":h,"request":{"op":"encode","base":i,"fastDesktop":true,"adaptiveMotion":true,"motionCopy":true}});
            let start = Instant::now();
            let mut msg = session.process(&req, &pixels, &mut |_, _| None).unwrap();
            msg["window"] = json!({"xid":0,"title":"test","rect":[0,0,w,h]});
            msg["controls"] = json!([]);
            assert_eq!(msg["video"]["kind"], expected);
            let wire = msg.to_string();
            let encoded = start.elapsed();
            if expected == "mjpeg" {
                assert!(wire.len() < pixels.len() / 2);
                for broken in [json!([]), json!(["bad"])] {
                    let mut bad = msg.clone();
                    bad["video"]["blocks"] = broken;
                    assert!(decoder.decode(&bad.to_string()).is_err());
                }
                let mut bad = msg.clone();
                bad["video"]["blake3"] = json!("incorrect");
                assert!(decoder.decode(&bad.to_string()).is_err());
            }
            let before = Instant::now();
            let frame = decoder.decode(&wire).unwrap();
            println!(
                "{w}x{h} {expected} bytes={} encode={encoded:?} decode={:?}",
                wire.len(),
                before.elapsed()
            );
            assert_eq!(frame.rgba.len(), w * h * 4);
            if expected != "mjpeg" {
                assert!(
                    frame
                        .rgba
                        .chunks_exact(4)
                        .zip(pixels.chunks_exact(3))
                        .all(|(a, b)| &a[..3] == b && a[3] == 255)
                );
            }
        }
    }
}

#[cfg(test)]
#[test]
fn pipeline_excludes_input_and_stationary_frames() {
    let req =
        json!({"op":"live","base":4,"motionCopy":true,"fastDesktop":true,"cacheBackground":true});
    let mut reply = json!({"desktop":true,"video":{"kind":"patch","seq":5}});
    assert_eq!(next_request(req.clone(), &reply).unwrap()["base"], 5);
    let mut with_input = req.clone();
    with_input["input"] = json!([{"kind":"click"}]);
    assert!(next_request(with_input, &reply).is_none());
    let mut old = req.clone();
    old.as_object_mut().unwrap().remove("cacheBackground");
    assert!(next_request(old, &reply).is_none());
    for kind in ["full", "same"] {
        reply["video"]["kind"] = json!(kind);
        assert!(next_request(req.clone(), &reply).is_none());
    }
}

#[cfg(test)]
#[test]
fn desktop_cached_background_roundtrip() {
    let (w, h) = (697usize, 481usize);
    let mut session = Session::new(false);
    let mut decoder = pilot_web::Decoder::default();
    let mut seed = 71u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 24) as u8
    };
    let bg: Vec<_> = (0..w * h * 3).map(|_| noise()).collect();
    let window: Vec<_> = (0..430 * 320 * 3).map(|_| noise()).collect();
    for (seq, (x, y)) in [(62, 52), (62, 52), (97, 82), (62, 52)]
        .into_iter()
        .enumerate()
    {
        let mut rgb = bg.clone();
        if seq != 0 {
            for i in 0..320 {
                let p = ((y + i) * w + x) * 3;
                rgb[p..p + 430 * 3].copy_from_slice(&window[i * 430 * 3..(i + 1) * 430 * 3]);
            }
        }
        if seq == 3 {
            rgb[(390 * w + 520) * 3] ^= 1;
        }
        let req = json!({"width":w,"height":h,"request":{"op":"encode","base":seq,"fastDesktop":true,"motionCopy":true,"cacheBackground":true,"damage":[62,52,527,402]}});
        let mut msg = session.process(&req, &rgb, &mut |_, _| None).unwrap();
        msg["window"] = json!({"title":"DesktopPilot","xid":0,"rect":[0,0,w,h]});
        msg["controls"] = json!([]);
        if seq == 0 {
            assert_eq!(msg["video"]["anchor"], true);
        }
        if seq == 2 {
            assert_eq!(msg["video"]["restore"].as_array().unwrap().len(), 2);
            assert_eq!(msg["video"]["blocks"], json!([]));
            for invalid in [
                json!([]),
                json!([[0, 0, 1, 1, 5, 5]]),
                json!([[0, 0, 0, 0, w + 1, 1]]),
            ] {
                let mut bad = msg.clone();
                bad["video"]["restore"] = invalid;
                assert!(decoder.decode(&bad.to_string()).is_err());
            }
        }
        if seq == 3 {
            assert_ne!(msg["video"]["blocks"], json!([]));
        }
        let frame = decoder.decode(&msg.to_string()).unwrap();
        assert!(
            frame
                .rgba
                .chunks_exact(4)
                .zip(rgb.chunks_exact(3))
                .all(|(a, b)| &a[..3] == b)
        );
    }
}

#[cfg(test)]
#[test]
fn prepared_frame_tolerates_only_preview_hint_transitions() {
    let normal = json!({"op":"live","base":9,"quality":1080});
    let mut compact = normal.clone();
    compact["compactPreview"] = json!(true);
    assert!(prepared_matches(normal.clone(), &compact));
    assert!(prepared_matches(compact.clone(), &normal));
    for (key, value) in [
        ("base", json!(10)),
        ("quality", json!(720)),
        ("input", json!([])),
        ("follow", json!(true)),
        ("compactPreview", json!("yes")),
    ] {
        let mut changed = compact.clone();
        changed[key] = value;
        assert!(!prepared_matches(normal.clone(), &changed));
        assert!(!prepared_matches(changed, &normal));
    }
}

/// One authenticated local service pipe, scoped to a fresh desktop lease.
pub(crate) fn serve_pipe(
    pipe: impl Read + Write,
    writable: bool,
    system: bool,
) -> std::io::Result<()> {
    let _desktop = crate::system::attach()?;
    let display = screen::select(None).map_err(std::io::Error::other)?;
    let mut session = Connection::new(0, Value::Null, false, writable);
    session.screen_only = system;
    session.display = Some(Arc::new(Mutex::new(screen::Modes::new(display))));
    serve_stream(pipe, "local-pipe", &Revocation::default(), &mut session)
}
