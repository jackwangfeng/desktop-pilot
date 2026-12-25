//! Native viewer mode for explicitly authorized, whole-display sessions.
use super::{
    Agent, BufRead, Duration, Frame, Instant, Observation, Value, io, json, region::Region, thread,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::mpsc::{self, RecvTimeoutError};

mod guide;
#[cfg(target_os = "linux")]
pub mod task;
pub use guide::ACTIONS;
pub const APPS: &[&str] = &[
    "powershell",
    "notepad",
    "explorer",
    "terminal",
    "textedit",
    "finder",
    "safari",
    "calculator",
];

// MCP publishes the union. Individual frames only advertise their host's subset.
const WINDOWS_APPS: &[&str] = APPS.split_at(3).0;
const MAC_APPS: &[&str] = APPS.split_at(3).1;

const HEARTBEAT: Duration = Duration::from_secs(5);
const IDLE: Duration = Duration::from_secs(900);
const RETRY_DELAYS: [u64; 4] = [250, 500, 1000, 2000];

/// One worker owns the ordered TLS stream. Background reads never produce
/// stdio messages and cannot interleave with a foreground input transaction.
pub struct Desktop {
    write: bool,
    requests: mpsc::Sender<Option<Value>>,
    worker: Option<thread::JoinHandle<()>>,
    replies: mpsc::Receiver<Value>,
}
impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.requests.send(None);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Desktop {
    pub fn login(input: &mut impl BufRead, write: bool) -> io::Result<Self> {
        Self::login_via(input, write, None)
    }
    pub fn login_via(input: &mut impl BufRead, write: bool, via: Option<&str>) -> io::Result<Self> {
        let viewer = super::lan::Viewer::login(input, via)?;
        let mut state = State::new(Agent::default(), write);
        state.viewer = Some(viewer);
        Self::spawn(state, HEARTBEAT, IDLE)
    }
    fn spawn(mut state: State, heartbeat: Duration, idle: Duration) -> io::Result<Self> {
        let write = state.write;
        let (requests, rx) = mpsc::channel();
        let (tx, replies) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("desktop-session".into())
            .spawn(move || {
                let mut activity = Instant::now();
                loop {
                    let remaining = idle.saturating_sub(activity.elapsed());
                    if remaining.is_zero() {
                        let _ = tx.send(fail("session_expired"));
                        break;
                    }
                    let tick = if state.baseline.is_some() {
                        heartbeat.saturating_sub(state.last_capture.elapsed())
                    } else {
                        remaining
                    };
                    match rx.recv_timeout(tick.min(remaining)) {
                        Ok(None) => break,
                        Ok(Some(request)) => {
                            let result = state.command(request);
                            if result["ok"] == true {
                                activity = Instant::now();
                            }
                            if tx.send(result).is_err() || state.stopped() {
                                break;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) if activity.elapsed() < idle => {
                            if let Err(reason) = state.heartbeat() {
                                if reason == "connection_lost" {
                                    state.disconnected();
                                } else {
                                    let _ = tx.send(fail(reason));
                                    break;
                                }
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        Ok(Self {
            write,
            requests,
            replies,
            worker: Some(worker),
        })
    }
    pub fn write_enabled(&self) -> bool {
        self.write
    }
    pub fn command(&mut self, request: Value) -> Value {
        let _ = self.requests.send(Some(request));
        self.replies.recv().unwrap_or_else(|_| fail("stopped"))
    }
}

pub fn pointer_event(mut req: Value, width: u64, height: u64) -> Result<Value, &'static str> {
    let obj = req.as_object_mut().ok_or("invalid_action")?;
    obj.remove("frame");
    let op = obj.remove("op").ok_or("invalid_action")?;
    let n = match op.as_str() {
        Some("move") => 2,
        Some("click") => {
            obj.entry("button").or_insert(json!("left"));
            obj.entry("count").or_insert(json!(1));
            if !matches!(obj["button"].as_str(), Some("left" | "right"))
                || !matches!(obj["count"].as_u64(), Some(1..=2))
            {
                return Err("invalid_action");
            }
            4
        }
        Some("drag") => 4,
        Some("scroll")
            if matches!(
                obj.get("dy").and_then(Value::as_i64),
                Some(-600..=-1 | 1..=600)
            ) =>
        {
            3
        }
        _ => return Err("invalid_action"),
    };
    let inside = |key: &str, max| {
        obj.get(key)
            .and_then(Value::as_u64)
            .is_some_and(|p| p < max)
    };
    if !inside("x", width)
        || !inside("y", height)
        || (op == "drag" && (!inside("toX", width) || !inside("toY", height)))
    {
        return Err("out_of_bounds");
    }
    if obj.len() != n {
        return Err("invalid_arguments");
    }
    obj.insert("kind".into(), op);
    Ok(req)
}

pub const KEYS: &[&str] = &[
    "enter",
    "backspace",
    "delete",
    "tab",
    "left",
    "right",
    "up",
    "down",
    "escape",
];
pub const HOTKEYS: &[&str] = &[
    "tab", "a", "c", "v", "x", "z", "s", "f", "w", "t", "l", "space", "n",
];

fn events(mut q: Value, width: u64, height: u64) -> Result<Vec<Value>, &'static str> {
    let op = q["op"].as_str().ok_or("invalid_action")?;
    let n = q.as_object().unwrap().len();
    let event = match op {
        "invoke" | "set_text" if n == if op == "invoke" { 3 } else { 4 } => {
            let id = q["id"]
                .as_str()
                .filter(|s| {
                    s.strip_prefix('c')
                        .and_then(|i| i.parse::<u16>().ok())
                        .is_some_and(|i| i < 512)
                })
                .ok_or("invalid_control")?;
            let mut e = json!({"kind":"control","action":op,"id":id});
            if op == "set_text" {
                let text = q["value"]
                    .as_str()
                    .filter(|s| {
                        !s.is_empty()
                            && s.chars().count() <= 256
                            && !s.chars().any(char::is_control)
                    })
                    .ok_or("invalid_text")?;
                e["value"] = json!(text);
            }
            e
        }
        "key" | "hotkey" if n == 3 => {
            let key = q["key"].as_str().ok_or("invalid_key")?;
            let (kind, allowed) = if op == "key" {
                ("key", KEYS)
            } else {
                ("shortcut", HOTKEYS)
            };
            if !allowed.contains(&key) {
                return Err("invalid_key");
            }
            json!({"kind":kind,"key":key})
        }
        "paste_text" if n == 3 => {
            let text = q["text"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 2048
                        && !s.contains('\0')
                        && json!(s).to_string().len() <= 3500
                })
                .ok_or("invalid_text")?;
            json!({"kind":"pasteText","text":text})
        }
        "switch_ime" if n == 2 => json!({"kind":"switchIme"}),
        "toggle_ime" if n == 2 => json!({"kind":"toggleIme"}),
        "physical"
            if n == 4
                && matches!(
                    q["usage"].as_u64(),
                    Some(4..=49 | 51..=56 | 75 | 78 | 84..=99)
                )
                && q["shift"].is_boolean() =>
        {
            json!({"kind":"physical","usage":q["usage"],"shift":q["shift"]})
        }
        "open_app" | "focus_window"
            if n == 3 && q["app"].as_str().is_some_and(|app| APPS.contains(&app)) =>
        {
            json!({"kind":if op=="open_app" {"openApp"} else {"focusApp"},"app":q["app"]})
        }
        "win_r" if n == 2 => json!({"kind":"runDialog"}),
        "type_text" | "type_and_enter" if n == 3 => {
            let text = q["text"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or("invalid_text")?;
            let mut parts = Vec::new();
            let mut start = 0;
            for (i, c) in text.char_indices() {
                if c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                    return Err("invalid_text");
                }
                if i + c.len_utf8() - start > 32 {
                    parts.push(json!({"kind":"text","text":&text[start..i]}));
                    start = i;
                }
            }
            parts.push(json!({"kind":"text","text":&text[start..]}));
            if op == "type_and_enter" {
                parts.push(json!({"kind":"key","key":"enter"}));
            }
            return if parts.len() <= 8 {
                Ok(parts)
            } else {
                Err("invalid_text")
            };
        }
        "double_click" | "right_click"
            if n == 4 && q.get("x").is_some() && q.get("y").is_some() =>
        {
            let right = op == "right_click";
            q["op"] = json!("click");
            if right {
                q["button"] = json!("right")
            } else {
                q["count"] = json!(2)
            }
            pointer_event(q, width, height)?
        }
        _ => pointer_event(q, width, height)?,
    };
    Ok(vec![event])
}

struct Lease {
    controls: Value,
    windows_apps: bool,
    mac_apps: bool,
    focus_epoch: Option<u64>,
    focus_rect: Option<[usize; 4]>,
    blocked: Option<&'static str>,
    token: String,
    at: Instant,
    writable: bool,
    paste: bool,
    ime: bool,
    win_ime: bool,
}
struct Baseline {
    size: (usize, usize),
    rgb: Vec<u8>,
    seq: u64,
}
struct State {
    client: Agent,
    viewer: Option<super::lan::Viewer>,
    last_capture: Instant,
    write: bool,
    lease: Option<Lease>,
    view: Option<Lease>,
    baseline: Option<Baseline>,
    reconnected: bool,
    control_busy: bool,
    seat_requested: bool,
    retired: bool,
}

fn fail(reason: &str) -> Value {
    json!({"ok":false,"error":reason})
}

impl State {
    fn new(client: Agent, write: bool) -> Self {
        Self {
            client,
            viewer: None,
            last_capture: Instant::now(),
            write,
            lease: None,
            view: None,
            baseline: None,
            reconnected: false,
            control_busy: false,
            seat_requested: false,
            retired: false,
        }
    }
    fn stopped(&self) -> bool {
        self.viewer.is_none() && self.client.socket.is_none() && self.client.local.is_none()
    }
    fn disconnected(&mut self) {
        self.client = Agent::default();
        self.lease = None;
        self.baseline = None;
        self.view = None;
        self.control_busy = false;
        self.reconnected = true;
    }
    fn stop(&mut self) {
        self.viewer = None;
        self.disconnected();
    }
    fn heartbeat(&mut self) -> Result<(), &'static str> {
        if self.baseline.is_none() {
            return Ok(());
        }
        let f = self.capture(None, false)?;
        let d = &self.client.decoder;
        let b = self.baseline.as_ref().unwrap();
        if let Some(view) = self.view.as_mut()
            && matches!(view.blocked, None | Some("screen_changed"))
            && let Err(reason) = guide::check(view, &f, b, &d.rgb, None)
        {
            // A later focus or permission change must override a harmless redraw.
            view.blocked = Some(reason);
        }
        if self.lease.as_ref().is_some_and(|l| {
            l.at.elapsed() >= Duration::from_secs(15)
                || !f.control
                || l.paste && !f.paste_text
                || l.ime && !f.ime
                || l.win_ime && !f.win_ime
                || b.size != (d.width, d.height)
                || b.rgb != d.rgb
        }) {
            self.lease = None;
        }
        Ok(())
    }
    fn capture(&mut self, input: Option<Vec<Value>>, pixels: bool) -> Result<Frame, &'static str> {
        let controls = input
            .as_ref()
            .is_some_and(|events| events[0]["kind"] == "control");
        self.capture_with_controls(input, pixels, pixels || controls)
    }
    fn capture_with_controls(
        &mut self,
        input: Option<Vec<Value>>,
        pixels: bool,
        inspect: bool,
    ) -> Result<Frame, &'static str> {
        let seq = self.client.decoder.seq;
        let mut req = json!({"op":"live","base":(seq!=0).then_some(seq),"sound":"mute"});
        if seq == 0 && self.viewer.as_ref().is_some_and(|v| v.seats) {
            req["desktopSeat"] = json!(if !self.write || self.retired {
                "observe"
            } else if self.seat_requested {
                "resume"
            } else {
                "task"
            });
            self.seat_requested = true;
        }
        if inspect && self.write && self.viewer.as_ref().is_some_and(|v| v.guided) {
            req["guidedControls"] = json!(true);
        }
        if let Some(events) = input {
            req["input"] = json!(events)
        }
        let (raw, _) = self
            .client
            .exchange(req)
            .map_err(|e| super::lan::network_error(&e))?;
        let frame = self
            .client
            .decoder
            .decode_frame(&raw, pixels)
            .map_err(|e| {
                if e != "remote_error" {
                    return e;
                }
                let reply = serde_json::from_str::<Value>(&raw).unwrap_or_default();
                match reply["error"].as_str() {
                    Some("busy") => "busy",
                    Some("read_only") => "read_only",
                    Some("expired_frame") => "expired_frame",
                    Some("desktop_paused") => "desktop_paused",
                    _ => "remote_error",
                }
            })?;
        if !frame.desktop || self.client.decoder.preview {
            return Err("desktop_required");
        }
        self.control_busy = frame.control_busy;
        if self.seat_requested && self.write && frame.control_busy {
            self.retired = true;
        }
        self.last_capture = Instant::now();
        Ok(frame)
    }
    // Only an explicit observation may open a replacement stream.
    // Never replay a password, pre-action refresh, wait or input.
    fn read_observation(&mut self, image: bool) -> Result<(Instant, Frame), &'static str> {
        if let Some(viewer) = &self.viewer
            && self.client.socket.is_none()
        {
            self.client = viewer.open().map_err(|e| super::lan::network_error(&e))?;
        }
        let at = Instant::now();
        Ok((at, self.capture(None, image)?))
    }
    fn observe(&mut self, image: bool) -> Result<Value, &'static str> {
        let mut delays = RETRY_DELAYS.into_iter();
        let started = Instant::now();
        let mut first_view = image && self.baseline.is_none();
        let (at, f) = loop {
            match self.read_observation(image) {
                // The first AX query can initialize additional controls. Publish
                // only the second snapshot, before issuing any view or input.
                Ok((_, ref frame))
                    if first_view && frame.mac_app.is_some() && !frame.controls.is_null() =>
                {
                    first_view = false;
                }
                Err("connection_lost")
                    if self.viewer.is_some() && started.elapsed() < Duration::from_secs(12) =>
                {
                    self.disconnected();
                    let Some(delay) = delays.next() else {
                        return Err("connection_lost");
                    };
                    thread::sleep(Duration::from_millis(delay));
                }
                result => break result?,
            }
        };
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| "entropy_unavailable")?;
        let token = format!("{:032x}", u128::from_ne_bytes(nonce));
        let writable = self.write && f.control;
        let (paste, ime, win_ime) = (
            writable && f.paste_text,
            writable && f.ime,
            writable && f.ime && f.win_ime,
        );
        let mut result = json!({"ok":true,"scope":"desktop","width":f.width,"height":f.height,
            "seq":f.seq,"writable":writable,"frame":token,"paste_text":paste,"ime":ime,"win_ime":win_ime});
        if std::mem::take(&mut self.reconnected) {
            result["reconnected"] = json!(true);
        }
        let d = &self.client.decoder;
        self.baseline = Some(Baseline {
            size: (d.width, d.height),
            rgb: d.rgb.clone(),
            seq: f.seq,
        });
        let focus_epoch = f.focus_epoch;
        let focus_rect = f.focus_rect;
        result["keyboard_guard"] = json!(if focus_rect.is_some() {
            "focus_rect"
        } else {
            "full_screen"
        });
        let controls = if writable
            && f.focus_epoch.is_some()
            && f.controls.as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["actions"].as_array().is_some_and(|a| !a.is_empty()))
            }) {
            result["controls"] = f.controls.clone();
            result["control_coordinates"] = json!("window_relative");
            result["mode"] = json!("controls");
            f.controls.clone()
        } else {
            result["mode"] = json!("visual");
            Value::Null
        };
        let windows_apps = f.windows_app.is_some();
        let mac_apps = f.mac_app.is_some();
        if windows_apps || mac_apps {
            result["platform"] = json!(if mac_apps { "macos" } else { "windows" });
            result["foreground_app"] = json!(f.mac_app.as_ref().or(f.windows_app.as_ref()));
            result["apps"] = json!(if mac_apps { MAC_APPS } else { WINDOWS_APPS });
        }
        if image {
            let obs = Observation {
                image: f,
                frame: token.clone(),
                stats: Value::Null,
            };
            result["png_base64"] = json!(STANDARD.encode(obs.png().map_err(|_| "encode_failed")?));
        }
        self.lease = Some(Lease {
            controls,
            windows_apps,
            mac_apps,
            focus_rect,
            focus_epoch,
            blocked: None,
            token,
            at,
            writable,
            paste,
            ime,
            win_ime,
        });
        Ok(result)
    }
    fn wait(&mut self, q: &Value) -> Result<Value, &'static str> {
        let Some(b) = self.baseline.as_ref() else {
            return Ok(fail("observe_first"));
        };
        let (w, h) = b.size;
        let Some(region) = Region::parse(q.get("region"), w, h) else {
            return Ok(fail("invalid_region"));
        };
        let Some(ms @ 1..=5000) = q.get("timeout_ms").map_or(Some(2000), Value::as_u64) else {
            return Ok(fail("invalid_query"));
        };
        let Some(min) = q.get("min_pixels").map_or(Some(1), Value::as_u64) else {
            return Ok(fail("invalid_query"));
        };
        if !region.valid_minimum(min)
            || q.as_object()
                .unwrap()
                .keys()
                .any(|k| !matches!(k.as_str(), "op" | "region" | "min_pixels" | "timeout_ms"))
        {
            return Ok(fail("invalid_query"));
        }
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            let f = self.capture(None, false)?;
            let d = &self.client.decoder;
            if (d.width, d.height) != (w, h) {
                return Ok(fail("display_changed"));
            }
            let b = self.baseline.as_ref().unwrap();
            let (count, bounds) = region.changes(&b.rgb, &d.rgb, w);
            if Instant::now() >= end {
                break;
            }
            if count as u64 >= min {
                return Ok(
                    json!({"ok":true,"base":b.seq,"seq":f.seq,"changed_pixels":count,"changed_rect":bounds}),
                );
            }
            thread::sleep(
                Duration::from_millis(80).min(end.saturating_duration_since(Instant::now())),
            );
        }
        Ok(fail("wait_timeout"))
    }
    fn run(&mut self, q: Value) -> Result<Value, &'static str> {
        let lease = self.lease.take();
        if self.stopped() {
            return Ok(fail("stopped"));
        }
        match q["op"].as_str() {
            Some("observe" | "screenshot") => {
                let Some(image) = q
                    .get("image")
                    .map_or(Some(q["op"] == "screenshot"), Value::as_bool)
                else {
                    return Ok(fail("invalid_arguments"));
                };
                if q.as_object()
                    .unwrap()
                    .keys()
                    .any(|k| k != "op" && k != "image")
                {
                    return Ok(fail("invalid_arguments"));
                }
                return self.observe(image);
            }
            Some("wait_change") => return self.wait(&q),
            Some("release") if q == json!({"op":"release"}) => {
                self.baseline = None;
                if self.viewer.is_some() {
                    self.client = Agent::default();
                }
                return Ok(json!({"ok":true}));
            }
            Some("handoff") if q == json!({"op":"handoff"}) => {
                self.stop();
                return Ok(json!({"ok":true,"disconnected":true}));
            }
            _ => {}
        }
        if !self.write {
            return Ok(fail("read_only"));
        }
        let Some(l) =
            lease.filter(|l| q["frame"] == l.token && l.at.elapsed() < Duration::from_secs(15))
        else {
            return Ok(fail("expired_frame"));
        };
        if !l.writable {
            return Ok(fail("read_only"));
        }
        let d = &self.client.decoder;
        let special = matches!(
            q["op"].as_str(),
            Some("type_and_enter" | "open_app" | "focus_window" | "win_r")
        );
        if (special && !l.windows_apps && !l.mac_apps)
            || (q["op"] == "win_r" && !l.windows_apps)
            || (q["op"] == "hotkey" && q["key"] == "n" && !l.mac_apps)
            || (special
                && q["app"].as_str().is_some_and(|a| {
                    !(if l.mac_apps { MAC_APPS } else { WINDOWS_APPS }).contains(&a)
                }))
        {
            return Ok(fail("unsupported_input"));
        }
        if q["op"] == "type_and_enter" && l.focus_epoch.is_none() {
            return Ok(fail("focus_unavailable"));
        }
        let control = guide::control(&q);
        if control && !guide::allowed(&l, &q) {
            return Ok(fail("invalid_control"));
        }
        let keyboard = guide::keyboard(&q);
        let input = match events(q, d.width as u64, d.height as u64) {
            Ok(v) => v,
            Err(e) => return Ok(fail(e)),
        };
        let permitted = |paste: bool, ime: bool, win_ime: bool| match input[0]["kind"].as_str() {
            Some("pasteText") => paste,
            Some("physical" | "switchIme") => ime,
            Some("toggleIme") => ime && win_ime,
            _ => true,
        };
        if !permitted(l.paste, l.ime, l.win_ime) {
            return Ok(fail("unsupported_input"));
        }
        // Native grants last only three seconds. A new grant may be used
        // only if the original verified image and dimensions still match.
        if l.at.elapsed() >= Duration::from_millis(1500) {
            let old = (d.width, d.height, d.digest.clone());
            let fresh = self.capture_with_controls(None, false, control)?;
            if control && fresh.controls != l.controls {
                return Ok(fail("stale_controls"));
            }
            let d = &self.client.decoder;
            if !fresh.control || !permitted(fresh.paste_text, fresh.ime, fresh.win_ime) {
                return Ok(fail("read_only"));
            }
            if keyboard && (fresh.focus_epoch != l.focus_epoch || fresh.focus_rect != l.focus_rect)
            {
                return Ok(fail("focus_changed"));
            }
            if special
                && (fresh.windows_app.is_some() != l.windows_apps
                    || fresh.mac_app.is_some() != l.mac_apps
                    || fresh.focus_epoch != l.focus_epoch)
            {
                return Ok(fail("focus_changed"));
            }
            if old != (d.width, d.height, d.digest.clone()) {
                return Ok(fail("screen_changed"));
            }
        }
        match self.capture(Some(input), false) {
            Ok(f) if f.input_ok == Some(true) => {
                Ok(json!({"ok":true,"dispatched":true,"seq":f.seq}))
            }
            Ok(f)
                if (control || keyboard || special)
                    && f.input_ok == Some(false)
                    && f.app_error.is_some() =>
            {
                Ok(fail(f.app_error.as_deref().unwrap()))
            }
            Ok(_) | Err(_) => Err("outcome_unknown"),
        }
    }
    pub fn command(&mut self, q: Value) -> Value {
        let mut reply = self.dispatch(q).unwrap_or_else(|e| {
            if e == "connection_lost" && self.viewer.is_some() {
                self.disconnected();
                return json!({"ok":false,"error":e,"observe_again":true});
            }
            self.stop();
            if e == "outcome_unknown" {
                return json!({"ok":false,"error":e,"outcome_unknown":true,"next":"Do not replay. Reconnect and inspect the result first."});
            }
            fail(e)
        });
        if reply["writable"] == true {
            reply["control_status"] = json!("granted");
        } else if reply["writable"] == false || reply["error"] == "read_only" {
            let (status, hint) = if !self.write {
                (
                    "not_requested",
                    "Started without --write. If authorized, close this session first, then restart with --write.",
                )
            } else if self.retired {
                (
                    "handed_off",
                    "Another controller has priority. This stream stays read-only. Stop the task. Do not automatically reconnect or replay.",
                )
            } else if self.control_busy {
                (
                    "other_viewer",
                    "An earlier viewer holds control. Close only your own unused sessions or wait. Refresh in this session with look or desktop_look.",
                )
            } else {
                (
                    "not_granted",
                    "Started with --write. Host did not specify why control is unavailable. Check sharing permissions and earlier viewers, including your own old sessions. Refresh here with look or desktop_look.",
                )
            };
            reply["control_status"] = json!(status);
            reply["control_hint"] = json!(hint);
        }
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_event_shapes_and_utf8_boundaries() {
        let build = |mut q: Value| {
            q["frame"] = json!("token");
            events(q, 10, 10)
        };
        let value = "中".repeat(80);
        let parts = build(json!({"op":"type_text","text":value})).unwrap();
        assert_eq!(parts.len(), 8);
        assert_eq!(
            parts
                .iter()
                .map(|e| e["text"].as_str().unwrap())
                .collect::<String>(),
            value
        );
        for q in [
            json!({"op":"move","x":10,"y":0}),
            json!({"op":"drag","x":0,"y":0,"toX":-1,"toY":0}),
            json!({"op":"right_click","x":0,"y":0,"count":2}),
            json!({"op":"key","key":"enter","extra":true}),
            json!({"op":"hotkey","key":"unknown"}),
            json!({"op":"type_text","text":"a\nb"}),
            json!({"op":"type_text","text":"中".repeat(81)}),
            json!({"op":"physical","usage":224,"shift":true}),
            json!({"op":"scroll","x":0,"y":0,"dy":0}),
            json!({"op":"input","input":[]}),
        ] {
            assert!(build(q.clone()).is_err(), "{q}");
        }
        for (q, expected) in [
            (
                json!({"op":"double_click","x":2,"y":3}),
                json!({"kind":"click","button":"left","count":2,"x":2,"y":3}),
            ),
            (
                json!({"op":"hotkey","key":"a"}),
                json!({"kind":"shortcut","key":"a"}),
            ),
            (
                json!({"op":"key","key":"enter"}),
                json!({"kind":"key","key":"enter"}),
            ),
            (
                json!({"op":"physical","usage":4,"shift":true}),
                json!({"kind":"physical","usage":4,"shift":true}),
            ),
            (
                json!({"op":"paste_text","text":"abc"}),
                json!({"kind":"pasteText","text":"abc"}),
            ),
        ] {
            assert_eq!(build(q).unwrap(), vec![expected])
        }
    }

    fn fixture(write: bool, desktop: bool, change: bool) -> State {
        fixture_grants(write, desktop, change, false)
    }

    fn fixture_grants(write: bool, desktop: bool, change: bool, queued: bool) -> State {
        let mut seq = 0;
        let host = Agent::local(move |req| {
            if req.get("input").is_some() {
                assert_eq!(req["input"], json!([{"kind":"key","key":"enter"}]));
                return Err(io::Error::other("dropped after dispatch"));
            }
            seq += 1;
            let rgb = [if change && seq > 1 { 8 } else { 0 }; 3];
            let mut bytes = Vec::new();
            let mut enc = png::Encoder::new(&mut bytes, 1, 1);
            enc.set_color(png::ColorType::Rgb);
            enc.write_header().unwrap().write_image_data(&rgb).unwrap();
            Ok(
                json!({"ok":true,"desktop":desktop,"control":!queued || seq > 2,"controlBusy":queued && seq==2,
                "window":{"title":"test","xid":0,"rect":[0,0,1,1]},"controls":[],
                "video":{"seq":seq,"kind":"full","base":null,"size":[1,1],
                  "sha256":crate::frame_digest(&rgb),"blocks":[[0,0,STANDARD.encode(bytes)]]}}),
            )
        });
        State::new(host, write)
    }

    #[test]
    fn prefer_controls_and_never_replay_a_changed_or_missing_target() {
        for (changed, write) in [(false, true), (true, true), (false, false)] {
            let mut seq = 0;
            let mut sent = false;
            let host = Agent::local(move |q| {
                seq += 1;
                if q.get("input").is_some() {
                    assert!(write && !changed && !sent);
                    assert_eq!(
                        q["input"],
                        json!([{"kind":"control","action":"invoke","id":"c1"}])
                    );
                    sent = true;
                }
                let rgb = [0; 3];
                let mut bytes = Vec::new();
                let mut enc = png::Encoder::new(&mut bytes, 1, 1);
                enc.set_color(png::ColorType::Rgb);
                enc.write_header().unwrap().write_image_data(&rgb).unwrap();
                Ok(
                    json!({"ok":true,"control":true,"focusEpoch":7,"inputOk":sent,"desktop":true,
                  "window":{"title":"test","xid":0,"rect":[0,0,1,1]},
                  "controls":if sent {json!([])} else {json!([{"id":"c1","enabled":true,"actions":["invoke"],"name":if changed && seq>1 {"Cancel"}else{"Save"}}])},
                  "video":{"seq":seq,"kind":"full","base":null,"size":[1,1],"sha256":crate::frame_digest(&rgb),"blocks":[[0,0,STANDARD.encode(bytes)]]}}),
                )
            });
            let mut state = State::new(host, write);
            let shot = state.command(json!({"op":"look"}));
            let q = json!({"op":"act","view":shot["view"],"action":"invoke","id":"c1"});
            assert_eq!(shot["mode"], if write { "controls" } else { "visual" });
            let after = state.command(q.clone());
            if !write {
                assert!(shot.get("controls").is_none());
                assert_eq!(after["error"], "read_only");
            } else if changed {
                assert_eq!(after["error"], "stale_controls");
                assert_eq!(after["dispatched"], false);
            } else {
                assert_eq!(after["dispatched"], true);
                assert_eq!(after["mode"], "visual");
            }
            assert_ne!(state.command(q)["dispatched"], true);
        }
        assert_eq!(
            events(
                json!({"op":"set_text","frame":"f","id":"c3","value":"abc"}),
                10,
                10
            )
            .unwrap()[0]["value"],
            "abc"
        );
        assert!(
            events(
                json!({"op":"invoke","frame":"f","id":"c3","value":"extra"}),
                10,
                10
            )
            .is_err()
        );
    }

    #[test]
    fn app_actions_validate_shape_and_require_host_support() {
        for app in APPS {
            assert_eq!(
                events(json!({"op":"open_app","frame":"f","app":app}), 1, 1).unwrap()[0],
                json!({"kind":"openApp","app":app})
            );
            assert_eq!(
                events(json!({"op":"focus_window","frame":"f","app":app}), 1, 1).unwrap()[0]["kind"],
                "focusApp"
            );
        }
        for invalid in [
            json!({"op":"open_app","frame":"f","app":"powershell","args":"extra"}),
            json!({"op":"open_app","frame":"f","app":"invalid"}),
            json!({"op":"type_and_enter","frame":"f","text":"bad\n"}),
            json!({"op":"type_and_enter","frame":"f","text":"a".repeat(225)}),
        ] {
            assert!(events(invalid, 1, 1).is_err());
        }
        let text = events(
            json!({"op":"type_and_enter","frame":"f","text":"abc"}),
            1,
            1,
        )
        .unwrap();
        assert_eq!(
            json!(text),
            json!([{"kind":"text","text":"abc"},{"kind":"key","key":"enter"}])
        );
        let mut old = fixture(true, true, false);
        let shot = old.command(json!({"op":"look"}));
        let result = old.command(
            json!({"op":"act","view":shot["view"],"action":"open_app","app":"powershell"}),
        );
        assert_eq!(result["error"], "unsupported_input");
        assert_eq!(result["dispatched"], false);
    }

    #[test]
    fn guided_app_waits_without_replaying() {
        for (key, app, other, platform) in [
            ("windowsApp", "powershell", "notepad", "windows"),
            ("macApp", "textedit", "terminal", "macos"),
        ] {
            let mut seq = 0;
            let mut sent = false;
            let host = Agent::local(move |req| {
                if req.get("input").is_some() {
                    assert!(!sent);
                    assert_eq!(req["input"], json!([{"kind":"openApp","app":app}]));
                    sent = true;
                }
                seq += 1;
                let rgb = [0; 3];
                let mut bytes = Vec::new();
                let mut enc = png::Encoder::new(&mut bytes, 1, 1);
                enc.set_color(png::ColorType::Rgb);
                enc.write_header().unwrap().write_image_data(&rgb).unwrap();
                Ok(
                    json!({"ok":true,"desktop":true,"control":true,"inputOk":sent,
                (key):if sent && seq>=5 {app} else {"other"},
                "window":{"title":"test","xid":0,"rect":[0,0,1,1]},"controls":[],
                "video":{"seq":seq,"kind":"full","base":null,"size":[1,1],
                "sha256":crate::frame_digest(&rgb),"blocks":[[0,0,STANDARD.encode(bytes)]]}}),
                )
            });
            let mut state = State::new(host, true);
            let shot = state.command(json!({"op":"look"}));
            assert_eq!(shot["platform"], platform);
            assert!(shot["apps"].as_array().unwrap().contains(&json!(app)));
            assert!(
                !shot["apps"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(if platform == "macos" {
                        "powershell"
                    } else {
                        "textedit"
                    }))
            );
            let after = state
                .command(json!({"op":"act","view":shot["view"],"action":"open_app","app":app}));
            assert_eq!(after["window_matched"], true);
            assert_eq!(after["dispatched"], true);
            let wait = state.command(json!({"op":"wait_window","app":other,"timeout_ms":1}));
            assert_eq!(wait["window_matched"], false);
            assert!(wait["png_base64"].is_string());
        }
    }

    #[test]
    fn explain_control_and_refresh_without_new_login() {
        let mut client = fixture_grants(true, true, false, true);
        let unknown = client.command(json!({"op":"look"}));
        assert_eq!(unknown["control_status"], "not_granted");
        assert!(
            unknown["control_hint"]
                .as_str()
                .unwrap()
                .contains("--write")
        );
        let busy = client.command(json!({"op":"screenshot"}));
        assert_eq!(busy["control_status"], "other_viewer");
        let denied = client.command(json!({"op":"key","frame":busy["frame"],"key":"enter"}));
        assert_eq!(denied["control_status"], "other_viewer");
        let promoted = client.command(json!({"op":"look"}));
        assert_eq!(promoted["control_status"], "granted");
        assert_eq!(promoted["writable"], true);
        assert!(promoted.get("control_hint").is_none());
    }

    #[test]
    fn read_only_scope_and_optional_grants() {
        let mut a = fixture(true, false, false);
        assert_eq!(
            a.command(json!({"op":"screenshot"})),
            fail("desktop_required")
        );
        let mut a = fixture(false, true, false);
        let r = a.command(json!({"op":"observe"}));
        assert_eq!(r["writable"], false);
        assert_eq!(r["control_status"], "not_requested");
        let denied = a.command(json!({"op":"key","frame":r["frame"],"key":"enter"}));
        assert_eq!(denied["error"], "read_only");
        assert_eq!(denied["control_status"], "not_requested");
        let mut a = fixture(true, true, false);
        for mut q in [
            json!({"op":"paste_text","text":"sample"}),
            json!({"op":"switch_ime"}),
            json!({"op":"toggle_ime"}),
        ] {
            q["frame"] = a.command(json!({"op":"observe"}))["frame"].clone();
            assert_eq!(a.command(q), fail("unsupported_input"));
        }
        a.command(json!({"op":"release"}));
        assert_eq!(
            a.command(json!({"op":"wait_change"})),
            fail("observe_first")
        );
    }

    #[test]
    fn guided_changes_are_checked_against_target_and_focus() {
        let mut state = fixture(true, true, false);
        state.command(json!({"op":"look"}));
        let mut f = state.capture(None, false).unwrap();
        f.width = 640;
        f.height = 480;
        let mut view = state.view.take().unwrap();
        let b = Baseline {
            size: (640, 480),
            rgb: vec![0; 640 * 480 * 3],
            seq: 1,
        };
        let mut rgb = b.rgb.clone();
        let distant = json!({"x":120,"y":200});
        let nearby = json!({"x":480,"y":230});
        let drag = json!({"x":120,"y":200,"toX":630,"toY":300});
        let key = json!({"op":"key","key":"enter"});
        for y in 205..225 {
            rgb[(y * 640 + 480) * 3] = 255;
        }
        assert!(guide::check(&view, &f, &b, &rgb, None).is_ok());
        assert!(guide::check(&view, &f, &b, &rgb, Some(&distant)).is_ok());
        for q in [&nearby, &drag] {
            assert_eq!(
                guide::check(&view, &f, &b, &rgb, Some(q)),
                Err("target_changed")
            );
        }
        assert_eq!(
            guide::check(&view, &f, &b, &rgb, Some(&key)),
            Err("keyboard_context_changed")
        );
        view.focus_epoch = Some(42);
        f.focus_epoch = Some(42);
        assert!(guide::check(&view, &f, &b, &rgb, Some(&key)).is_ok());
        rgb[0] = 1;
        assert_eq!(
            guide::check(&view, &f, &b, &rgb, Some(&key)),
            Err("keyboard_context_changed")
        );
        view.focus_rect = Some([400, 180, 160, 100]);
        f.focus_rect = view.focus_rect;
        // A large animation outside the focused field and a blinking caret.
        rgb[..640 * 80 * 3].fill(127);
        for op in ["type_text", "type_and_enter", "key", "hotkey", "paste_text"] {
            assert!(guide::check(&view, &f, &b, &rgb, Some(&json!({"op":op}))).is_ok());
        }
        assert_eq!(
            guide::check(&view, &f, &b, &rgb, Some(&distant)),
            Err("screen_changed")
        );
        // Content changed in the field, or the target moved.
        rgb[(220 * 640 + 512) * 3] = 100;
        assert_eq!(
            guide::check(&view, &f, &b, &rgb, Some(&key)),
            Err("keyboard_context_changed")
        );
        f.focus_rect = Some([401, 180, 160, 100]);
        assert_eq!(
            guide::check(&view, &f, &b, &b.rgb, Some(&key)),
            Err("focus_changed")
        );
        f.focus_rect = view.focus_rect;
        f.focus_epoch = Some(43);
        assert_eq!(
            guide::check(&view, &f, &b, &b.rgb, None),
            Err("focus_changed")
        );
        f.focus_epoch = Some(42);
        rgb.fill(255);
        assert_eq!(
            guide::check(&view, &f, &b, &rgb, None),
            Err("screen_changed")
        );
        f.width = 320;
        assert_eq!(
            guide::check(&view, &f, &b, &rgb, None),
            Err("display_changed")
        );
    }

    #[test]
    fn guided_view_checks_before_dispatch_and_never_replays() {
        let act =
            |shot: &Value| json!({"op":"act","action":"key","key":"enter","view":shot["view"]});
        let mut read = fixture(false, true, false);
        let shot = read.command(json!({"op":"look"}));
        assert_eq!(read.command(act(&shot))["error"], "read_only");
        let mut changed = fixture(true, true, true);
        let first = changed.command(json!({"op":"look"}));
        let second = changed.command(act(&first));
        assert_eq!(second["error"], "screen_changed");
        assert_eq!(second["dispatched"], false);
        assert!(second["png_base64"].is_string());
        assert_eq!(changed.command(act(&first))["error"], "view_mismatch");
        let mut state = fixture(true, true, false);
        let shot = state.command(json!({"op":"look"}));
        state.view.as_mut().unwrap().at -= Duration::from_secs(90);
        state.heartbeat().unwrap();
        let sent = state.command(act(&shot));
        assert_eq!(sent["outcome_unknown"], true);
        assert_eq!(state.command(act(&shot)), fail("stopped"));
    }

    #[test]
    fn guided_view_rejects_permission_changes_and_nested_commands() {
        let mut state = fixture(true, true, false);
        let shot = state.command(json!({"op":"look"}));
        state.view.as_mut().unwrap().paste = true;
        let result =
            state.command(json!({"op":"act","view":shot["view"],"action":"key","key":"enter"}));
        assert_eq!(result["error"], "permissions_changed");
        let invalid = state.command(json!({"op":"act","view":result["view"],"action":"handoff"}));
        assert_eq!(invalid["error"], "invalid_action");
        assert!(!state.stopped());
        state.command(json!({"op":"release"}));
        assert!(state.view.is_none());
    }

    #[test]
    fn stale_changes_and_disconnect_never_replay() {
        for (seconds, changed, error) in [
            (16, false, "expired_frame"),
            (4, true, "screen_changed"),
            (4, false, "outcome_unknown"),
        ] {
            let mut a = fixture(true, true, changed);
            let r = a.command(json!({"op":"observe"}));
            a.lease.as_mut().unwrap().at -= Duration::from_secs(seconds);
            let q = json!({"op":"key","frame":r["frame"],"key":"enter"});
            let result = a.command(q.clone());
            assert_eq!(result["error"], error);
            assert_eq!(
                result["outcome_unknown"] == true,
                error == "outcome_unknown"
            );
            assert_eq!(
                a.command(q),
                fail(if error == "outcome_unknown" {
                    "stopped"
                } else {
                    "expired_frame"
                })
            );
        }
    }

    #[test]
    fn heartbeat_preserves_visible_baseline_and_never_refreshes_action() {
        let mut state = fixture(true, true, true);
        let shot = state.command(json!({"op":"observe"}));
        state.heartbeat().unwrap();
        assert_eq!(
            state.command(json!({"op":"key","frame":shot["frame"],"key":"enter"})),
            fail("expired_frame")
        );
        assert_eq!(
            state.command(json!({"op":"wait_change"}))["changed_pixels"],
            1
        );
        let mut stable = fixture(true, true, false);
        stable.command(json!({"op":"observe"}));
        let at = stable.lease.as_ref().unwrap().at;
        stable.heartbeat().unwrap();
        assert_eq!(stable.lease.as_ref().unwrap().at, at);
    }

    #[test]
    fn only_foreground_activity_renews_session() {
        let mut session = Desktop::spawn(
            fixture(false, true, false),
            Duration::from_millis(20),
            Duration::from_millis(500),
        )
        .unwrap();
        let mut seq = 0;
        for _ in 0..4 {
            let shot = session.command(json!({"op":"observe"}));
            let next = shot["seq"].as_u64().unwrap();
            if seq != 0 {
                assert!(next > seq + 1)
            }
            seq = next;
            thread::sleep(Duration::from_millis(190));
        }
        assert_eq!(session.command(json!({"op":"observe"}))["ok"], true);
        thread::sleep(Duration::from_millis(600));
        assert_eq!(
            session.command(json!({"op":"observe"})),
            fail("session_expired")
        );
        assert_eq!(session.command(json!({"op":"observe"})), fail("stopped"));
    }
}
