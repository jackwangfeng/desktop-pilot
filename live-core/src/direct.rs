//! Optional LAN viewer. Only the loopback/Unix endpoint can authorize actions.
//! An invitation is a bearer secret. Do not log or persist it.
use crate::display::{ModeRequest, display_modes};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const AUTH_TIME: Duration = Duration::from_secs(4);
const MAX_PENDING: usize = 12;
const MAX_VIEWERS: usize = 4;
const MAX_REQUEST: usize = 4096;
pub const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;
// One UTF-8 control byte may expand to six JSON bytes (\u0001).
const MAX_CLIP_REQUEST: usize = 6 * MAX_CLIPBOARD_BYTES + MAX_REQUEST;
const INPUT_LIFETIME: Duration = Duration::from_secs(3);
const MAX_REPLY: u64 = 40 * 1024 * 1024;
type Tls = StreamOwned<ServerConnection, TcpStream>;

// Shared-address ranges may also be ISP interfaces. Never list them by default.
// The host must explicitly name its own trusted overlay adapter.
pub(crate) fn shared_address(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [100, 64..=127, _, _])
}

pub fn addresses() -> Vec<String> {
    let overlay = std::env::var("PILOT_OVERLAY_IP")
        .ok()
        .and_then(|s| s.parse::<Ipv4Addr>().ok())
        .filter(|ip| shared_address(*ip));
    let mut ips: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|iface| match iface.ip() {
            IpAddr::V4(ip) if ip.is_private() || Some(ip) == overlay => Some(ip.to_string()),
            _ => None,
        })
        .collect();
    ips.sort_by_key(|ip| (ip.parse::<Ipv4Addr>().is_ok_and(shared_address), ip.clone()));
    ips.dedup();
    ips
}

/// A trusted local transport supplied by the Windows service. The second
/// handle interrupts pending reads when the viewer or service disconnects.
pub type DesktopConnector =
    Arc<dyn Fn() -> io::Result<(Box<dyn Channel>, Box<dyn Channel>)> + Send + Sync>;

/// Only these coarse reasons may leave an authenticated host. Never forward
/// raw OS errors, process details, desktop names or arbitrary local text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopPause {
    Unavailable,
    Access,
    Display,
    Capture,
    Worker,
}

impl DesktopPause {
    fn code(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::Access => "access",
            Self::Display => "display",
            Self::Capture => "capture",
            Self::Worker => "worker",
        }
    }
}

enum Source {
    Resident(DesktopConnector),
    Tcp(SocketAddrV4, String),
    #[cfg(unix)]
    Unix(String),
}

pub trait Channel: Read + Write + Send {
    fn stop(&self);
}
impl Channel for TcpStream {
    fn stop(&self) {
        let _ = self.shutdown(Shutdown::Both);
    }
}
#[cfg(unix)]
impl Channel for UnixStream {
    fn stop(&self) {
        let _ = self.shutdown(Shutdown::Both);
    }
}

impl Source {
    fn parse(endpoint: &str) -> Result<Self, &'static str> {
        #[cfg(unix)]
        if endpoint.starts_with('/') && !endpoint.contains('\0') {
            return Ok(Self::Unix(endpoint.to_owned()));
        }
        let (addr, key) = endpoint
            .strip_prefix("pilot://")
            .and_then(|v| v.split_once('#'))
            .ok_or("invalid_endpoint")?;
        let addr = addr
            .parse::<SocketAddrV4>()
            .map_err(|_| "invalid_endpoint")?;
        if *addr.ip() != Ipv4Addr::LOCALHOST
            || addr.port() == 0
            || key.len() != 64
            || !key.bytes().all(|x| x.is_ascii_hexdigit())
        {
            return Err("invalid_endpoint");
        }
        Ok(Self::Tcp(addr, key.to_owned()))
    }

    fn connect(&self, peer: &Peer) -> io::Result<BufReader<Box<dyn Channel>>> {
        let timeout = Some(Duration::from_secs(6));
        let (socket, interrupt): (Box<dyn Channel>, Box<dyn Channel>) = match self {
            Self::Resident(connect) => connect()?,
            Self::Tcp(addr, _) => {
                let s = TcpStream::connect_timeout(&(*addr).into(), Duration::from_secs(2))?;
                s.set_nodelay(true)?;
                s.set_read_timeout(timeout)?;
                s.set_write_timeout(timeout)?;
                (Box::new(s.try_clone()?), Box::new(s))
            }
            #[cfg(unix)]
            Self::Unix(path) => {
                let s = UnixStream::connect(path)?;
                s.set_read_timeout(timeout)?;
                s.set_write_timeout(timeout)?;
                (Box::new(s.try_clone()?), Box::new(s))
            }
        };
        *peer.upstream.lock().unwrap() = Some(interrupt);
        Ok(BufReader::new(socket))
    }

    fn request(&self, base: Option<u64>) -> Value {
        let mut request = json!({"op":"live","base":base});
        match self {
            Self::Resident(_) => request["token"] = json!("local-pipe"),
            Self::Tcp(_, key) => request["token"] = json!(key),
            #[cfg(unix)]
            Self::Unix(_) => {}
        }
        request
    }
}

// Keep only public video fields and the shape of the viewer metadata.
// Never forward local action tokens, IDs, D-Bus paths, labels or desktop coordinates.
fn cursor_valid(value: &Value) -> bool {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let Some(fields) = value.as_array() else {
        return false;
    };
    if fields.is_empty() {
        return true;
    }
    let [w, h, x, y, pixels] = fields.as_slice() else {
        return false;
    };
    let (Some(w), Some(h), Some(x), Some(y), Some(data)) = (
        w.as_u64(),
        h.as_u64(),
        x.as_u64(),
        y.as_u64(),
        pixels.as_str(),
    ) else {
        return false;
    };
    (1..=96).contains(&w)
        && (1..=96).contains(&h)
        && x < w
        && y < h
        && data.len() <= 49152
        && STANDARD
            .decode(data)
            .is_ok_and(|p| p.len() == (w * h * 4) as usize)
}

pub(crate) fn sanitize(reply: &Value) -> io::Result<Value> {
    let video = &reply["video"];
    if reply["ok"] != true
        || !matches!(
            video["kind"].as_str(),
            Some("same" | "patch" | "full" | "mjpeg" | "h264")
        )
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut msg = json!({"ok":true,"video":{}});
    for key in ["seq", "base", "size", "kind", "blocks", "sha256"] {
        msg["video"][key] = video[key].clone();
    }
    if let Some(hash) = video.get("blake3") {
        msg["video"]["blake3"] = hash.clone();
        for field in ["anchor", "restore", "repair", "hold"] {
            if let Some(value) = video.get(field) {
                msg["video"][field] = value.clone();
            }
        }
        if let Some(rect) = video.get("copyRect") {
            msg["video"]["copyRect"] = rect.clone();
        }
    }
    if let Some(controls) = reply["controls"].as_array() {
        if controls.len() > 512 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        msg["controls"] = Value::Array(vec![Value::Null; controls.len()]);
        msg["window"] =
            json!({"title":"DesktopPilot","xid":0,"rect":[0,0,video["size"][0],video["size"][1]]});
    }
    if reply["desktop"] == true {
        msg["desktop"] = Value::Bool(true);
        if let Some(info) = display_modes(&reply["displayModes"]) {
            msg["displayModes"] = info;
        }
    }
    if reply["control"] == true && reply["preview"] != true {
        msg["control"] = Value::Bool(true);
        if msg["desktop"] == true
            && let Some(epoch) = reply["focusEpoch"].as_u64()
        {
            msg["focusEpoch"] = json!(epoch);
            for key in ["focusRect", "browserRect"] {
                if key == "browserRect"
                    && reply["windowsApp"] != "browser"
                    && !(reply["windowsApp"].is_null()
                        && matches!(reply["macApp"].as_str(), Some("safari" | "browser")))
                {
                    continue;
                }
                if let Ok([x, y, w, h]) = serde_json::from_value::<[u32; 4]>(reply[key].clone())
                    && w > 0
                    && h > 0
                    && u64::from(x) + u64::from(w) <= video["size"][0].as_u64().unwrap_or(0)
                    && u64::from(y) + u64::from(h) <= video["size"][1].as_u64().unwrap_or(0)
                {
                    msg[key] = json!([x, y, w, h]);
                    if key == "browserRect"
                        && reply["windowsApp"] == "browser"
                        && reply["browserFill"] == true
                    {
                        msg["browserFill"] = json!(true);
                    }
                }
            }
        }
        let platform = match (reply["windowsApp"].as_str(), reply["macApp"].as_str()) {
            (Some("notepad" | "powershell" | "explorer" | "browser" | "other"), None) => {
                Some("windowsApp")
            }
            (
                None,
                Some(
                    "terminal" | "textedit" | "finder" | "safari" | "browser" | "calculator"
                    | "other",
                ),
            ) => Some("macApp"),
            _ => None,
        };
        if msg["desktop"] == true
            && let Some(key) = platform
        {
            msg[key] = reply[key].clone();
            if reply["inputOk"] == false
                && matches!(
                    reply["appError"].as_str(),
                    Some(
                        "field_not_found"
                            | "field_not_editable"
                            | "field_not_empty"
                            | "launch_failed"
                            | "window_not_found"
                            | "ambiguous_window"
                            | "focus_denied"
                            | "focus_changed"
                            | "stale_image"
                            | "stale_controls"
                            | "unstable_window"
                            | "unsupported_input"
                    )
                )
            {
                msg["appError"] = reply["appError"].clone();
            }
        }
        if msg["desktop"] == true && cursor_valid(&reply["cursor"]) {
            msg["cursor"] = reply["cursor"].clone();
        }
        if msg["desktop"] == true && reply["pasteText"] == true {
            msg["pasteText"] = Value::Bool(true);
        }
        if msg["desktop"] == true && reply["ime"] == true {
            msg["ime"] = Value::Bool(true);
            if reply["winIme"] == true {
                msg["winIme"] = Value::Bool(true);
            }
        }
        if msg["desktop"] == true && reply["instant"] == true {
            msg["instant"] = Value::Bool(true);
        }
    }
    if let Some(ok) = reply["inputOk"].as_bool() {
        msg["inputOk"] = Value::Bool(ok);
    }
    Ok(msg)
}

// This capability belongs to the viewer connection that received this exact
// image. Every subsequent response replaces it, including a revoked grant.
#[derive(Clone)]
struct Grant {
    guided: Option<ai::Lease>,
    browser_fill: Option<[u64; 4]>,
    windows_apps: bool,
    mac_apps: bool,
    modes: Option<Value>,
    clipboard: bool,
    copy_out: bool,
    desktop: bool,
    instant: bool,
    paste_text: bool,
    ime: bool,
    win_ime: bool,
    seq: u64,
    size: [u64; 2],
    at: Instant,
}

impl Grant {
    fn advertised(msg: &Value) -> Option<Self> {
        if msg["control"] != true {
            return None;
        }
        let video = &msg["video"];
        let seq = video["seq"].as_u64().filter(|&s| s > 0)?;
        let [w, h] = video["size"].as_array()?.as_slice() else {
            return None;
        };
        let size = [
            w.as_u64().filter(|x| (1..=3840).contains(x))?,
            h.as_u64().filter(|x| (1..=2160).contains(x))?,
        ];
        Some(Self {
            guided: None,
            mac_apps: msg["desktop"] == true && msg["macApp"].is_string(),
            browser_fill: if msg["desktop"] == true
                && msg["windowsApp"] == "browser"
                && msg["browserFill"] == true
            {
                serde_json::from_value(msg["browserRect"].clone()).ok()
            } else {
                None
            },
            windows_apps: msg["desktop"] == true && msg["windowsApp"].is_string(),
            modes: msg.get("displayModes").and_then(display_modes),
            copy_out: msg["desktop"] == true && msg["copyOut"] == true,
            clipboard: msg["desktop"] == true && msg["clipboard"] == true,
            desktop: msg["desktop"] == true,
            paste_text: msg["pasteText"] == true,
            ime: msg["ime"] == true,
            win_ime: msg["winIme"] == true,
            instant: msg["instant"] == true,
            seq,
            size,
            at: Instant::now(),
        })
    }

    fn accepts(&self, event: &Value) -> bool {
        let Some(map) = event.as_object() else {
            return false;
        };
        let inside = |x: &str, y: &str| {
            event[x].as_u64().is_some_and(|x| x < self.size[0])
                && event[y].as_u64().is_some_and(|y| y < self.size[1])
        };
        match event["kind"].as_str() {
            Some("openApp" | "focusApp") => {
                map.len() == 2
                    && match event["app"].as_str() {
                        Some("terminal" | "textedit" | "finder" | "safari" | "calculator") => {
                            self.mac_apps
                        }
                        Some("browser") => self.windows_apps && event["kind"] == "focusApp",
                        Some("powershell" | "notepad" | "explorer") => self.windows_apps,
                        _ => false,
                    }
            }
            Some("fillField") => {
                map.len() == 4
                    && inside("x", "y")
                    && self.browser_fill.is_some_and(|[l, t, w, h]| {
                        let x = event["x"].as_u64().unwrap();
                        let y = event["y"].as_u64().unwrap();
                        x >= l && x - l < w && y >= t && y - t < h
                    })
                    && event["value"].as_str().is_some_and(|s| {
                        !s.trim().is_empty()
                            && s.chars().count() <= 256
                            && !s.chars().any(char::is_control)
                    })
            }
            Some("runDialog") => self.windows_apps && map.len() == 1,
            Some("resolution") if self.desktop => {
                let Some(info) = &self.modes else {
                    return false;
                };
                match ModeRequest::parse(event) {
                    Some(ModeRequest::Restore) => true,
                    Some(ModeRequest::Set(w, h)) => info["modes"]
                        .as_array()
                        .is_some_and(|modes| modes.iter().any(|m| m[0] == w && m[1] == h)),
                    None => false,
                }
            }
            Some("clipRead") => self.clipboard && map.len() == 1,
            Some("clipWrite") => {
                self.clipboard
                    && map.len() == 2
                    && event["text"].as_str().is_some_and(clipboard::safe)
            }
            Some("pasteText") => {
                self.desktop
                    && self.paste_text
                    && map.len() == 2
                    && event["text"].as_str().is_some_and(clipboard::safe)
            }
            Some("toggleIme") => self.desktop && self.ime && self.win_ime && map.len() == 1,
            Some("switchIme") => self.desktop && self.ime && map.len() == 1,
            Some("physical") => {
                self.desktop
                    && self.ime
                    && map.len() == 3
                    && event["shift"].is_boolean()
                    && matches!(
                        event["usage"].as_u64(),
                        Some(4..=49 | 51..=56 | 75 | 78 | 84..=99)
                    )
            }
            Some("second" | "down" | "dragMove" | "up") => {
                self.desktop && self.instant && map.len() == 3 && inside("x", "y")
            }
            Some("move") => self.desktop && map.len() == 3 && inside("x", "y"),
            Some("drag") => {
                self.desktop && map.len() == 5 && inside("x", "y") && inside("toX", "toY")
            }
            Some("shortcut") if self.mac_apps && event["key"] == "n" => map.len() == 2,
            Some("shortcut") => {
                self.desktop
                    && map.len() == 2
                    && matches!(
                        event["key"].as_str(),
                        Some(
                            "tab"
                                | "a"
                                | "c"
                                | "v"
                                | "x"
                                | "z"
                                | "s"
                                | "f"
                                | "w"
                                | "t"
                                | "l"
                                | "space"
                        )
                    )
            }
            Some("click") => {
                map.len() == 5
                    && inside("x", "y")
                    && matches!(event["count"].as_u64(), Some(1 | 2))
                    && matches!(event["button"].as_str(), Some("left" | "right"))
            }
            Some("scroll") => {
                map.len() == 4
                    && inside("x", "y")
                    && matches!(event["dy"].as_i64(), Some(-600..=-1 | 1..=600))
            }
            Some("key") => {
                map.len() == 2
                    && matches!(
                        event["key"].as_str(),
                        Some(
                            "enter"
                                | "backspace"
                                | "delete"
                                | "tab"
                                | "left"
                                | "right"
                                | "up"
                                | "down"
                                | "escape"
                        )
                    )
            }
            Some("text") => {
                map.len() == 2
                    && event["text"].as_str().is_some_and(|s| {
                        !s.is_empty()
                            && s.len() <= 32
                            && !s.chars().any(|c| {
                                c.is_control()
                                    || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                            })
                    })
            }
            _ => false,
        }
    }
}

struct Peer {
    remote: TcpStream,
    upstream: Mutex<Option<Box<dyn Channel>>>,
    since: Instant,
    authenticated: AtomicBool,
    // Only authenticated native screen readers can wait across a pause.
    live: AtomicBool,
    interrupted: AtomicBool,
}
impl Peer {
    fn stop(&self) {
        let _ = self.remote.shutdown(Shutdown::Both);
        if let Some(source) = self.upstream.lock().unwrap().as_ref() {
            source.stop();
        }
    }
}

mod input;
pub use input::DesktopInput;
mod access;
mod ai;
mod clipboard;
mod identity;
pub(crate) mod settings;
pub use clipboard::{Clipboard, CopySource};
mod audio;
pub use audio::AudioSink;

// A configured desktop has independent capture streams. Only one stream may
// advertise input/clipboard grants. AI and legacy single-stream sources retain
// their exclusive permit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seat {
    Native,
    Observe,
    Task,
    Resume,
    Retired,
}

#[derive(Default)]
struct Viewers(Vec<(Weak<Peer>, Seat)>);
impl Viewers {
    fn prune(&mut self) {
        self.0.retain(|(p, _)| p.strong_count() != 0);
    }
    fn admit(&mut self, peer: &Arc<Peer>, mut seat: Seat) -> bool {
        self.prune();
        if self.0.len() >= MAX_VIEWERS {
            return false;
        }
        // A new task may replace an AI writer, never a native viewer.
        // Retired streams remain observers even when the new task exits.
        if matches!(seat, Seat::Native | Seat::Task) {
            for (_, old) in &mut self.0 {
                if *old == Seat::Task {
                    *old = Seat::Retired;
                }
            }
        }
        if matches!(seat, Seat::Task | Seat::Resume) {
            seat = if self
                .0
                .iter()
                .any(|(_, s)| matches!(s, Seat::Native | Seat::Task))
            {
                Seat::Retired
            } else {
                Seat::Task
            };
        }
        self.0.push((Arc::downgrade(peer), seat));
        true
    }
    fn controls(&mut self, peer: &Arc<Peer>) -> bool {
        self.prune();
        self.0
            .iter()
            .find(|(_, s)| matches!(s, Seat::Native | Seat::Task))
            .is_some_and(|(p, _)| std::ptr::eq(p.as_ptr(), Arc::as_ptr(peer)))
    }
}

struct Hub {
    lane: Mutex<input::Lane>,
    group: Option<u64>,
    viewers: Mutex<Viewers>,
    transfer: Mutex<()>,
    access: Mutex<access::Access>,
    token: String,
    ai: Option<ai::Invitation>,
    clipboard: std::sync::OnceLock<Arc<dyn Clipboard>>,
    copies: std::sync::OnceLock<Arc<dyn CopySource>>,
    // Odd generations allow forwarding. Every transition invalidates the
    // baseline, including disable + enable between two frames.
    copy_epoch: std::sync::atomic::AtomicU64,
    audio: AudioSink,
    source: Source,
    secret: [u8; 32],
    config: Arc<ServerConfig>,
    viewer: Mutex<()>,
    peers: Mutex<Vec<Weak<Peer>>>,
    desktop_paused: AtomicBool,
    pause_reason: Mutex<DesktopPause>,
    stopped: AtomicBool,
}

fn line(reader: &mut impl BufRead, max: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(max + 1).read_until(b'\n', &mut bytes)?;
    if bytes.last() != Some(&b'\n') || bytes.len() as u64 > max {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Preview {
    Normal,
    Compact,
    Avc,
}

type Authorized = (
    Option<u64>,
    Option<Value>,
    audio::Mode,
    bool,
    Option<u64>,
    bool,
    Preview,
    Option<usize>,
    Seat,
);
fn authorize(
    bytes: &[u8],
    secret: &[u8; 32],
    grant: Option<&Grant>,
) -> Result<Authorized, &'static str> {
    let size = bytes.strip_suffix(b"\n").unwrap_or(bytes).len();
    if size > MAX_CLIP_REQUEST || (size > MAX_REQUEST && grant.is_none()) {
        return Err("bad_request");
    }
    let req: Value = serde_json::from_slice(bytes).map_err(|_| "bad_request")?;
    let token = req["token"].as_str().ok_or("unauthorized")?;
    if token.len() != 64 || Sha256::digest(token.as_bytes())[..] != secret[..] {
        return Err("unauthorized");
    }
    let sound = match req.get("sound") {
        None => audio::Mode::Pcm,
        Some(v) if v == "mute" => audio::Mode::Muted,
        Some(v) if v == "delta" => audio::Mode::Delta,
        _ => return Err("bad_request"),
    };
    let quality = match req.get("quality") {
        None => None,
        Some(q) if matches!(q.as_u64(), Some(720 | 1080 | 1440 | 2160)) => q.as_u64(),
        _ => return Err("bad_request"),
    };
    let follow = req.get("follow");
    let input = req.get("input");
    if size > MAX_REQUEST
        && !matches!(input.and_then(Value::as_array).map(Vec::as_slice),
            Some([event]) if matches!(event["kind"].as_str(), Some("clipWrite" | "pasteText")))
    {
        return Err("bad_request");
    }
    let preview = match req.get("preview") {
        None => Preview::Normal,
        Some(v) if v == "compact" => Preview::Compact,
        Some(v) if v == "avc" => Preview::Avc,
        _ => return Err("bad_request"),
    };
    let burst = req["op"] == "burst";
    let guided = req["guidedControls"] == true;
    let offset = match req.get("controlStart") {
        None => 0,
        Some(n) if guided && !burst && input.is_none() && req["base"].is_u64() => {
            n.as_u64()
                .filter(|v| (1..16384).contains(v))
                .ok_or("bad_request")? as usize
        }
        _ => return Err("bad_request"),
    };
    let seat = match req.get("desktopSeat") {
        None => Seat::Native,
        Some(v) if req["base"].is_null() && input.is_none() && !burst => match v.as_str() {
            Some("observe") => Seat::Observe,
            Some("task") => Seat::Task,
            Some("resume") => Seat::Resume,
            _ => return Err("bad_request"),
        },
        _ => return Err("bad_request"),
    };
    let mut mapped = None;
    if (req["op"] != "live" && !burst)
        || ((burst || preview != Preview::Normal) && (input.is_some() || !req["base"].is_u64()))
        || req.as_object().is_none_or(|map| {
            map.len()
                != 3 + usize::from(follow.is_some())
                    + usize::from(quality.is_some())
                    + usize::from(input.is_some())
                    + usize::from(req.get("sound").is_some())
                    + usize::from(guided)
                    + usize::from(offset != 0)
                    + usize::from(seat != Seat::Native)
                    + usize::from(preview != Preview::Normal)
        })
    {
        return Err("bad_request");
    }
    let base = match req.get("base") {
        Some(Value::Null) => None,
        Some(base) => Some(base.as_u64().ok_or("bad_request")?),
        None => return Err("bad_request"),
    };
    if let Some(events) = input {
        let permit = grant.ok_or("read_only")?;
        if base != Some(permit.seq) || permit.at.elapsed() >= INPUT_LIFETIME {
            return Err("expired_frame");
        }
        let events = events.as_array().ok_or("invalid_input")?;
        if let [e] = events.as_slice()
            && e["kind"] == "control"
            && guided
        {
            let lease = permit.guided.as_ref().ok_or("invalid_input")?;
            mapped = Some(json!([lease.desktop_event(e)?]));
        } else if !(1..=8).contains(&events.len())
            || (events.len() != 1
                && events.iter().any(|e| {
                    clipboard::is_clip(e)
                        || matches!(
                            e["kind"].as_str(),
                            Some("fillField" | "resolution" | "openApp" | "focusApp" | "runDialog")
                        )
                }))
            || !events.iter().all(|e| permit.accepts(e))
        {
            return Err("invalid_input");
        }
    }
    let follow = match follow {
        None => false,
        Some(Value::Bool(true)) if grant.is_some_and(|g| g.copy_out && Some(g.seq) == base) => true,
        _ => return Err("read_only"),
    };
    Ok((
        base,
        mapped.or_else(|| input.cloned()),
        sound,
        follow,
        quality,
        burst,
        preview,
        guided.then_some(offset),
        seat,
    ))
}

mod web;
use web::Transport;
impl Hub {
    fn serve(&self, socket: TcpStream, peer: Arc<Peer>, lan: bool) -> io::Result<()> {
        socket.set_nonblocking(false)?;
        socket.set_nodelay(true)?;
        socket.set_read_timeout(Some(AUTH_TIME))?;
        socket.set_write_timeout(Some(Duration::from_secs(6)))?;
        let session = ServerConnection::new(self.config.clone()).map_err(io::Error::other)?;
        let stream = BufReader::new(StreamOwned::new(session, socket));
        if let Some(invitation) = &self.ai {
            return invitation.serve(self, stream, peer);
        }
        let Some(mut reader) = Transport::open(stream)? else {
            return Ok(());
        };
        if self.group.is_some() && reader.tls().conn.alpn_protocol() == Some(b"pilot-aip1") {
            return ai::password_session(self, reader, peer);
        }
        let mut source = None;
        let mut _permit = None;
        let mut admitted = false;
        let mut agent_stream = false;
        let mut suspend: Option<DesktopPause> = None;
        let mut need_full = false;
        let mut audio = None;
        let mut grant = None;
        let mut copies = clipboard::Watch::default();
        let mut copy_epoch = 0;
        let protocol = reader.tls().conn.alpn_protocol();
        let h264 = cfg!(target_os = "macos") && protocol == Some(b"pilot-avc1");
        let avc2 = cfg!(target_os = "macos") && protocol == Some(b"pilot-avc2");
        let hd8 = avc2 || protocol == Some(b"pilot-hd8");
        let hd7 = hd8 || protocol == Some(b"pilot-hd7");
        let hd6 = hd7 || protocol == Some(b"pilot-hd6");
        let hd5 = hd6 || h264 || protocol == Some(b"pilot-hd5");
        let hd4 = hd5 || protocol == Some(b"pilot-hd4");
        let hd3 = hd4 || protocol == Some(b"pilot-hd3");
        let hd2 = hd3 || protocol == Some(b"pilot-hd2");
        let native_hd = hd2 || protocol == Some(b"pilot-hd1");
        let native_lan =
            lan && self.group.is_some() && matches!(reader, Transport::Native(_)) && native_hd;
        let mut owner = input::Owner::new(&self.lane);
        let mut quality_base = None;
        let mut last_desktop = None;
        // One authenticated request buys at most one additional observation.
        // A continuation has no input and never reuses a clipboard action.
        let mut continuation: Option<Authorized> = None;
        loop {
            if let Some(reason) = suspend.take() {
                // Discard every capability from the previous desktop, including
                // the second half of a burst. Only the TLS connection survives.
                if !peer.live.load(Ordering::Acquire) {
                    return reader.reject("desktop_paused");
                }
                owner = input::Owner::new(&self.lane);
                source = None;
                peer.upstream.lock().unwrap().take();
                audio = None;
                grant = None;
                copies = clipboard::Watch::default();
                quality_base = None;
                last_desktop = None;
                continuation = None;
                need_full = true;
                reader.send(&json!({"ok":false,"error":"desktop_paused","resume":true,"reason":reason.code()}))?;
            }
            let pushed = continuation.is_some();
            let (base, input, sound, follow, quality, burst, preview, guided, seat) = if let Some(
                next,
            ) =
                continuation.take()
            {
                next
            } else {
                let request = if grant
                    .as_ref()
                    .is_some_and(|g: &Grant| g.clipboard || g.paste_text)
                {
                    reader.read_clipboard()?
                } else {
                    reader.read()?
                };
                if !admitted
                    && matches!(reader, Transport::Native(_))
                    && native_hd
                    && let Ok(req) = serde_json::from_slice::<Value>(&request)
                    && matches!(req["op"].as_str(), Some("login" | "input"))
                {
                    if req["op"] == "input" {
                        if !native_lan {
                            return reader.reject("read_only");
                        }
                        return self.serve_input(reader, &peer, req);
                    }
                    let authorized = self.access.lock().unwrap().check(&req);
                    if let Err(reason) = authorized {
                        return reader.reject(reason);
                    }
                    if self.stopped.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    reader.send(
                        &json!({"ok":true,"token": self.token,"guidedControls":native_lan && !hd2,"desktopSeat":native_lan && !hd2}),
                    )?;
                    if let Transport::Native(mut r) = reader {
                        r.get_mut().conn.send_close_notify();
                        r.get_mut().flush()?;
                    }
                    return Ok(());
                }
                match authorize(&request, &self.secret, grant.as_ref()) {
                    Ok(base) => base,
                    Err(error) => return reader.reject(error),
                }
            };
            if preview != Preview::Normal
                && !(hd8 && native_lan && base == last_desktop && (preview != Preview::Avc || avc2))
            {
                return reader.reject("bad_request");
            }
            if burst && !(native_lan && hd7 && base == last_desktop && base.is_some()) {
                return reader.reject("bad_request");
            }
            if self.stopped.load(Ordering::Acquire) {
                return Ok(());
            }
            if need_full && base.is_some() {
                return reader.reject("expired_frame");
            }
            if quality.is_some() && (quality_base.is_none() || quality_base != base) {
                return reader.reject("bad_request");
            }
            if seat != Seat::Native && (admitted || !native_lan || hd2) {
                return reader.reject("bad_request");
            }
            if !admitted {
                if self.group.is_none() {
                    let Ok(guard) = self.viewer.try_lock() else {
                        return reader.reject("busy");
                    };
                    _permit = Some(guard);
                }
                let _transfer = self.transfer.lock().unwrap();
                agent_stream = seat != Seat::Native;
                if !self.viewers.lock().unwrap().admit(&peer, seat) {
                    return reader.reject("busy");
                }
                admitted = true;
                peer.live.store(
                    native_hd && matches!(reader, Transport::Native(_)),
                    Ordering::Release,
                );
                peer.authenticated.store(true, Ordering::Release);
                reader
                    .tls()
                    .sock
                    .set_read_timeout(Some(Duration::from_secs(if self.group.is_some() {
                        15
                    } else {
                        120
                    })))?;
            }
            if peer.interrupted.swap(false, Ordering::AcqRel)
                || self.desktop_paused.load(Ordering::Acquire)
            {
                suspend = Some(*self.pause_reason.lock().unwrap());
                continue;
            }
            if source.is_none() {
                source = match self.source.connect(&peer) {
                    Err(_) if matches!(self.source, Source::Resident(_)) => {
                        suspend = Some(DesktopPause::Worker);
                        continue;
                    }
                    Ok(s) => Some(s),
                    Err(_) if self.desktop_paused.load(Ordering::Acquire) => {
                        suspend = Some(*self.pause_reason.lock().unwrap());
                        continue;
                    }
                    Err(_) => return reader.reject("unavailable"),
                };
                audio = Some(self.audio.subscribe());
            }
            if self.stopped.load(Ordering::Acquire) {
                return Ok(());
            }
            // Serialize handoff with actual input, including clipboard writes.
            // Never hold the transfer gate while waiting for a viewer request.
            let transfer = (agent_stream && (input.is_some() || follow))
                .then(|| self.transfer.lock().unwrap());
            if transfer.is_some() && !self.viewers.lock().unwrap().controls(&peer) {
                return reader.reject("read_only");
            }
            let clip = input
                .as_ref()
                .and_then(|events| events.get(0))
                .filter(|e| clipboard::is_clip(e));
            let src = source.as_mut().ok_or(io::ErrorKind::NotConnected)?;
            let inspect = guided.is_some()
                && native_lan
                && !hd2
                && self.viewers.lock().unwrap().controls(&peer);
            if input.as_ref().is_some_and(|e| e[0]["kind"] == "control") && !inspect {
                return reader.reject("read_only");
            }
            let mut tree = None;
            let mut generation = None;
            let mut paused = None;
            let reply = (|| -> io::Result<Value> {
                let mut req = self.source.request(base);
                if inspect {
                    req["guidedControls"] = json!(true);
                    if let Some(start @ 1..) = guided {
                        req["controlStart"] = json!(start);
                    }
                }
                if preview == Preview::Compact {
                    req["compactPreview"] = Value::Bool(true);
                }
                if native_lan && (h264 || preview == Preview::Avc) {
                    req["hardwarePreview"] = Value::Bool(true);
                }
                if native_lan && hd2 {
                    req["fastDesktop"] = Value::Bool(true);
                    if hd3 {
                        req["motionCopy"] = Value::Bool(true);
                        if hd4 {
                            req["adaptiveMotion"] = Value::Bool(true);
                            if hd5 {
                                req["cacheBackground"] = Value::Bool(true);
                                if hd6 {
                                    req["previewRepair"] = Value::Bool(true);
                                }
                            }
                        }
                    }
                }
                if let Some(cap) = quality {
                    req["quality"] = json!(cap);
                }
                // Private host metadata, never taken from a viewer request.
                #[cfg(target_os = "macos")]
                if self.group.is_some()
                    && matches!(reader, Transport::Native(_))
                    && self.viewers.lock().unwrap().controls(&peer)
                {
                    req["nativeController"] = Value::Bool(true);
                    if native_lan && !hd2 {
                        req["appControl"] = Value::Bool(true);
                    }
                }
                if follow && self.copies.get().is_none() {
                    req["follow"] = Value::Bool(true);
                }
                #[cfg(any(target_os = "macos", windows))]
                if matches!(reader, Transport::Browser(_)) || native_hd {
                    req["hd"] = Value::Bool(true);
                }
                if let Some(events) = &input
                    && clip.is_none()
                {
                    req["input"] = events.clone();
                }
                writeln!(src.get_mut(), "{req}")?;
                let bytes = line(src, MAX_REPLY)?;
                let local: Value = serde_json::from_slice(&bytes)?;
                if local["ok"] == false {
                    paused = match local["error"].as_str() {
                        Some("desktop_unavailable") => Some(DesktopPause::Unavailable),
                        Some("desktop_access") => Some(DesktopPause::Access),
                        Some("display_probe" | "display_changed" | "dpi_unavailable")
                            if local["desktop"] == true =>
                        {
                            Some(DesktopPause::Display)
                        }
                        Some("capture_failed") if local["desktop"] == true => {
                            Some(DesktopPause::Capture)
                        }
                        _ => None,
                    };
                    if paused.is_some() {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                }
                generation = local["displayGeneration"].as_u64();
                let mut clean = sanitize(&local)?;
                if inspect
                    && clean["desktop"] == true
                    && clean["control"] == true
                    && clean["focusEpoch"].is_u64()
                {
                    tree = ai::foreground(&local["guidedWindow"]);
                }
                if local["copyOut"] == true && clean["desktop"] == true && clean["control"] == true
                {
                    clean["copyOut"] = Value::Bool(true);
                    if follow
                        && let Some(text) = local["copied"].as_str().filter(|s| clipboard::safe(s))
                    {
                        clean["copied"] = json!(text);
                    }
                }
                Ok(clean)
            })();
            if self.stopped.load(Ordering::Acquire) {
                return Ok(());
            }
            if peer.interrupted.swap(false, Ordering::AcqRel)
                || self.desktop_paused.load(Ordering::Acquire)
            {
                suspend = Some(*self.pause_reason.lock().unwrap());
                continue;
            }
            suspend = paused.or_else(|| {
                (reply.is_err() && matches!(self.source, Source::Resident(_)))
                    .then_some(DesktopPause::Worker)
            });
            if suspend.is_some() {
                continue;
            }
            match reply {
                Ok(mut value) => {
                    if need_full && value["video"]["kind"] != "full" {
                        return reader.reject("unavailable");
                    }
                    need_full = false;
                    if !native_lan {
                        value.as_object_mut().unwrap().remove("focusRect");
                        value.as_object_mut().unwrap().remove("browserRect");
                        value.as_object_mut().unwrap().remove("browserFill");
                        value.as_object_mut().unwrap().remove("windowsApp");
                        value.as_object_mut().unwrap().remove("macApp");
                        value.as_object_mut().unwrap().remove("appError");
                    }
                    let _publish =
                        (agent_stream && transfer.is_none()).then(|| self.transfer.lock().unwrap());
                    if !self.viewers.lock().unwrap().controls(&peer) {
                        tree = None;
                        if value["desktop"] == true && value["control"] == true {
                            value["controlBusy"] = json!(true);
                        }
                        for k in [
                            "control",
                            "instant",
                            "ime",
                            "winIme",
                            "pasteText",
                            "cursor",
                            "inputOk",
                            "focusEpoch",
                            "focusRect",
                            "browserRect",
                            "browserFill",
                            "windowsApp",
                            "macApp",
                            "appError",
                            "copied",
                            "copyOut",
                        ] {
                            value.as_object_mut().unwrap().remove(k);
                        }
                    }
                    // Confirm the desktop is still controllable before touching the clipboard.
                    clipboard::apply(self.clipboard.get().map(Arc::as_ref), clip, &mut value);
                    if let Some(source) = self.copies.get()
                        && matches!(reader, Transport::Native(_))
                    {
                        let epoch = self.copy_epoch.load(Ordering::Acquire);
                        if copy_epoch != epoch {
                            copies = clipboard::Watch::default();
                            copy_epoch = epoch;
                        }
                        if epoch % 2 == 1 {
                            copies.poll(source.as_ref(), follow, clip.is_some(), &mut value);
                            if self.copy_epoch.load(Ordering::Acquire) != epoch {
                                value.as_object_mut().unwrap().remove("copied");
                                value.as_object_mut().unwrap().remove("copyOut");
                            }
                        }
                    }
                    if value["clipboard"] == true
                        || value["pasteText"] == true
                        || value["copyOut"] == true
                    {
                        value["clipboardMaxBytes"] = json!(MAX_CLIPBOARD_BYTES);
                    }
                    audio.as_ref().unwrap().attach(&mut value, sound);
                    quality_base = value
                        .get("displayModes")
                        .and_then(|_| value["video"]["seq"].as_u64());
                    let mut next = Grant::advertised(&value);
                    if let (Some(g), Some((rows, lease))) = (&mut next, tree) {
                        g.guided = Some(lease);
                        value["controls"] = rows;
                    }
                    // Task streams always dispatch on the checked main socket.
                    if native_lan && !agent_stream {
                        owner.publish(&mut value, next.as_ref(), generation, pushed);
                    }
                    last_desktop = value["video"]["seq"]
                        .as_u64()
                        .filter(|_| value["desktop"] == true);
                    drop(_publish);
                    drop(transfer);
                    reader.send(&value)?;
                    grant = next;
                    if burst {
                        let Some(seq) = last_desktop else {
                            return reader.reject("unavailable");
                        };
                        // Preserve only options that the just-sent frame still offers.
                        let follow = follow && grant.as_ref().is_some_and(|g| g.copy_out);
                        let quality = quality.filter(|_| quality_base == Some(seq));
                        continuation = Some((
                            Some(seq),
                            None,
                            sound,
                            follow,
                            quality,
                            false,
                            preview,
                            None,
                            Seat::Native,
                        ));
                    }
                }
                Err(_) => return reader.reject("unavailable"),
            }
        }
    }

    fn listen(self: Arc<Self>, listener: TcpListener) {
        let mut relay: Option<thread::JoinHandle<()>> = None;
        let mut workers = Vec::<thread::JoinHandle<()>>::new();
        while !self.stopped.load(Ordering::Acquire) {
            if let Ok(mut lane) = self.lane.try_lock() {
                lane.tick();
            }
            if self.ai.as_ref().is_some_and(ai::Invitation::expired) {
                self.stopped.store(true, Ordering::Release);
                break;
            }
            if relay.as_ref().is_some_and(thread::JoinHandle::is_finished)
                && let Some(worker) = relay.take()
            {
                let _ = worker.join();
            }
            if relay.is_none() && self.access.lock().unwrap().enabled() {
                let hub = self.clone();
                relay = thread::Builder::new()
                    .name("pilot-relay".into())
                    .spawn(move || hub.relay())
                    .ok();
            }
            for index in (0..workers.len()).rev() {
                if workers[index].is_finished() {
                    let _ = workers.swap_remove(index).join();
                }
            }
            {
                let mut peers = self.peers.lock().unwrap();
                peers.retain(|weak| {
                    let Some(peer) = weak.upgrade() else {
                        return false;
                    };
                    // Absolute deadline also catches clients sending one byte at a time.
                    if !peer.authenticated.load(Ordering::Acquire)
                        && peer.since.elapsed() >= AUTH_TIME
                    {
                        peer.stop();
                    }
                    true
                });
                if let Ok((socket, _)) = listener.accept()
                    && peers.len() < MAX_PENDING
                    && !self.stopped.load(Ordering::Acquire)
                    && let Ok(remote) = socket.try_clone()
                {
                    let peer = Arc::new(Peer {
                        remote,
                        upstream: Mutex::new(None),
                        since: Instant::now(),
                        authenticated: AtomicBool::new(false),
                        live: AtomicBool::new(false),
                        interrupted: AtomicBool::new(false),
                    });
                    peers.push(Arc::downgrade(&peer));
                    let hub = self.clone();
                    if let Ok(worker) = thread::Builder::new()
                        .name("pilot-tls-client".into())
                        .spawn(move || {
                            let _ = hub.serve(socket, peer, true);
                        })
                    {
                        workers.push(worker);
                    }
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        drop(listener);
        self.access.lock().unwrap().stop();
        for peer in self.peers.lock().unwrap().iter().filter_map(Weak::upgrade) {
            peer.stop();
        }
        for worker in workers.into_iter().chain(relay) {
            let _ = worker.join();
        }
    }
}

fn bind_error(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::AddrInUse => "port_in_use",
        io::ErrorKind::PermissionDenied => "port_denied",
        io::ErrorKind::AddrNotAvailable => "invalid_bind",
        _ => "bind_failed",
    }
}

// Bind the actual listener, not a probe. On Windows an exclusive listener
// (e.g. RustDesk) can return WSAEACCES instead of WSAEADDRINUSE.
fn listen_at(ip: Ipv4Addr, port: u16, auto: bool) -> Result<TcpListener, &'static str> {
    match TcpListener::bind((ip, port)) {
        Ok(listener) => Ok(listener),
        Err(e)
            if auto
                && port != 0
                && matches!(
                    e.kind(),
                    io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                ) =>
        {
            TcpListener::bind((ip, 0)).map_err(|e| bind_error(&e))
        }
        Err(e) => Err(bind_error(&e)),
    }
}

pub struct Direct {
    bound_port: u16,
    #[cfg(windows)]
    listener: Option<thread::JoinHandle<()>>,
    #[cfg(test)]
    cert: rustls::pki_types::CertificateDer<'static>,
    uri: String,
    hub: Arc<Hub>,
}
impl Direct {
    pub fn start(endpoint: &str, bind: &str) -> Result<Self, &'static str> {
        if !addresses().iter().any(|ip| ip == bind) {
            return Err("invalid_bind");
        }
        let ip = bind.parse().map_err(|_| "invalid_bind")?;
        Self::start_on(Source::parse(endpoint)?, ip)
    }
    /// The caller owns a new directory restricted to the service and its operator.
    pub fn provision_resident(dir: &std::path::Path, request: &Value) -> Result<(), &'static str> {
        let file = dir.join("sharing.json");
        if file.exists()
            || request["op"] != "save"
            || request["autoPort"] != false
            || !request["password"].is_string()
            || !request["startup"].is_object()
        {
            return Err("invalid_provision");
        }
        settings::command_at(request, &file, None)?;
        Ok(())
    }

    /// Service mode uses an explicitly provisioned fixed password, a stable
    /// address and a separate service-account identity. Never choose another NIC.
    pub fn start_resident(
        dir: &std::path::Path,
        connect: DesktopConnector,
    ) -> Result<Self, &'static str> {
        let mut cfg = settings::Settings::read(&dir.join("sharing.json"))?;
        let bind = cfg.startup["ip"].as_str().ok_or("missing_startup_grant")?;
        if cfg.fixed.is_none() || !addresses().iter().any(|ip| ip == bind) {
            return Err("invalid_bind");
        }
        let ip = bind.parse().map_err(|_| "invalid_bind")?;
        let relay = if cfg.startup["relay"] == true {
            let id: u32 = std::fs::read_to_string(dir.join("device-id"))
                .map_err(|_| "invalid_id")?
                .trim()
                .parse()
                .map_err(|_| "invalid_id")?;
            if !(100_000_000..=999_999_999).contains(&id) {
                return Err("invalid_id");
            }
            Some(id)
        } else {
            None
        };
        cfg.auto_port = false;
        let identity = identity::open(&dir.join("identity/host.identity"), ip)?;
        let direct = Self::bind_identity(Source::Resident(connect), ip, None, Some(cfg), identity)?;
        if let Some(id) = relay {
            direct.hub.access.lock().unwrap().id = id;
        }
        Ok(direct)
    }
    /// A temporary-only invitation alongside a resident broker never reads or updates
    /// persistent settings, credentials, or the configured listener's CURRENT.
    pub fn start_invitation(
        endpoint: &str,
        bind: &str,
        prefer_default: bool,
    ) -> Result<Self, &'static str> {
        if !addresses().iter().any(|ip| ip == bind) {
            return Err("invalid_bind");
        }
        Self::bind_invitation(
            Source::parse(endpoint)?,
            bind.parse().map_err(|_| "invalid_bind")?,
            if prefer_default { 21118 } else { 0 },
        )
    }

    fn bind_invitation(source: Source, ip: Ipv4Addr, port: u16) -> Result<Self, &'static str> {
        // Preserve multi-viewer and fast-input support, but use a fresh
        // certificate and temporary codes scoped to this invitation only.
        Self::bind_with(
            source,
            ip,
            None,
            Some(settings::Settings {
                auto_port: true,
                port,
                startup: Value::Null,
                fixed: None,
            }),
        )
    }

    pub fn start_configured(endpoint: &str, bind: &str) -> Result<Self, &'static str> {
        Self::configured_on(endpoint, bind, None)
    }

    /// Explicitly use the interactive user's verifier and certificate, never
    /// the service's. The independent port must not update saved preferences.
    pub fn start_fixed_invitation(
        endpoint: &str,
        bind: &str,
        prefer_default: bool,
    ) -> Result<Self, &'static str> {
        Self::configured_on(endpoint, bind, Some(if prefer_default { 21118 } else { 0 }))
    }

    fn configured_on(
        endpoint: &str,
        bind: &str,
        invitation_port: Option<u16>,
    ) -> Result<Self, &'static str> {
        if !addresses().iter().any(|ip| ip == bind) {
            return Err("invalid_bind");
        }
        let ip = bind.parse().map_err(|_| "invalid_bind")?;
        let mut current = settings::CURRENT.lock().map_err(|_| "share_settings")?;
        let mut cfg = settings::load()?;
        if let Some(port) = invitation_port {
            if cfg.fixed.is_none() {
                return Err("fixed_password_required");
            }
            cfg.port = port;
            cfg.auto_port = true;
            cfg.startup = Value::Null;
        }
        let source = Source::parse(endpoint)?;
        let identity = identity::open(&settings::path()?.with_file_name("host.identity"), ip)?;
        let direct = Self::bind_identity(source, ip, None, Some(cfg.clone()), identity)?;
        if invitation_port.is_none() {
            settings::remember(cfg, direct.bound_port)?;
        }
        *current = Arc::downgrade(&direct.hub);
        Ok(direct)
    }
    fn start_on(source: Source, ip: Ipv4Addr) -> Result<Self, &'static str> {
        Self::bind(source, ip, None)
    }
    pub fn start_ai(endpoint: &str, bind: &str, writable: bool) -> Result<Self, &'static str> {
        if !addresses().iter().any(|ip| ip == bind) {
            return Err("invalid_bind");
        }
        Self::bind(
            Source::parse(endpoint)?,
            bind.parse().map_err(|_| "invalid_bind")?,
            Some(ai::Invitation::new(writable)),
        )
    }
    pub fn start_ai_desktop(
        endpoint: &str,
        bind: &str,
        writable: bool,
    ) -> Result<Self, &'static str> {
        if !addresses().iter().any(|ip| ip == bind) {
            return Err("invalid_bind");
        }
        Self::bind(
            Source::parse(endpoint)?,
            bind.parse().map_err(|_| "invalid_bind")?,
            Some(ai::Invitation::desktop(writable)),
        )
    }
    pub fn active(&self) -> bool {
        !self.hub.stopped.load(Ordering::Acquire)
            && !self.hub.ai.as_ref().is_some_and(ai::Invitation::expired)
    }
    fn bind(
        source: Source,
        ip: Ipv4Addr,
        ai: Option<ai::Invitation>,
    ) -> Result<Self, &'static str> {
        Self::bind_with(source, ip, ai, None)
    }
    fn bind_with(
        source: Source,
        ip: Ipv4Addr,
        ai: Option<ai::Invitation>,
        prefs: Option<settings::Settings>,
    ) -> Result<Self, &'static str> {
        Self::bind_identity(source, ip, ai, prefs, identity::fresh(ip)?)
    }
    fn bind_identity(
        source: Source,
        ip: Ipv4Addr,
        ai: Option<ai::Invitation>,
        prefs: Option<settings::Settings>,
        identity::Identity { cert, key }: identity::Identity,
    ) -> Result<Self, &'static str> {
        let group = if prefs.is_some() {
            Some(getrandom::u64().map_err(|_| "entropy_unavailable")?)
        } else {
            None
        };
        let auto_port = prefs.as_ref().is_some_and(|p| p.auto_port);
        let port = prefs.as_ref().map_or(0, |p| p.port);
        let mut access = access::Access::default();
        access.fixed = prefs.and_then(|p| p.fixed);
        let fingerprint = format!("{:x}", Sha256::digest(cert.as_ref()));
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(|_| "entropy_unavailable")?;
        let token = format!("{:x}", Sha256::digest(random));
        let secret = Sha256::digest(token.as_bytes()).into();
        #[allow(deprecated)] // ring is the explicit provider for all supported desktop targets.
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| "tls_failed")?
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key.into())
            .map_err(|_| "device_identity")?;
        config.alpn_protocols = if ai.is_some() {
            vec![b"pilot-ai1".to_vec()]
        } else if cfg!(target_os = "macos") {
            vec![
                b"pilot-avc1".to_vec(),
                b"pilot-avc2".to_vec(),
                b"pilot-hd8".to_vec(),
                b"pilot-hd7".to_vec(),
                b"pilot-hd6".to_vec(),
                b"pilot-hd5".to_vec(),
                b"pilot-hd4".to_vec(),
                b"pilot-hd3".to_vec(),
                b"pilot-hd2".to_vec(),
                b"pilot-hd1".to_vec(),
                b"http/1.1".to_vec(),
            ]
        } else if cfg!(windows) {
            vec![
                b"pilot-hd8".to_vec(),
                b"pilot-hd7".to_vec(),
                b"pilot-hd6".to_vec(),
                b"pilot-hd5".to_vec(),
                b"pilot-hd4".to_vec(),
                b"pilot-hd3".to_vec(),
                b"pilot-hd2".to_vec(),
                b"pilot-hd1".to_vec(),
                b"http/1.1".to_vec(),
            ]
        } else {
            vec![b"pilot-hd1".to_vec(), b"http/1.1".to_vec()]
        };
        if group.is_some() && ai.is_none() {
            config.alpn_protocols.push(b"pilot-aip1".to_vec());
        }
        if group.is_none() {
            config
                .alpn_protocols
                .retain(|p| p != b"pilot-hd7" && p != b"pilot-hd8" && p != b"pilot-avc2");
        }
        let listener = listen_at(ip, port, auto_port)?;
        listener.set_nonblocking(true).map_err(|_| "bind_failed")?;
        let addr = listener.local_addr().map_err(|_| "bind_failed")?;
        let scheme = if ai.is_some() {
            "pilot+ai"
        } else {
            "pilot+tls"
        };
        let uri = format!("{scheme}://{addr}#{fingerprint}.{token}");
        let hub = Arc::new(Hub {
            lane: Mutex::default(),
            access: Mutex::new(access),
            token,
            ai,
            clipboard: std::sync::OnceLock::new(),
            copies: std::sync::OnceLock::new(),
            copy_epoch: Default::default(),
            audio: AudioSink::default(),
            source,
            secret,
            config: Arc::new(config),
            group,
            viewers: Mutex::default(),
            transfer: Mutex::new(()),
            viewer: Mutex::new(()),
            peers: Mutex::new(Vec::new()),
            desktop_paused: AtomicBool::new(false),
            pause_reason: Mutex::new(DesktopPause::Unavailable),
            stopped: AtomicBool::new(false),
        });
        let worker = hub.clone();
        let _listener = thread::Builder::new()
            .name("pilot-tls".into())
            .spawn(move || worker.listen(listener))
            .map_err(|_| "worker_unavailable")?;
        Ok(Self {
            bound_port: addr.port(),
            #[cfg(windows)]
            listener: Some(_listener),
            uri,
            hub,
            #[cfg(test)]
            cert,
        })
    }
    /// Retire capture, AI and input sessions. Native viewers may keep their
    /// TLS transport, but must obtain a fresh full frame before any input.
    pub fn pause_desktop(&self, paused: bool) {
        self.set_desktop_pause(paused.then_some(DesktopPause::Unavailable));
    }

    pub fn set_desktop_pause(&self, reason: Option<DesktopPause>) {
        if let Some(reason) = reason {
            *self.hub.pause_reason.lock().unwrap() = reason;
        }
        let paused = reason.is_some();
        if !self.hub.desktop_paused.swap(paused, Ordering::AcqRel) && paused {
            self.hub.lane.lock().unwrap().revoke();
            for peer in self
                .hub
                .peers
                .lock()
                .unwrap()
                .iter()
                .filter_map(Weak::upgrade)
            {
                if peer.live.load(Ordering::Acquire) {
                    peer.interrupted.store(true, Ordering::Release);
                    if let Some(source) = peer.upstream.lock().unwrap().take() {
                        source.stop();
                    }
                } else {
                    peer.stop();
                }
            }
        }
    }

    pub fn enable_copy_out(&self, source: Arc<dyn CopySource>) {
        let _ = self.hub.copies.set(source);
        self.set_copy_out(true);
    }
    pub fn disable_copy_out(&self) {
        self.set_copy_out(false);
    }
    fn set_copy_out(&self, enabled: bool) {
        let _ = self
            .hub
            .copy_epoch
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                ((n % 2 == 1) != enabled).then(|| n.wrapping_add(1))
            });
    }
    pub fn enable_clipboard(&self, clipboard: Arc<dyn Clipboard>) {
        let _ = self.hub.clipboard.set(clipboard);
    }
    pub fn audio_sink(&self) -> AudioSink {
        self.hub.audio.clone()
    }
    pub fn uri(&self) -> &str {
        &self.uri
    }
}

impl Drop for Direct {
    fn drop(&mut self) {
        self.hub.stopped.store(true, Ordering::Release);
        self.hub.access.lock().unwrap().stop();
        // Mac captures may be awaiting this very UI thread. Never join them here.
        for peer in self
            .hub
            .peers
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
        {
            peer.stop();
        }
        // Ensure no worker retains an instruction pointer into the Windows DLL on unload.
        #[cfg(windows)]
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::{ClientConfig, ClientConnection, RootCertStore};

    #[test]
    fn explicit_private_bind_and_local_sources_only() {
        for b in [0, 63, 64, 127, 128, 255] {
            assert_eq!(
                shared_address(Ipv4Addr::new(100, b, 2, 3)),
                (64..=127).contains(&b)
            );
        }
        for ip in [
            "",
            "0.0.0.0",
            "127.0.0.1",
            "::1",
            "203.0.113.1",
            "169.254.0.1",
        ] {
            assert!(Direct::start("/tmp/no-such-socket", ip).is_err());
        }
        for addr in addresses() {
            let ip = addr.parse::<Ipv4Addr>().unwrap();
            assert!(
                ip.is_private()
                    || (shared_address(ip) && std::env::var("PILOT_OVERLAY_IP").unwrap() == addr)
            );
        }
        assert!(Source::parse(&format!("pilot://192.168.0.10:9#{}", "a".repeat(64))).is_err());
        assert!(Source::parse("pilot://127.0.0.1:9#abc").is_err());
        #[cfg(unix)]
        assert_eq!(
            Source::parse("/tmp/demo.sock").unwrap().request(Some(1)),
            json!({"op":"live","base":1})
        );
    }

    type Viewer = BufReader<StreamOwned<ClientConnection, TcpStream>>;
    pub(super) fn client(direct: &Direct, addr: &str) -> Viewer {
        client_with_socket(direct, TcpStream::connect(addr).unwrap())
    }
    fn client_with_socket(direct: &Direct, s: TcpStream) -> Viewer {
        viewer_protocol(direct, s, false)
    }
    fn viewer_protocol(direct: &Direct, s: TcpStream, fast: bool) -> Viewer {
        let mut roots = RootCertStore::empty();
        roots.add(direct.cert.clone()).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        if direct.hub.ai.is_some() {
            config.alpn_protocols = vec![b"pilot-ai1".to_vec()];
        } else {
            config.alpn_protocols = vec![b"pilot-hd1".to_vec()];
            if fast {
                config.alpn_protocols.insert(0, b"pilot-hd2".to_vec());
                config.alpn_protocols.insert(0, b"pilot-hd3".to_vec());
                config.alpn_protocols.insert(0, b"pilot-hd4".to_vec());
                config.alpn_protocols.insert(0, b"pilot-hd5".to_vec());
                config.alpn_protocols.insert(0, b"pilot-hd6".to_vec());
                config.alpn_protocols.insert(0, b"pilot-hd7".to_vec());
                config.alpn_protocols.insert(0, b"pilot-hd8".to_vec());
            }
        }
        let tls = ClientConnection::new(Arc::new(config), "127.0.0.1".try_into().unwrap()).unwrap();
        // Concurrent debug-mode password verification can take several seconds.
        s.set_read_timeout(Some(Duration::from_secs(12))).unwrap();
        BufReader::new(StreamOwned::new(tls, s))
    }
    fn expected_live(mut req: Value) -> Value {
        if cfg!(any(target_os = "macos", windows)) {
            req["hd"] = json!(true);
        }
        req
    }

    pub(super) fn exchange(viewer: &mut Viewer, req: Value) -> Value {
        let mut data = serde_json::to_vec(&req).unwrap();
        data.push(b'\n');
        viewer.get_mut().write_all(&data).unwrap();
        viewer.get_mut().flush().unwrap();
        serde_json::from_slice(&line(viewer, 8192).unwrap()).unwrap()
    }

    #[test]
    fn paused_desktop_keeps_tls_but_replaces_capture_and_grants() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let std::net::SocketAddr::V4(local) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let direct = Direct::bind(
            Source::Tcp(local, "a".repeat(64)),
            Ipv4Addr::LOCALHOST,
            None,
        )
        .unwrap();
        let host = direct
            .uri()
            .split_once("://")
            .unwrap()
            .1
            .split_once('#')
            .unwrap()
            .0;
        let live = json!({"op":"live","token":direct.hub.token,"base":null});
        let upstream = thread::spawn(move || {
            for seq in 1..=6 {
                let mut r = BufReader::new(listener.accept().unwrap().0);
                let req: Value = serde_json::from_slice(&line(&mut r, 2048).unwrap()).unwrap();
                assert!(req.get("input").is_none());
                assert_eq!(req["base"], Value::Null);
                let reply = match seq {
                    2 => json!({"ok":false,"error":"desktop_unavailable"}),
                    3 => json!({"ok":false,"error":"desktop_access"}),
                    4 => json!({"ok":false,"error":"display_probe","desktop":true}),
                    5 => {
                        json!({"ok":false,"error":"capture_failed","desktop":true,"details":"private"})
                    }
                    _ => {
                        json!({"ok":true,"desktop":true,"video":{"kind":"full","size":[100,80],"seq":seq}})
                    }
                };
                writeln!(r.get_mut(), "{reply}").unwrap();
                if seq == 1 {
                    assert!(r.fill_buf().unwrap().is_empty());
                }
            }
        });
        let mut old = client(&direct, host);
        assert_eq!(exchange(&mut old, live.clone())["video"]["seq"], 1);
        direct.pause_desktop(true);
        assert!(direct.active());
        let mut invalid = live.clone();
        invalid["token"] = json!("not-authorized");
        assert_eq!(
            exchange(&mut client(&direct, host), invalid)["error"],
            "unauthorized"
        );
        for reason in [
            DesktopPause::Unavailable,
            DesktopPause::Access,
            DesktopPause::Display,
        ] {
            direct.set_desktop_pause(Some(reason));
            let blocked = exchange(&mut old, live.clone());
            assert_eq!(blocked["error"], "desktop_paused");
            assert_eq!(blocked["resume"], true);
            assert_eq!(blocked["reason"], reason.code());
        }
        direct.pause_desktop(false);
        for reason in ["unavailable", "access", "display", "capture"] {
            let failed_read = exchange(&mut old, live.clone());
            assert_eq!(
                failed_read,
                json!({"ok":false,"error":"desktop_paused","resume":true,"reason":reason})
            );
        }
        assert_eq!(exchange(&mut old, live.clone())["video"]["seq"], 6);
        // A short interruption entirely between polls still revokes the old base.
        direct.pause_desktop(true);
        direct.pause_desktop(false);
        let mut stale = live;
        stale["base"] = json!(6);
        assert_eq!(exchange(&mut old, stale.clone())["error"], "desktop_paused");
        assert_eq!(exchange(&mut old, stale)["error"], "expired_frame");
        upstream.join().unwrap();
    }

    #[test]
    fn resident_reconnects_with_a_fresh_desktop_after_pause() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let ready = Arc::new(AtomicBool::new(false));
        let online = ready.clone();
        let source = Source::Resident(Arc::new(move || {
            if !online.load(Ordering::Acquire) {
                return Err(io::Error::other("no desktop"));
            }
            let socket = TcpStream::connect(addr)?;
            Ok((Box::new(socket.try_clone()?), Box::new(socket)))
        }));
        let direct = Direct::bind(source, Ipv4Addr::LOCALHOST, None).unwrap();
        let uri = direct.uri();
        let host = uri.split_once("://").unwrap().1.split_once('#').unwrap().0;
        let live = json!({"op":"live","token":direct.hub.token,"base":null});
        let mut viewer = client(&direct, host);
        let paused = exchange(&mut viewer, live.clone());
        assert_eq!(paused["error"], "desktop_paused");
        assert_eq!(paused["reason"], "worker");
        ready.store(true, Ordering::Release);
        let worker = thread::spawn(move || {
            for seq in [1, 2] {
                let mut r = BufReader::new(listener.accept().unwrap().0);
                let req: Value = serde_json::from_slice(&line(&mut r, 2048).unwrap()).unwrap();
                assert_eq!(req["op"], "live");
                assert_eq!(req["token"], "local-pipe");
                assert_eq!(req["base"], Value::Null);
                assert!(req.get("input").is_none());
                let reply = json!({"ok":true,"desktop":true,"control":true,"video":{"kind":"full","size":[100,80],"seq":seq}});
                writeln!(r.get_mut(), "{reply}").unwrap();
                if seq == 1 {
                    // Crash after receiving input, before acknowledging it.
                    let sent: Value = serde_json::from_slice(&line(&mut r, 2048).unwrap()).unwrap();
                    assert_eq!(sent["input"][0]["key"], "enter");
                }
            }
        });
        assert_eq!(exchange(&mut viewer, live.clone())["video"]["seq"], 1);
        let key = json!({"op":"live","token":direct.hub.token,"base":1,"input":[{"kind":"key","key":"enter"}]});
        let lost = exchange(&mut viewer, key.clone());
        assert_eq!(lost["error"], "desktop_paused");
        assert_eq!(lost["resume"], true);
        assert_eq!(lost["reason"], "worker");
        assert_eq!(exchange(&mut viewer, live)["video"]["seq"], 2);
        assert_eq!(exchange(&mut viewer, key)["error"], "expired_frame");
        worker.join().unwrap();
    }

    #[test]
    fn continuation_requires_guided_read_and_prior_frame() {
        let token = "a".repeat(64);
        let secret = Sha256::digest(token.as_bytes()).into();
        let q = json!({"token":token,"op":"live","base":7,"guidedControls":true,"controlStart":12});
        let auth = |r: &Value| authorize(r.to_string().as_bytes(), &secret, None);
        assert_eq!(auth(&q).unwrap().7, Some(12));
        for (key, value) in [
            ("guidedControls", json!(false)),
            ("base", Value::Null),
            ("controlStart", json!(0)),
            ("controlStart", json!(16384)),
            ("input", json!([])),
            ("op", json!("burst")),
        ] {
            let mut bad = q.clone();
            bad[key] = value;
            assert!(auth(&bad).is_err());
        }
    }

    #[test]
    fn burst_is_authenticated_read_only_and_bounded() {
        let token = "d".repeat(64);
        let secret = Sha256::digest(token.as_bytes()).into();
        let mut req = json!({"op":"burst","base":1,"token":token});
        assert!(
            authorize(req.to_string().as_bytes(), &secret, None)
                .unwrap()
                .5
        );
        for (key, value) in [
            ("op", json!("stream")),
            ("token", json!("bad")),
            ("base", Value::Null),
            ("input", json!([])),
            ("count", json!(3)),
            ("preview", json!("unknown")),
        ] {
            req[key] = value;
            assert!(authorize(req.to_string().as_bytes(), &secret, None).is_err());
            req = json!({"op":"burst","base":1,"token":token});
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    fn burst_fixture() -> (Direct, TcpListener) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let std::net::SocketAddr::V4(a) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let direct = Direct::bind_with(
            Source::Tcp(a, "a".repeat(64)),
            Ipv4Addr::LOCALHOST,
            None,
            Some(settings::Settings {
                auto_port: false,
                port: 0,
                fixed: None,
                startup: Value::Null,
            }),
        )
        .unwrap();
        (direct, listener)
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn hd7_second_frame_needs_no_pull_and_stops_at_two() {
        let (direct, listener) = burst_fixture();
        let upstream = thread::spawn(move || {
            let mut r = BufReader::new(listener.accept().unwrap().0);
            for seq in 1..=4 {
                let req: Value = serde_json::from_slice(&line(&mut r, 2048).unwrap()).unwrap();
                assert_eq!(req["op"], "live");
                assert_eq!(req["compactPreview"] == true, matches!(seq, 2 | 3));
                assert!(req.get("input").is_none());
                assert_eq!(
                    req["base"],
                    if seq == 1 {
                        Value::Null
                    } else {
                        json!(seq - 1)
                    }
                );
                let reply = json!({"ok":true,"desktop":true,"video":{"seq":seq,"kind":"same","size":[60,40],"base":seq-1}});
                writeln!(r.get_mut(), "{reply}").unwrap();
                if seq == 3 {
                    r.get_mut()
                        .set_read_timeout(Some(Duration::from_millis(40)))
                        .unwrap();
                    assert!(matches!(
                        r.fill_buf().unwrap_err().kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ));
                    r.get_mut()
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                }
            }
        });
        let addr = direct
            .uri()
            .split_once("://")
            .unwrap()
            .1
            .split_once('#')
            .unwrap()
            .0;
        let mut client = viewer_protocol(&direct, TcpStream::connect(addr).unwrap(), true);
        let live = |op: &str, base: Value| json!({"op":op,"token":direct.hub.token,"base":base});
        assert_eq!(
            exchange(&mut client, live("live", Value::Null))["video"]["seq"],
            1
        );
        let mut pair = live("burst", json!(1));
        pair["preview"] = json!("compact");
        assert_eq!(exchange(&mut client, pair)["video"]["seq"], 2);
        let extra: Value = serde_json::from_slice(&line(&mut client, 4096).unwrap()).unwrap();
        assert_eq!(extra["video"]["seq"], 3);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(
            exchange(&mut client, live("live", json!(3)))["video"]["seq"],
            4
        );
        assert_eq!(
            exchange(&mut client, live("burst", json!(2)))["error"],
            "bad_request"
        );
        upstream.join().unwrap();
    }

    // Private, loopback-only source for the production Flutter transport.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    #[ignore = "started by scripts/bench-push.sh"]
    fn synthetic_push_source() {
        let (direct, listener) = burst_fixture();
        let path = std::env::var("PILOT_FIXTURE").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap()
            .write_all(direct.uri().as_bytes())
            .unwrap();
        listener.set_nonblocking(true).unwrap();
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(120) && std::path::Path::new(&path).exists() {
            let Ok((socket, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            socket.set_nodelay(true).unwrap();
            let mut source = BufReader::new(socket);
            let mut encoder = crate::Encoder::default();
            let (w, h) = (1920, 1080);
            let mut pixels = vec![64; w * h * 3];
            let mut seed = 42u32;
            while let Ok(data) = line(&mut source, 4096) {
                let req: Value = serde_json::from_slice(&data).unwrap();
                assert!(req.get("input").is_none());
                // Change a 128 x 128 region on every sample. Deliberately no
                // desktop capture, user input, clipboard or display refresh.
                for row in pixels.chunks_exact_mut(w * 3).take(128) {
                    for b in &mut row[..128 * 3] {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        *b = (seed >> 24) as u8;
                    }
                }
                let video = encoder
                    .encode_fast(&pixels, w, h, req["base"].as_u64())
                    .unwrap();
                let reply = json!({"ok":true,"desktop":true,"controls":[],"video":video});
                if writeln!(source.get_mut(), "{reply}").is_err() {
                    break;
                }
            }
        }
    }

    #[test]
    fn native_input_bypasses_blocked_capture_and_expires_with_viewer() {
        use std::sync::mpsc;
        struct Sink(mpsc::Sender<Value>);
        impl DesktopInput for Sink {
            fn apply(&mut self, generation: u64, size: (usize, usize), events: &[Value]) -> bool {
                assert_eq!((generation, size), (7, (100, 80)));
                self.0.send(events[0].clone()).unwrap();
                true
            }
            fn release(&mut self) {}
            fn tick(&mut self) {}
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let source = Source::Tcp(
            match listener.local_addr().unwrap() {
                std::net::SocketAddr::V4(a) => a,
                _ => unreachable!(),
            },
            "a".repeat(64),
        );
        let direct = Direct::bind_with(
            source,
            Ipv4Addr::LOCALHOST,
            None,
            Some(settings::Settings {
                auto_port: false,
                port: 0,
                fixed: None,
                startup: Value::Null,
            }),
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        direct.enable_input(Box::new(Sink(tx)));
        let (busy, waiting) = mpsc::channel();
        let (go, hold) = mpsc::channel();
        let upstream = thread::spawn(move || {
            let mut r = BufReader::new(listener.accept().unwrap().0);
            for seq in 1..=5 {
                let request: Value = serde_json::from_slice(&line(&mut r, 1024).unwrap()).unwrap();
                assert_eq!(
                    request["fastDesktop"] == true,
                    cfg!(any(windows, target_os = "macos"))
                );
                assert_eq!(
                    request["motionCopy"] == true,
                    cfg!(any(windows, target_os = "macos"))
                );
                assert_eq!(
                    request["adaptiveMotion"] == true,
                    cfg!(any(windows, target_os = "macos"))
                );
                for key in ["cacheBackground", "previewRepair"] {
                    assert_eq!(
                        request[key] == true,
                        cfg!(any(windows, target_os = "macos"))
                    );
                }
                if seq == 2 {
                    busy.send(()).unwrap();
                    hold.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                let response = json!({"ok":true,"desktop":true,"control":seq<5,"instant":true,"displayGeneration":7,
                    "video":{"kind":if matches!(seq,2|3) {"same"} else {"full"},"base":seq-1,"size":[100,80],"seq":seq}});
                writeln!(r.get_mut(), "{response}").unwrap();
            }
        });
        let addr = direct
            .uri()
            .split_once("://")
            .unwrap()
            .1
            .split_once('#')
            .unwrap()
            .0;
        let mut main = viewer_protocol(&direct, TcpStream::connect(addr).unwrap(), true);
        let live = json!({"op":"live","token":direct.hub.token,"base":null});
        let frame = exchange(&mut main, live.clone());
        assert!(frame.get("displayGeneration").is_none());
        let key = frame["inputLane"].as_str().unwrap();
        assert_eq!(key.len(), 64);
        assert_ne!(key, direct.hub.token);
        let event = json!({"kind":"move","x":50,"y":40});
        let req = json!({"op":"input","token":key,"base":1,"input":[event]});
        for (field, value) in [
            ("base", json!(0)),
            ("token", json!(direct.hub.token)),
            ("input", json!([{"kind":"clipRead"}])),
            ("input", json!([{"kind":"move","x":100,"y":40}])),
        ] {
            let mut invalid = req.clone();
            invalid[field] = value;
            assert_eq!(exchange(&mut client(&direct, addr), invalid)["ok"], false);
        }
        assert!(rx.try_recv().is_err());
        writeln!(main.get_mut(), "{live}").unwrap();
        main.get_mut().flush().unwrap();
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut input = client(&direct, addr);
        let start = Instant::now();
        for _ in 0..3 {
            assert_eq!(exchange(&mut input, req.clone())["inputOk"], true);
            assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), event);
        }
        println!(
            "3 input acknowledgements including TLS connect while frame blocked: {:?}",
            start.elapsed()
        );
        assert_eq!(
            exchange(&mut client(&direct, addr), req.clone())["error"],
            "busy"
        );
        go.send(()).unwrap();
        let next: Value = serde_json::from_slice(&line(&mut main, 4096).unwrap()).unwrap();
        assert_eq!(next["inputLane"], key);
        assert_eq!(exchange(&mut input, req.clone())["inputOk"], true);
        assert_eq!(exchange(&mut main, live.clone())["video"]["seq"], 3);
        // Third frame is still identical, even if the initial input
        // connection needed two refresh intervals to open.
        assert_eq!(exchange(&mut input, req.clone())["inputOk"], true);
        assert_eq!(exchange(&mut main, live.clone())["video"]["seq"], 4);
        assert_eq!(exchange(&mut input, req.clone())["error"], "expired_frame");
        let mut current = req.clone();
        current["base"] = json!(3);
        let mut next = client(&direct, addr);
        assert_eq!(exchange(&mut next, current.clone())["inputOk"], true);
        let revoked = exchange(&mut main, live);
        assert!(revoked.get("inputLane").is_none());
        assert!(line(&mut next, 1024).is_err());
        assert_eq!(exchange(&mut client(&direct, addr), current)["ok"], false);
        upstream.join().unwrap();
    }

    #[test]
    fn task_replaces_ai_but_not_human_and_rejects_stale_input() {
        let source = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = format!(
            "pilot://{}#{}",
            source.local_addr().unwrap(),
            "a".repeat(64)
        );
        let direct = Direct::bind_with(
            Source::parse(&endpoint).unwrap(),
            Ipv4Addr::LOCALHOST,
            None,
            Some(settings::Settings {
                auto_port: false,
                port: 0,
                fixed: None,
                startup: Value::Null,
            }),
        )
        .unwrap();
        let upstream = thread::spawn(move || {
            let mut workers = vec![];
            for _ in 0..6 {
                let socket = source.accept().unwrap().0;
                workers.push(thread::spawn(move || {
                    let mut r = BufReader::new(socket);
                    let mut seq = 0;
                    while let Ok(bytes) = line(&mut r, 1024) {
                        let req: Value = serde_json::from_slice(&bytes).unwrap();
                        assert!(req.get("input").is_none(), "stale input reached host");
                        seq += 1;
                        let response = json!({"ok":true,"desktop":true,"control":true,"instant":true,
                            "video":{"kind":"full","size":[100,80],"seq":seq}});
                        writeln!(r.get_mut(),"{response}").unwrap();
                    }
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        let addr = direct
            .uri()
            .strip_prefix("pilot+tls://")
            .unwrap()
            .split_once('#')
            .unwrap()
            .0;
        let live = json!({"op":"live","base":null,"token":direct.hub.token});
        let enter = |role: &str, expected: bool| {
            let mut peer = client(&direct, addr);
            let mut req = live.clone();
            if !role.is_empty() {
                req["desktopSeat"] = json!(role);
            }
            let msg = exchange(&mut peer, req);
            assert_eq!(msg["control"] == true, expected, "{role} {msg}");
            peer
        };
        let observer = enter("observe", false);
        let mut first = enter("task", true);
        let mut second = enter("task", true);
        let resumed = enter("resume", false);
        assert_eq!(exchange(&mut second, live.clone())["control"], true);
        let mut stale = live.clone();
        stale["base"] = json!(1);
        stale["input"] = json!([{"kind":"move","x":3,"y":4}]);
        assert_eq!(exchange(&mut first, stale)["error"], "read_only");
        drop(first);
        drop(observer);
        let until = Instant::now() + Duration::from_secs(2);
        while direct.access_info(u32::MAX).unwrap()["viewers"]
            .as_u64()
            .unwrap()
            > 2
        {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        let human = enter("", true);
        let mut blocked = enter("task", false);
        assert_eq!(exchange(&mut second, live.clone())["controlBusy"], true);
        drop(human);
        assert_ne!(exchange(&mut blocked, live)["control"], true);
        drop((resumed, second, blocked, direct));
        upstream.join().unwrap();
    }

    #[test]
    fn configured_four_streams_handoff_and_rejoin() {
        let source = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = format!(
            "pilot://{}#{}",
            source.local_addr().unwrap(),
            "a".repeat(64)
        );
        let direct = Direct::bind_with(
            Source::parse(&endpoint).unwrap(),
            Ipv4Addr::LOCALHOST,
            None,
            Some(settings::Settings {
                auto_port: false,
                port: 0,
                fixed: None,
                startup: Value::Null,
            }),
        )
        .unwrap();
        let upstream = thread::spawn(move || {
            let mut workers = vec![];
            for slot in 0..5 {
                let socket = source.accept().unwrap().0;
                workers.push(thread::spawn(move||{
                    let mut r=BufReader::new(socket);
                    let mut seq=0;
                    while let Ok(bytes)=line(&mut r,1024){
                        let req:Value=serde_json::from_slice(&bytes).unwrap();
                        if seq==0{
                            assert_eq!(req["base"],Value::Null);
                            assert_eq!(req["nativeController"]==true,cfg!(target_os="macos") && slot==0);
                        }
                        seq+=1;
                        let response=json!({"ok":true,"copyOut":true,"copied":match seq {4=>"pilot+tls://example",5=>"https://example/#web=test",_=>"中文🙂"},"desktop":true,"control":true,"instant":true,"video":{"kind":"full","size":[100,80],"seq":seq}});
                        writeln!(r.get_mut(),"{response}").unwrap();
                    }
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        let addr = direct
            .uri()
            .strip_prefix("pilot+tls://")
            .unwrap()
            .split_once('#')
            .unwrap()
            .0;
        let live = json!({"op":"live","base":null,"token":direct.hub.token});
        let mut peers = Vec::new();
        let count = || {
            direct.access_info(u32::MAX).unwrap()["viewers"]
                .as_u64()
                .unwrap()
        };
        for i in 0..4 {
            let mut peer = client(&direct, addr);
            let msg = exchange(&mut peer, live.clone());
            assert_eq!(msg["video"]["seq"], 1);
            assert_eq!(msg["control"] == true, i == 0);
            assert_eq!(msg["controlBusy"] == true, i != 0);
            assert_eq!(msg["copyOut"] == true, i == 0);
            assert!(msg["copied"].is_null());
            peers.push(peer);
        }
        assert_eq!(count(), 4);
        assert_eq!(
            exchange(&mut client(&direct, addr), live.clone())["error"],
            "busy"
        );
        direct.audio_sink().push(&[1, 2]);
        for peer in &mut peers {
            assert_eq!(exchange(peer, live.clone())["audio"], "AQI=");
        }
        let mut watch = live.clone();
        watch["follow"] = json!(true);
        watch["base"] = json!(2);
        for (base, text) in [
            (2, "中文🙂"),
            (3, "pilot+tls://example"),
            (4, "https://example/#web=test"),
        ] {
            watch["base"] = json!(base);
            assert_eq!(exchange(&mut peers[0], watch.clone())["copied"], text);
        }
        drop(peers.remove(0));
        let until = Instant::now() + Duration::from_secs(2);
        while count() != 3 {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        let promoted = exchange(&mut peers[0], live.clone());
        assert_eq!(promoted["control"], true);
        assert!(promoted.get("controlBusy").is_none());
        let mut next = client(&direct, addr);
        let new = exchange(&mut next, live.clone());
        assert_eq!(new["video"]["seq"], 1);
        assert!(new["control"].is_null());
        let mut input = live;
        input["input"] = json!([{"kind":"move","x":3,"y":4}]);
        input["base"] = json!(1);
        assert_eq!(exchange(&mut next, input)["error"], "read_only");
        drop(direct);
        upstream.join().unwrap();
    }

    #[test]
    fn auto_port_uses_one_available_listener_on_the_requested_ip() {
        let ip = Ipv4Addr::LOCALHOST;
        let original = listen_at(ip, 0, false).unwrap();
        let port = original.local_addr().unwrap().port();
        assert!(matches!(
            listen_at(ip, port, false).unwrap_err(),
            "port_in_use" | "port_denied"
        ));
        let next = listen_at(ip, port, true).unwrap();
        assert_eq!(next.local_addr().unwrap().ip(), ip);
        assert_ne!(next.local_addr().unwrap().port(), port);
        drop(original);
        assert_eq!(
            listen_at(ip, port, true)
                .unwrap()
                .local_addr()
                .unwrap()
                .port(),
            port
        );
        assert_eq!(
            bind_error(&io::Error::from(io::ErrorKind::PermissionDenied)),
            "port_denied"
        );
    }

    #[test]
    fn parallel_invitation_is_independent_of_existing_listener() {
        let ip = Ipv4Addr::LOCALHOST;
        let endpoint = format!("pilot://127.0.0.1:1234#{}", "e".repeat(64));
        let source = || Source::parse(&endpoint).unwrap();
        let permanent = "test-only-fixed-password";
        let first = Direct::bind_with(
            source(),
            ip,
            None,
            Some(settings::Settings {
                port: 0,
                auto_port: false,
                startup: Value::Null,
                fixed: Some(settings::Verifier::new(permanent).unwrap()),
            }),
        )
        .unwrap();
        let info = first.access_info(u32::MAX).unwrap();
        let live = || {
            exchange(
                &mut client(&first, info["address"].as_str().unwrap()),
                json!({"op":"login","password":permanent}),
            )
        };
        assert_eq!(live()["ok"], true);
        let second = Direct::bind_invitation(source(), ip, first.bound_port).unwrap();
        let next = second.access_info(0).unwrap();
        assert_ne!(first.bound_port, second.bound_port);
        assert_ne!(info["fingerprint"], next["fingerprint"]);
        assert_eq!(next["fixed"], false);
        let login = |password: &Value| {
            exchange(
                &mut client(&second, next["address"].as_str().unwrap()),
                json!({"op":"login","password":password}),
            )
        };
        assert_eq!(login(&json!(permanent))["error"], "unauthorized");
        assert_eq!(login(&next["password"])["ok"], true);
        assert_eq!(live()["ok"], true);
        drop(second);
        assert_eq!(live()["ok"], true);
    }

    #[test]
    fn configured_listener_and_both_credentials() {
        let endpoint = format!("pilot://127.0.0.1:1234#{}", "e".repeat(64));
        let source = || Source::parse(&endpoint).unwrap();
        let reserved = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = reserved.local_addr().unwrap().port();
        let settings = settings::Settings {
            auto_port: false,
            startup: Value::Null,
            port,
            fixed: None,
        };
        assert_eq!(
            Direct::bind_with(source(), Ipv4Addr::LOCALHOST, None, Some(settings)).err(),
            Some("port_in_use")
        );
        let secret = "Mixed Case 42 汉字";
        let fixed = Some(settings::Verifier::new(secret).unwrap());
        drop(reserved);
        let direct = Direct::bind_with(
            source(),
            Ipv4Addr::LOCALHOST,
            None,
            Some(settings::Settings {
                auto_port: false,
                startup: Value::Null,
                port,
                fixed,
            }),
        )
        .unwrap();
        let address = format!("127.0.0.1:{port}");
        let login = |password: &str| {
            exchange(
                &mut client(&direct, &address),
                json!({"op":"login","password":password}),
            )
        };
        let status = || direct.access_info(u32::MAX).unwrap();
        let info = direct.access_info(0).unwrap();
        assert_eq!(info["address"], address);
        assert_eq!(status()["fixed"], true);
        assert!(status()["password"].is_null());
        assert_eq!(login(&secret.to_lowercase())["error"], "unauthorized");
        assert_eq!(login(secret)["ok"], true);
        let file = std::env::temp_dir().join(format!("pilot-{}.json", getrandom::u64().unwrap()));
        let save = |password: Value, auto: Value| {
            settings::command_at(
                &json!({"op":"save","port":port,"password":password,"startup":auto}),
                &file,
                Some(&direct.hub),
            )
        };
        let auto = json!({"ip":"192.168.1.7","control":true,"relay":false});
        settings::command_at(&json!({"op":"save","port":port}), &file, None).unwrap();
        assert!(save(Value::Null, auto.clone()).is_err());
        let new = "Rotated password 123";
        assert_eq!(save(json!(new), auto.clone()).unwrap()["startup"], auto);
        assert_eq!(
            settings::command_at(&json!({"op":"read"}), &file, None).unwrap()["startup"],
            auto
        );
        assert_eq!(login(secret)["error"], "unauthorized");
        assert_eq!(login(new)["ok"], true);
        assert!(save(json!("short"), Value::Null).is_err());
        assert_eq!(login(new)["ok"], true);
        assert_eq!(save(Value::Null, Value::Null).unwrap()["fixed"], false);
        assert_eq!(login(new)["error"], "unauthorized");
        save(json!(secret), Value::Null).unwrap();
        std::fs::remove_file(file).unwrap();
        let otp = info["password"].as_str().unwrap();
        let grouped = format!("{} {} {}", &otp[..4], &otp[4..8], &otp[8..]);
        assert_eq!(login(&grouped)["ok"], true);
        assert_eq!(status()["remaining"], 0);
        assert_eq!(login(otp)["error"], "unauthorized");
        assert_eq!(login(secret)["ok"], true);
        for _ in 0..5 {
            assert_eq!(login("not valid")["error"], "unauthorized");
        }
        let fresh = direct.access(0).unwrap();
        assert_eq!(login(&fresh)["error"], "rate_limited");
        assert_eq!(login(secret)["error"], "rate_limited");
    }

    #[test]
    fn passwords_are_optional_single_use_and_limited() {
        let endpoint = format!("pilot://127.0.0.1:1234#{}", "e".repeat(64));
        let direct =
            Direct::start_on(Source::parse(&endpoint).unwrap(), Ipv4Addr::LOCALHOST).unwrap();
        assert!(direct.access(7).is_err());
        let (addr, fragment) = direct
            .uri()
            .strip_prefix("pilot+tls://")
            .unwrap()
            .split_once('#')
            .unwrap();
        let login = |password: &str| {
            exchange(
                &mut client(&direct, addr),
                json!({"op":"login","password":password}),
            )
        };
        assert_eq!(login("incorrect")["error"], "unauthorized");
        let first = direct.access(0).unwrap();
        let next = direct.access(0).unwrap();
        assert_eq!(first.len(), 12);
        assert_eq!(login(&first)["error"], "unauthorized");
        for _ in 0..4 {
            assert_eq!(login("NOTVALID")["error"], "unauthorized");
        }
        assert_eq!(login(&next)["error"], "rate_limited");
        let info = direct.access_info(0).unwrap();
        let (pin, token) = fragment.split_once('.').unwrap();
        assert_eq!(info["address"], addr);
        assert_eq!(info["fingerprint"], pin);
        let pass = info["password"].as_str().unwrap();
        let reply = login(pass);
        assert!(reply["ok"] == true && reply["token"] == token);
        assert_eq!(login(pass)["error"], "unauthorized");
        let ai = Direct::bind(
            Source::parse(&endpoint).unwrap(),
            Ipv4Addr::LOCALHOST,
            Some(ai::Invitation::new(false)),
        )
        .unwrap();
        assert_eq!(ai.access(0), Err("not_sharing"));
    }

    #[test]
    fn relay_reregisters_after_probe_and_closes_on_stop() {
        let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        relay.set_nonblocking(true).unwrap();
        let endpoint = format!("pilot://127.0.0.1:1234#{}", "e".repeat(64));
        let direct =
            Direct::start_on(Source::parse(&endpoint).unwrap(), Ipv4Addr::LOCALHOST).unwrap();
        direct.hub.access.lock().unwrap().fixture = Some(relay.local_addr().unwrap());
        let code = direct.access(123456789).unwrap();
        assert_eq!(direct.access(987654321), Err("id_changed"));
        let register = || {
            let start = Instant::now();
            let mut socket = loop {
                if let Ok((s, _)) = relay.accept() {
                    break s;
                }
                assert!(start.elapsed() < Duration::from_secs(4));
                thread::sleep(Duration::from_millis(10));
            };
            // macOS inherits O_NONBLOCK from the fixture listener.
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut head = [0; access::UPGRADE.len()];
            socket.read_exact(&mut head).unwrap();
            assert_eq!(head, access::UPGRADE);
            socket.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: desktop-pilot\r\n\r\n").unwrap();
            let mut line = [0; 19];
            socket.read_exact(&mut line).unwrap();
            assert_eq!(&line, b"DP1 HOST 123456789\n");
            socket.write_all(b"READY\n").unwrap();
            while direct.relay_status() != 2 {
                assert!(start.elapsed() < Duration::from_secs(4));
                thread::sleep(Duration::from_millis(10));
            }
            socket
        };
        let mut probe = register();
        probe.write_all(b"OK\n").unwrap();
        let mut discover = client_with_socket(&direct, probe);
        let c = discover.get_mut();
        while c.conn.is_handshaking() {
            c.conn.complete_io(&mut c.sock).unwrap();
        }
        assert_eq!(direct.relay_status(), 3);
        drop(discover);
        let mut socket = register();
        socket.write_all(b"OK\n").unwrap();
        let reply = exchange(
            &mut client_with_socket(&direct, socket),
            json!({"op":"login","password":code}),
        );
        assert!(reply["ok"] == true && reply["token"] == direct.hub.token);
        let mut last = register();
        drop(direct);
        assert_eq!(last.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn ai_scoped_tls_and_single_use_actions() {
        for writable in [false, true] {
            let source = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let local_key = "a".repeat(64);
            let endpoint = format!("pilot://{}#{local_key}", source.local_addr().unwrap());
            let upstream = thread::spawn(move || {
                let (socket, _) = source.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                let mut reader = BufReader::new(socket);
                let mut reads = 0;
                let mut writes = 0;
                while let Ok(bytes) = line(&mut reader, 512) {
                    let req: Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(req["token"], local_key);
                    let response = if req["op"] == "live" {
                        assert_eq!(req.get("control_base"), Some(&Value::Null));
                        reads += 1;
                        json!({"ok":true,"frame":"private","window":{"title":"private","pid":41,"xid":if reads<4 {22}else{24},"rect":[-20,5,100,50]},
                    "controls":[{"id":"private","name":"Verify","role":"button","enabled":true,"value":"private","automation_id":"private","rect":[-15,11,10,10],"actions":["invoke","focus"]},
                    {"role":"password text","name":"private","id":"password","rect":[0,0,1,1]}],
                    "video":{"kind":"full","seq":reads,"blocks":[],"size":[100,50],"other":"private"}})
                    } else {
                        assert!(writable);
                        assert_eq!(
                            req,
                            json!({"op":"invoke","frame":"private","id":"private","token":local_key,"value":null})
                        );
                        writes += 1;
                        json!({"ok":true,"metadata":"private"})
                    };
                    writeln!(reader.get_mut(), "{response}").unwrap();
                }
                assert_eq!(writes, usize::from(writable));
                assert_eq!(reads, 4);
            });
            let direct = Direct::bind(
                Source::parse(&endpoint).unwrap(),
                Ipv4Addr::LOCALHOST,
                Some(ai::Invitation::new(writable)),
            )
            .unwrap();
            let (addr, fragment) = direct
                .uri()
                .strip_prefix("pilot+ai://")
                .unwrap()
                .split_once('#')
                .unwrap();
            let (_, token) = fragment.split_once('.').unwrap();
            assert_eq!(
                exchange(&mut client(&direct, addr), json!({"op":"live"}))["error"],
                "unauthorized"
            );
            let mut viewer = client(&direct, addr);
            let live = json!({"op":"live","token":token});
            let first = exchange(&mut viewer, live.clone());
            assert!(!first.to_string().contains("private"));
            assert_eq!(first["controls"].as_array().unwrap().len(), 1);
            assert_eq!(first["controls"][0]["rect"], json!([5, 6, 10, 10]));
            assert_eq!(
                first["controls"][0]["actions"],
                if writable {
                    json!(["invoke"])
                } else {
                    json!([])
                }
            );
            let invoke =
                |v: &Value| json!({"op":"invoke","token":token,"id":"c0","frame":v["frame"]});
            let second = exchange(&mut viewer, live.clone());
            assert_ne!(first["frame"], second["frame"]);
            assert_eq!(
                exchange(&mut viewer, invoke(&first))["error"],
                if writable {
                    "expired_frame"
                } else {
                    "read_only"
                }
            );
            let third = exchange(&mut viewer, live.clone());
            assert_eq!(exchange(&mut viewer, invoke(&third))["ok"], writable);
            assert_eq!(exchange(&mut viewer, invoke(&third))["ok"], false);
            assert_eq!(exchange(&mut viewer, live)["error"], "window_changed");
            assert!(!direct.active());
            drop(viewer);
            upstream.join().unwrap();
        }
    }

    #[test]
    fn tls_auth_exclusive_read_only_and_drop() {
        let source = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let local_key = "a".repeat(64);
        let endpoint = format!("pilot://{}#{local_key}", source.local_addr().unwrap());
        let upstream = thread::spawn(move || {
            let (socket, _) = source.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            for base in [Value::Null, json!(1)] {
                let req: Value = serde_json::from_slice(&line(&mut reader, 512).unwrap()).unwrap();
                assert_eq!(
                    req,
                    expected_live(json!({"op":"live","base":base,"token":local_key}))
                );
                let response = json!({"ok":true,"frame":"private","window":{"title":"private","pid":41,"xid":22},
                    "controls":[{"id":"private"}],"control_delta":{"sensitive":"private"},
                    "video":{"kind":"full","seq":1,"blocks":[],"size":[100,50],"other":"private"}});
                writeln!(reader.get_mut(), "{response}").unwrap();
            }
            assert_eq!(reader.read(&mut [0]).unwrap(), 0);
        });
        // Loopback only, bypassing the public interface selector for this fixture.
        let direct =
            Direct::start_on(Source::parse(&endpoint).unwrap(), Ipv4Addr::LOCALHOST).unwrap();
        let (addr, fragment) = direct
            .uri()
            .strip_prefix("pilot+tls://")
            .unwrap()
            .split_once('#')
            .unwrap();
        let (fingerprint, token) = fragment.split_once('.').unwrap();
        assert_eq!(fingerprint, format!("{:x}", Sha256::digest(&direct.cert)));
        assert_eq!(token.len(), 64);
        let _stalled = TcpStream::connect(addr).unwrap();
        let req = json!({"op":"live","base":null,"token":token});
        assert_eq!(
            exchange(
                &mut client(&direct, addr),
                json!({"op":"live","token":"wrong","base":null})
            )["error"],
            "unauthorized"
        );
        for op in ["invoke", "set_text", "list_windows", "select_window"] {
            assert_eq!(
                exchange(
                    &mut client(&direct, addr),
                    json!({"op":op,"token":token,"base":null})
                )["error"],
                "bad_request"
            );
        }
        let mut viewer = client(&direct, addr);
        let reply = exchange(&mut viewer, req.clone());
        assert_eq!(reply["controls"], json!([null]));
        assert_eq!(
            reply["window"],
            json!({"title":"DesktopPilot","rect":[0,0,100,50],"xid":0})
        );
        assert!(!reply.to_string().contains("private"));
        assert_eq!(exchange(&mut client(&direct, addr), req)["error"], "busy");
        assert_eq!(
            exchange(&mut viewer, json!({"op":"live","token":token,"base":1}))["ok"],
            true
        );
        let start = Instant::now();
        drop(direct);
        assert!(start.elapsed() < Duration::from_millis(250));
        upstream.join().unwrap();
        assert!(line(&mut viewer, 512).is_err());
    }

    #[test]
    fn browser_origin_auth_viewer_lock_and_revoke() {
        use tungstenite::{Message, client::IntoClientRequest};
        let source = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = format!(
            "pilot://{}#{}",
            source.local_addr().unwrap(),
            "a".repeat(64)
        );
        let direct =
            Direct::start_on(Source::parse(&endpoint).unwrap(), Ipv4Addr::LOCALHOST).unwrap();
        let (addr, fragment) = direct
            .uri()
            .strip_prefix("pilot+tls://")
            .unwrap()
            .split_once('#')
            .unwrap();
        let (_, token) = fragment.split_once('.').unwrap();
        let open = |origin: &str| {
            let mut request = format!("wss://{addr}/live").into_client_request().unwrap();
            request
                .headers_mut()
                .insert("origin", origin.parse().unwrap());
            tungstenite::client(request, client(&direct, addr).into_inner()).map_err(Box::new)
        };
        assert!(open("https://other.invalid").is_err());
        let connect = || open(&format!("https://{addr}")).unwrap().0;
        let mut bad = connect();
        bad.send(Message::text(r#"{"op":"live","token":"bad","base":null}"#))
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bad.read().unwrap().into_data()).unwrap()["error"],
            "unauthorized"
        );
        let upstream = thread::spawn(move || {
            let (socket, _) = source.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            let req: Value = serde_json::from_slice(&line(&mut reader, 512).unwrap()).unwrap();
            assert_eq!(req["token"], "a".repeat(64));
            let reply = json!({"ok":true,"desktop":true,"frame":"private","controls":[],"video":{"kind":"full","size":[100,80],"seq":1}});
            writeln!(reader.get_mut(), "{reply}").unwrap();
            assert_eq!(reader.read(&mut [0]).unwrap(), 0);
        });
        let mut ws = connect();
        let req = json!({"op":"live","base":null,"token":token});
        ws.send(Message::text(req.to_string())).unwrap();
        let reply: Value = serde_json::from_slice(&ws.read().unwrap().into_data()).unwrap();
        assert_eq!(reply["desktop"], true);
        assert!(reply.get("frame").is_none());
        assert_eq!(exchange(&mut client(&direct, addr), req)["error"], "busy");
        drop(direct);
        assert!(ws.read().is_err());
        upstream.join().unwrap();
    }

    #[test]
    fn auto_copy_only_after_opt_in_and_never_to_capture() {
        struct Fake(Mutex<(u32, &'static str)>);
        impl CopySource for Fake {
            fn sequence(&self) -> Option<u32> {
                Some(self.0.lock().unwrap().0)
            }
            fn read_copy(&self) -> Result<String, &'static str> {
                Ok(self.0.lock().unwrap().1.into())
            }
        }
        let source = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = format!(
            "pilot://{}#{}",
            source.local_addr().unwrap(),
            "a".repeat(64)
        );
        let upstream = thread::spawn(move || {
            let (socket, _) = source.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            for seq in 1..=14 {
                let req: Value = serde_json::from_slice(&line(&mut reader, 1024).unwrap()).unwrap();
                assert!(req.get("follow").is_none());
                let reply = json!({"ok":true,"desktop":true,"control":seq<14,"video":{"kind":"same","size":[1280,800],"seq":seq}});
                writeln!(reader.get_mut(), "{reply}").unwrap();
            }
        });
        let direct =
            Direct::start_on(Source::parse(&endpoint).unwrap(), Ipv4Addr::LOCALHOST).unwrap();
        let (addr, fragment) = direct
            .uri()
            .strip_prefix("pilot+tls://")
            .unwrap()
            .split_once('#')
            .unwrap();
        let token = fragment.split_once('.').unwrap().1;
        let board = Arc::new(Fake(Mutex::new((1, "prior"))));
        direct.enable_copy_out(board.clone());
        let mut viewer = client(&direct, addr);
        let mut call = |seq: u64, follow: bool| {
            let mut req = json!({"op":"live","token":token,"base":(seq>0).then_some(seq)});
            if follow {
                req["follow"] = true.into();
            }
            let r = exchange(&mut viewer, req);
            assert!(r["clipboard"].is_null());
            assert_eq!(r["copyOut"] == true, seq != 7 && seq < 13);
            r["copied"].clone()
        };
        assert!(call(0, false).is_null());
        assert!(call(1, true).is_null());
        *board.0.lock().unwrap() = (2, "跨平台🙂");
        assert_eq!(call(2, true), "跨平台🙂");
        assert!(call(3, true).is_null());
        *board.0.lock().unwrap() = (3, "pilot+ai://example");
        assert_eq!(call(4, true), "pilot+ai://example");
        *board.0.lock().unwrap() = (4, "paused");
        assert!(call(5, false).is_null());
        assert!(call(6, true).is_null());
        direct.disable_copy_out();
        *board.0.lock().unwrap() = (5, "disabled");
        assert!(call(7, true).is_null());
        direct.enable_copy_out(board.clone());
        assert!(call(8, false).is_null());
        assert!(call(9, true).is_null());
        *board.0.lock().unwrap() = (6, "new");
        assert_eq!(call(10, true), "new");
        direct.disable_copy_out();
        *board.0.lock().unwrap() = (7, "between");
        direct.enable_copy_out(board.clone());
        assert!(call(11, true).is_null());
        *board.0.lock().unwrap() = (8, "resumed");
        assert_eq!(call(12, true), "resumed");
        *board.0.lock().unwrap() = (9, "revoked");
        assert!(call(13, true).is_null());
        upstream.join().unwrap();
    }

    #[test]
    fn clipboard_roundtrip_never_reaches_capture_or_survives_revocation() {
        #[derive(Default)]
        struct Fake(Mutex<String>);
        impl Clipboard for Fake {
            fn read(&self) -> Result<String, &'static str> {
                Ok(self.0.lock().unwrap().clone())
            }
            fn write(&self, text: &str) -> Result<(), &'static str> {
                *self.0.lock().unwrap() = text.to_owned();
                Ok(())
            }
        }
        let source = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = format!(
            "pilot://{}#{}",
            source.local_addr().unwrap(),
            "a".repeat(64)
        );
        let upstream = thread::spawn(move || {
            let (socket, _) = source.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            for seq in 1..=5 {
                let req: Value = serde_json::from_slice(&line(&mut reader, 1024).unwrap()).unwrap();
                assert!(req.get("input").is_none());
                let reply = json!({"ok":true,"desktop":true,"control":seq<5,"video":{"kind":"same","size":[1280,800],"seq":seq}});
                writeln!(reader.get_mut(), "{reply}").unwrap();
            }
        });
        let direct =
            Direct::start_on(Source::parse(&endpoint).unwrap(), Ipv4Addr::LOCALHOST).unwrap();
        let (addr, fragment) = direct
            .uri()
            .strip_prefix("pilot+tls://")
            .unwrap()
            .split_once('#')
            .unwrap();
        let token = fragment.split_once('.').unwrap().1;
        let board = Arc::new(Fake::default());
        direct.enable_clipboard(board.clone());
        let mut viewer = client(&direct, addr);
        let mut call = |base: Option<u64>, event: Option<Value>| {
            let mut req = json!({"op":"live","token":token,"base":base});
            if let Some(event) = event {
                req["input"] = json!([event]);
            }
            exchange(&mut viewer, req)
        };
        let text = "跨平台🙂\nplaintext";
        assert_eq!(call(None, None)["clipboard"], true);
        let write = call(Some(1), Some(json!({"kind":"clipWrite","text":text})));
        assert_eq!(write["inputOk"], true);
        assert!(write.get("clipText").is_none());
        let read = call(Some(2), Some(json!({"kind":"clipRead"})));
        assert_eq!(read["clipText"], text);
        assert!(call(Some(3), None).get("clipText").is_none());
        let revoked = call(
            Some(4),
            Some(json!({"kind":"clipWrite","text":"forbidden"})),
        );
        assert_eq!(revoked["inputOk"], false);
        assert_eq!(board.read().unwrap(), text);
        upstream.join().unwrap();
    }

    #[test]
    fn clipboard_does_not_accept_stale_mixed_or_unadvertised_commands() {
        let token = "d".repeat(64);
        let secret: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let packet = json!({"control":true,"desktop":true,"clipboard":true,"clipText":"private","video":{"seq":5,"size":[400,300],"kind":"same"},"ok":true});
        let clean = sanitize(&packet).unwrap();
        assert!(clean.get("clipboard").is_none() && clean.get("clipText").is_none());
        let grant = Grant::advertised(&packet).unwrap();
        let ordinary = Grant::advertised(&clean).unwrap();
        let read = json!({"kind":"clipRead"});
        let request = |base: u64, input: Value| {
            serde_json::to_vec(&json!({"op":"live","token":token,"base":base,"input":input}))
                .unwrap()
        };
        let single = request(5, json!([read]));
        assert!(authorize(&single, &secret, Some(&grant)).is_ok());
        assert_eq!(
            authorize(&single, &secret, Some(&ordinary)),
            Err("invalid_input")
        );
        assert_eq!(
            authorize(&request(4, json!([read])), &secret, Some(&grant)),
            Err("expired_frame")
        );
        for invalid in [
            json!([read, read]),
            json!([read,{"kind":"key","key":"enter"}]),
            json!([{"kind":"clipRead","text":"bad"}]),
            json!([{"kind":"clipWrite","text":""}]),
        ] {
            assert_eq!(
                authorize(&request(5, invalid), &secret, Some(&grant)),
                Err("invalid_input")
            );
        }
    }

    #[test]
    fn event_whitelist_bounds_and_expiry() {
        let token = "b".repeat(64);
        let secret: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let req = |input: Value| {
            serde_json::to_vec(&json!({"op":"live","base":5,"token":token,"input":input})).unwrap()
        };
        let mut grant = Grant {
            browser_fill: None,
            windows_apps: false,
            guided: None,
            mac_apps: false,
            modes: None,
            clipboard: false,
            copy_out: false,
            desktop: false,
            instant: false,
            paste_text: false,
            ime: false,
            win_ime: false,
            seq: 5,
            size: [620, 440],
            at: Instant::now(),
        };
        let valid = json!([{"kind":"click","x":619,"y":439,"button":"right","count":2},
            {"kind":"scroll","x":0,"y":0,"dy":-600},{"kind":"scroll","x":77,"y":3,"dy":600},
            {"kind":"key","key":"tab"},{"kind":"text","text":"你好"}]);
        let bytes = req(valid.clone());
        assert_eq!(authorize(&bytes, &secret, None), Err("read_only"));
        assert_eq!(
            authorize(&bytes, &secret, Some(&grant)),
            Ok((
                Some(5),
                Some(valid),
                audio::Mode::Pcm,
                false,
                None,
                false,
                Preview::Normal,
                None,
                Seat::Native
            ))
        );
        for event in [
            json!({"kind":"click","x":620,"y":0,"button":"left","count":1}),
            json!({"kind":"click","x":0,"y":440,"button":"left","count":1}),
            json!({"kind":"click","x":0,"y":0,"button":"middle","count":1}),
            json!({"kind":"click","x":1.5,"y":1,"button":"left","count":1}),
            json!({"kind":"click","x":1,"y":1,"button":"left","count":3}),
            json!({"kind":"scroll","x":0,"y":0,"dy":0}),
            json!({"kind":"scroll","x":0,"y":0,"dy":601}),
            json!({"kind":"key","key":"enter","modifier":"cmd"}),
            json!({"kind":"key","key":"cmd"}),
            json!({"kind":"text","text":"a\nb"}),
            json!({"kind":"text","text":"中".repeat(11)}),
            json!({"kind":"text","text":""}),
            json!({"kind":"unknown"}),
        ] {
            assert_eq!(
                authorize(
                    &req(json!([{"kind":"key","key":"up"},event])),
                    &secret,
                    Some(&grant)
                ),
                Err("invalid_input")
            );
        }
        let repeated = |n| req(Value::Array(vec![json!({"kind":"key","key":"escape"}); n]));
        assert!(authorize(&repeated(8), &secret, Some(&grant)).is_ok());
        for n in [0, 9] {
            assert_eq!(
                authorize(&repeated(n), &secret, Some(&grant)),
                Err("invalid_input")
            );
        }
        let mut oversized = bytes.clone();
        oversized.resize(MAX_REQUEST + 1, b' ');
        assert_eq!(
            authorize(&oversized, &secret, Some(&grant)),
            Err("bad_request")
        );
        grant.seq = 6;
        assert_eq!(
            authorize(&bytes, &secret, Some(&grant)),
            Err("expired_frame")
        );
        grant.seq = 5;
        grant.at -= INPUT_LIFETIME;
        assert_eq!(
            authorize(&bytes, &secret, Some(&grant)),
            Err("expired_frame")
        );
    }

    #[test]
    fn tls_control_opt_in_and_revocation() {
        let source = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let key = "c".repeat(64);
        let endpoint = format!("pilot://{}#{key}", source.local_addr().unwrap());
        let upstream = thread::spawn(move || {
            let (socket, _) = source.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            let read = |reader: &mut BufReader<TcpStream>| {
                serde_json::from_slice::<Value>(&line(reader, 512).unwrap()).unwrap()
            };
            assert_eq!(
                read(&mut reader),
                expected_live(json!({"op":"live","base":null,"token":key}))
            );
            let first = json!({"ok":true,"control":true,"inputOk":"private","video":{"kind":"full","seq":1,"size":[100,80]}});
            writeln!(reader.get_mut(), "{first}").unwrap();
            assert!(
                read(&mut reader)
                    == expected_live(
                        json!({"op":"live","base":1,"token":key,"input":[{"kind":"key","key":"enter"}]})
                    )
            );
            let second = json!({"ok":true,"control":false,"inputOk":true,"video":{"kind":"same","seq":2,"size":[100,80]}});
            writeln!(reader.get_mut(), "{second}").unwrap();
            assert_eq!(reader.read(&mut [0]).unwrap(), 0);
        });
        let direct =
            Direct::start_on(Source::parse(&endpoint).unwrap(), Ipv4Addr::LOCALHOST).unwrap();
        let (addr, fragment) = direct
            .uri()
            .strip_prefix("pilot+tls://")
            .unwrap()
            .split_once('#')
            .unwrap();
        let (_, token) = fragment.split_once('.').unwrap();
        let mut viewer = client(&direct, addr);
        let first = exchange(&mut viewer, json!({"op":"live","base":null,"token":token}));
        assert_eq!(first["control"], true);
        assert!(first.get("inputOk").is_none());
        let key =
            |n| json!({"op":"live","base":n,"token":token,"input":[{"kind":"key","key":"enter"}]});
        let second = exchange(&mut viewer, key(1));
        assert!(second.get("control").is_none());
        assert_eq!(second["inputOk"], true);
        assert_eq!(exchange(&mut viewer, key(2))["error"], "read_only");
        upstream.join().unwrap();
    }

    #[test]
    fn desktop_events_require_explicit_desktop_and_control() {
        let mut msg =
            json!({"ok":true,"control":true,"video":{"seq":4,"kind":"same","size":[100,50]}});
        let events = [
            json!({"kind":"move","x":99,"y":49}),
            json!({"kind":"drag","x":0,"y":0,"toX":99,"toY":49}),
            json!({"kind":"shortcut","key":"tab"}),
        ];
        for invalid in [Value::Null, json!(false), json!(1), json!("true")] {
            msg["desktop"] = invalid;
            let clean = sanitize(&msg).unwrap();
            assert!(clean.get("desktop").is_none());
            let grant = Grant::advertised(&clean).unwrap();
            assert!(events.iter().all(|event| !grant.accepts(event)));
        }
        msg["desktop"] = json!(true);
        let clean = sanitize(&msg).unwrap();
        assert_eq!(clean["desktop"], true);
        let grant = Grant::advertised(&clean).unwrap();
        assert!(events.iter().all(|event| grant.accepts(event)));
        for key in [
            "tab", "a", "c", "v", "x", "z", "s", "f", "w", "t", "l", "space",
        ] {
            assert!(grant.accepts(&json!({"kind":"shortcut","key":key})));
        }
        for bad in [
            json!({"kind":"move","x":100,"y":0}),
            json!({"kind":"move","x":0.0,"y":0}),
            json!({"kind":"move","x":0,"y":1,"other":true}),
            json!({"kind":"drag","x":0,"y":0,"toX":100,"toY":49}),
            json!({"kind":"drag","x":0,"y":0,"toX":99,"toY":50}),
            json!({"kind":"drag","x":0,"y":-1,"toX":0,"toY":1}),
            json!({"kind":"drag","x":0,"y":0,"toX":1.5,"toY":1}),
            json!({"kind":"shortcut","key":"q"}),
            json!({"kind":"shortcut","key":"v","modifier":"shift"}),
        ] {
            assert!(!grant.accepts(&bad));
        }
        msg["control"] = json!(false);
        let read_only = sanitize(&msg).unwrap();
        assert_eq!(read_only["desktop"], true);
        assert!(Grant::advertised(&read_only).is_none());
    }

    #[test]
    fn mac_browser_region_requires_a_single_browser_platform_and_control() {
        let mut r = json!({"ok":true,"video":{"kind":"same","size":[100,100],"seq":1},"desktop":true,
            "control":true,"macApp":"browser","focusEpoch":1,"browserRect":[2,5,90,90],"browserFill":true});
        for app in ["browser", "safari", "finder"] {
            r["macApp"] = json!(app);
            let clean = sanitize(&r).unwrap();
            assert_eq!(clean["browserRect"].is_array(), app != "finder");
            assert!(clean["browserFill"].is_null());
        }
        r["macApp"] = json!("browser");
        r["control"] = json!(false);
        assert!(sanitize(&r).unwrap()["browserRect"].is_null());
    }

    #[test]
    fn mac_apps_are_platform_specific_and_require_control() {
        let mut r = json!({"ok":true,"video":{"kind":"same","size":[100,100],"seq":1},"desktop":true,"control":true,"macApp":"textedit"});
        let clean = sanitize(&r).unwrap();
        assert_eq!(clean["macApp"], "textedit");
        let g = Grant::advertised(&clean).unwrap();
        for name in ["terminal", "textedit", "finder", "safari", "calculator"] {
            for kind in ["openApp", "focusApp"] {
                assert!(g.accepts(&json!({"kind":kind,"app":name})));
            }
        }
        assert!(g.accepts(&json!({"kind":"shortcut","key":"n"})));
        for bad in [
            json!({"kind":"openApp","app":"terminal","args":"extra"}),
            json!({"kind":"openApp","app":"powershell"}),
            json!({"kind":"runDialog"}),
            json!({"kind":"focusApp","app":"/Applications/App.app"}),
        ] {
            assert!(!g.accepts(&bad));
        }
        for (field, value) in [
            ("desktop", json!(false)),
            ("control", json!(false)),
            ("windowsApp", json!("other")),
            ("macApp", json!("private")),
        ] {
            let old = r[field].clone();
            r[field] = value;
            assert!(sanitize(&r).unwrap()["macApp"].is_null());
            r[field] = old;
        }
    }

    #[test]
    fn windows_apps_require_a_desktop_grant_and_fixed_name() {
        let mut reply = json!({"ok":true,"video":{"kind":"same","size":[100,100],"seq":1},"desktop":true,"control":true});
        let open = json!({"kind":"openApp","app":"powershell"});
        let grant = |r: &Value| Grant::advertised(&sanitize(r).unwrap()).unwrap();
        assert!(!grant(&reply).accepts(&open));
        reply["windowsApp"] = json!("other");
        assert!(grant(&reply).accepts(&open));
        assert!(grant(&reply).accepts(&json!({"kind":"focusApp","app":"browser"})));
        assert!(!grant(&reply).accepts(&json!({"kind":"openApp","app":"browser"})));
        assert!(
            !grant(&reply).accepts(&json!({"kind":"openApp","app":"powershell","args":"extra"}))
        );
        assert!(!grant(&reply).accepts(&json!({"kind":"openApp","app":"unlisted"})));
        reply["desktop"] = json!(false);
        assert!(!grant(&reply).accepts(&open));
    }

    #[test]
    fn browser_field_grants_require_explicit_host_support_and_in_bounds_value() {
        let msg = json!({"ok":true,"video":{"kind":"same","size":[100,100],"seq":1},"desktop":true,"control":true,"windowsApp":"browser","focusEpoch":4,"browserRect":[10,20,40,50],"browserFill":true});
        let grant = |r: &Value| Grant::advertised(&sanitize(r).unwrap()).unwrap();
        let event = json!({"kind":"fillField","x":10,"y":69,"value":"Test"});
        assert!(grant(&msg).accepts(&event));
        for key in [
            "browserFill",
            "browserRect",
            "focusEpoch",
            "desktop",
            "windowsApp",
        ] {
            let mut other = msg.clone();
            other.as_object_mut().unwrap().remove(key);
            assert!(!grant(&other).accepts(&event));
        }
        for (k, v) in [
            ("x", json!(9)),
            ("x", json!(50)),
            ("y", json!(70)),
            ("value", json!("")),
            ("value", json!("two\nlines")),
            ("value", json!("z".repeat(257))),
            ("extra", json!(true)),
        ] {
            let mut bad = event.clone();
            bad[k] = v;
            assert!(!grant(&msg).accepts(&bad));
        }
    }

    #[test]
    fn keyboard_bounds_are_private_and_clipped() {
        let mut r = json!({"ok":true,"video":{"kind":"same","size":[320,240]},"control":true,
            "desktop":true,"focusEpoch":2,"focusRect":[1,2,319,238]});
        assert_eq!(sanitize(&r).unwrap()["focusRect"], r["focusRect"]);
        for key in ["desktop", "control", "focusEpoch"] {
            let mut test = r.clone();
            test.as_object_mut().unwrap().remove(key);
            assert!(sanitize(&test).unwrap().get("focusRect").is_none());
        }
        for bad in [
            [1, 2, 320, 238],
            [1, 2, 319, 239],
            [0, 0, 0, 20],
            [-1, 0, 10, 10],
        ] {
            r["focusRect"] = json!(bad);
            assert!(sanitize(&r).unwrap().get("focusRect").is_none());
        }
    }

    #[test]
    fn focus_epoch_only_for_controlled_desktops() {
        let reply = json!({"ok":true,"video":{"kind":"same"},"control":true,
            "desktop":true,"focusEpoch":12});
        assert_eq!(sanitize(&reply).unwrap()["focusEpoch"], 12);
        for (key, value) in [
            ("desktop", json!(false)),
            ("control", json!(false)),
            ("preview", json!(true)),
            ("focusEpoch", json!("private")),
        ] {
            let mut test = reply.clone();
            test[key] = value;
            assert!(sanitize(&test).unwrap().get("focusEpoch").is_none());
        }
    }

    #[test]
    fn cursor_is_bounded_and_only_for_controlled_desktops() {
        let mut reply = json!({"ok":true,"video":{"kind":"same"},"control":true,
            "desktop":true,"cursor":[1,1,0,0,"AAAA/w=="]});
        assert_eq!(sanitize(&reply).unwrap()["cursor"], reply["cursor"]);
        for key in ["control", "desktop"] {
            reply[key] = json!(false);
            assert!(sanitize(&reply).unwrap().get("cursor").is_none());
            reply[key] = json!(true);
        }
        assert!(cursor_valid(&json!([])));
        for invalid in [
            json!([1, 1, 0, 0, "AA=="]),
            json!([1, 1, 1, 0, "AAAA/w=="]),
            json!([1, 1, 0, 0, "!!!!!!!!"]),
            json!([97, 1, 0, 0, ""]),
            json!({"x":7}),
        ] {
            assert!(!cursor_valid(&invalid));
        }
    }

    #[test]
    fn paste_requires_explicit_capability_and_safe_text() {
        let mut msg = json!({"control":true,"desktop":true,"pasteText":true,"video":{"seq":1,"size":[600,400]}});
        let event = json!({"kind":"pasteText","text":"中文\n🙂"});
        let grant = Grant::advertised(&msg).unwrap();
        assert!(grant.accepts(&event));
        assert!(grant.accepts(&json!({"kind":"pasteText","text":"pilot+tls://private"})));
        assert!(grant.accepts(&json!({"kind":"pasteText","text":"a".repeat(MAX_CLIPBOARD_BYTES)})));
        for text in ["", &"a".repeat(MAX_CLIPBOARD_BYTES + 1)] {
            assert!(!grant.accepts(&json!({"kind":"pasteText","text":text})));
        }
        for key in ["desktop", "pasteText", "control"] {
            msg[key] = json!(false);
            assert!(!Grant::advertised(&msg).is_some_and(|g| g.accepts(&event)));
            msg[key] = json!(true);
        }
    }

    #[test]
    fn physical_input_requires_desktop_control_and_ime() {
        let full = json!({"desktop":true,"control":true,"ime":true,"ok":true,
            "video":{"seq":7,"kind":"same","size":[100,50]}});
        let physical = json!({"kind":"physical","usage":17,"shift":false});
        let switch = json!({"kind":"switchIme"});
        let grant = Grant::advertised(&sanitize(&full).unwrap()).unwrap();
        assert!(grant.accepts(&physical) && grant.accepts(&switch));
        let toggle = json!({"kind":"toggleIme"});
        assert!(!grant.accepts(&toggle));
        let mut win = full.clone();
        win["winIme"] = json!(true);
        let windows = Grant::advertised(&sanitize(&win).unwrap()).unwrap();
        assert!(windows.accepts(&toggle));
        assert!(!windows.accepts(&json!({"kind":"toggleIme","extra":true})));
        for key in ["control", "desktop", "ime"] {
            let mut denied = win.clone();
            denied[key] = json!(false);
            let clean = sanitize(&denied).unwrap();
            assert!(clean.get("winIme").is_none());
        }
        for field in ["desktop", "control", "ime"] {
            let mut m = full.clone();
            m[field] = json!(false);
            let clean = sanitize(&m).unwrap();
            assert!(clean.get("ime").is_none());
            assert!(
                !Grant::advertised(&clean)
                    .is_some_and(|g| g.accepts(&physical) || g.accepts(&switch))
            );
        }
        for bad in [
            json!({"kind":"physical","usage":224,"shift":false}),
            json!({"kind":"physical","usage":17,"shift":1}),
            json!({"kind":"switchIme","source":"abc"}),
        ] {
            assert!(!grant.accepts(&bad));
        }
    }

    #[test]
    fn resolution_requires_current_grant_and_advertised_pair() {
        let packet = json!({"desktop":true,"control":true,"ok":true,
            "video":{"kind":"full","size":[3840,2160],"seq":4},
            "displayModes":{"modes":[[1920,1080],[1280,720]],"current":[1920,1080],"original":[1920,1080],"private":"ignored","output":"headless"}});
        let clean = sanitize(&packet).unwrap();
        assert!(clean["displayModes"].get("private").is_none());
        assert_eq!(clean["displayModes"]["output"], "headless");
        let permit = Grant::advertised(&clean).unwrap();
        let event = json!({"kind":"resolution","width":1280,"height":720});
        assert!(permit.accepts(&event));
        assert!(permit.accepts(&json!({"kind":"resolution","restore":true})));
        assert!(!permit.accepts(&json!({"kind":"resolution","width":1920,"height":720})));
        let token = "b".repeat(64);
        let secret: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let request = |base: u64, quality: u64, events: Value| {
            serde_json::to_vec(
                &json!({"op":"live","token":token,"base":base,"quality":quality,"input":events}),
            )
            .unwrap()
        };
        assert!(authorize(&request(4, 2160, json!([event])), &secret, Some(&permit)).is_ok());
        assert_eq!(
            authorize(&request(3, 720, json!([event])), &secret, Some(&permit)),
            Err("expired_frame")
        );
        assert_eq!(
            authorize(&request(4, 900, json!([event])), &secret, Some(&permit)),
            Err("bad_request")
        );
        assert_eq!(
            authorize(
                &request(4, 720, json!([event, event])),
                &secret,
                Some(&permit)
            ),
            Err("invalid_input")
        );
        assert_eq!(
            authorize(&request(4, 720, json!([event])), &secret, None),
            Err("read_only")
        );
        let mut bad = packet;
        bad["displayModes"]["modes"] = json!([[0, 1]]);
        assert!(sanitize(&bad).unwrap().get("displayModes").is_none());
    }

    #[test]
    fn instant_pointer_events_require_all_three_grants() {
        let full = json!({"desktop":true,"control":true,"instant":true,"ok":true,
            "video":{"seq":7,"kind":"same","size":[100,50]}});
        let clean = sanitize(&full).unwrap();
        assert_eq!(clean["instant"], true);
        let grant = Grant::advertised(&clean).unwrap();
        for kind in ["second", "down", "dragMove", "up"] {
            let valid = json!({"kind":kind,"x":99,"y":49});
            assert!(grant.accepts(&valid));
            for bad in [
                json!({"kind":kind,"x":100,"y":0}),
                json!({"kind":kind,"x":0,"y":50}),
                json!({"kind":kind,"x":-1,"y":0}),
                json!({"kind":kind,"x":0,"y":0.5}),
                json!({"kind":kind,"x":0,"y":0,"extra":true}),
                json!({"kind":kind,"x":0}),
            ] {
                assert!(!grant.accepts(&bad));
            }
            for field in ["desktop", "control", "instant"] {
                for invalid in [Value::Null, json!(false), json!("true"), json!(1)] {
                    let mut msg = full.clone();
                    msg[field] = invalid;
                    let clean = sanitize(&msg).unwrap();
                    assert!(clean.get("instant").is_none());
                    assert!(!Grant::advertised(&clean).is_some_and(|g| g.accepts(&valid)));
                }
            }
        }
        let mut preview = full;
        preview["preview"] = json!(true);
        assert!(sanitize(&preview).unwrap().get("instant").is_none());
    }
}
