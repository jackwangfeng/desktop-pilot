//! Authenticated loopback JSONL. Each client owns a pinned UIA tree and frame history.
use crate::{input::Input, screen, uia::Tree, window};
use pilot_core::Session;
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
const LIMIT: u64 = 8192;

#[derive(Default)]
struct Revocation {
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
        guard.retain(|s| s.strong_count() > 0);
        if guard.len() >= 6 {
            return Err("busy");
        }
        guard.push(Arc::downgrade(socket));
        Ok(())
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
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

pub struct Server {
    revoke: Arc<Revocation>,
    worker: JoinHandle<()>,
}

impl Server {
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
                            let initial = initial.clone();
                            let token = token.clone();
                            let control = control.clone();
                            if let Ok(worker) = thread::Builder::new()
                                .name("pilot-view".into())
                                .spawn(move || {
                                    let _keep = copy;
                                    let mut session =
                                        Connection::new(xid, initial, desktop, writable);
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
        Ok((Self { revoke, worker }, uri))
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
    let mut input = BufReader::new(socket);
    let mut timeout = Duration::from_secs(5);
    while revoke.check().is_ok() {
        let (reply, close) =
            match request(&mut input, token, revoke, timeout, || session.input.tick()) {
                Ok(None) => break,
                Err(error) => (json!({"ok":false,"error":error}), true),
                Ok(Some(req)) => {
                    timeout = Duration::from_secs(120);
                    let reply = session.dispatch(req, revoke).unwrap_or_else(|error| {
                        session.input.release();
                        session.last_frame = None;
                        session.core.reset();
                        json!({"ok":false,"error":error})
                    });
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

struct Connection {
    display: Option<screen::Display>,
    last_frame: Option<(u64, (usize, usize), Instant)>,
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

impl Connection {
    fn new(xid: u32, pin: Value, desktop: bool, writable: bool) -> Self {
        Self {
            display: None,
            last_frame: None,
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

    fn info(&self) -> Result<Value> {
        let current = window::info(self.xid)?;
        identity(&self.pin, &current)?;
        Ok(current)
    }

    fn list(&mut self) -> Result<Value> {
        self.listed.clear();
        self.listed = if self.desktop {
            window::list()?
        } else {
            vec![self.info()?]
        };
        Ok(
            json!({"ok":true,"scope":if self.desktop{"desktop"}else{"single"},"selected":self.xid,"windows":self.listed,"writable":self.writable}),
        )
    }

    fn select(&mut self, req: &Value) -> Result<Value> {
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

    fn snapshot(&mut self, live: bool) -> Result<Value> {
        let current = self.info()?;
        let pid = current["pid"].as_u64().ok_or("window_changed")? as u32;
        let controls = match self.tree.as_mut() {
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

    fn screen_frame(
        &mut self,
        display: screen::Display,
        req: &Value,
        revoke: &Revocation,
    ) -> Result<Value> {
        if req["op"] != "live" {
            return Err("invalid_action");
        }
        display.verify()?;
        let mut accepted = None;
        if let Some(events) = req.get("input") {
            if !self.writable {
                return Err("read_only");
            }
            let (seq, source, time) = self.last_frame.take().ok_or("expired_frame")?;
            let events = events
                .as_array()
                .filter(|e| (1..=8).contains(&e.len()))
                .ok_or("invalid_input")?;
            if req["base"].as_u64() != Some(seq) || time.elapsed() >= Duration::from_secs(3) {
                return Err("expired_frame");
            }
            accepted = Some(true);
            for e in events {
                revoke.check()?;
                display.verify()?;
                if self.input.apply(e, source, display).is_err() {
                    self.input.release();
                    accepted = Some(false);
                    break;
                }
            }
        }
        revoke.check()?;
        let (w, h, rgb, cursor) = screen::capture(display, req["hd"] == true, !self.writable)?;
        revoke.check()?;
        let sample = json!({"width":w,"height":h,"request":{"op":"encode","base":req["base"]}});
        let mut reply = self.core.process(&sample, &rgb, &mut |_, _| None)?;
        reply["window"] = json!({"title":"DesktopPilot","xid":0,"rect":[0,0,w,h]});
        reply["controls"] = json!([]);
        reply["desktop"] = json!(true);
        if self.writable {
            let seq = reply["video"]["seq"].as_u64().ok_or("capture_failed")?;
            self.last_frame = Some((seq, (w, h), Instant::now()));
            reply["control"] = json!(true);
            reply["instant"] = json!(true);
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
        if let Some(display) = self.display {
            return self.screen_frame(display, &req, revoke);
        }
        let live = match req["op"].as_str() {
            Some("list_windows") => return self.list(),
            Some("select_window") => return self.select(&req),
            Some("focus_window") => {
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
        let before = self.snapshot(live)?;
        revoke.check()?;
        let (width, height, mut rgb) = window::capture(self.xid)?;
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
        let after = self.snapshot(live)?;
        self.reads += 1;
        let input = json!({"request":req,"state":before,"after":after,"width":width,"height":height,"reads":self.reads,"damage":false});
        let reply = self.core.process(&input, &rgb, &mut |_, _| None)?;
        if live {
            return Ok(reply);
        }
        if reply["ok"] != true || reply["execute"] != true {
            return Err("invalid_action");
        }
        if self.info()? != after["window"] {
            return Err("unstable_window");
        }
        revoke.check()?;
        self.tree.as_ref().ok_or("uia_unavailable")?.act(
            reply["id"].as_str().ok_or("invalid_action")?,
            reply["op"].as_str().ok_or("invalid_action")?,
            reply["value"].as_str(),
        )?;
        Ok(json!({"ok":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        revoke.stop();
        assert_eq!(s.dispatch(req, &revoke), Err("stopped"));
    }
}
