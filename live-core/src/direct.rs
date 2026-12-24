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

enum Source {
    Tcp(SocketAddrV4, String),
    #[cfg(unix)]
    Unix(String),
}

trait Channel: Read + Write + Send {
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
#[derive(Default)]
struct Viewers(Vec<Weak<Peer>>);
impl Viewers {
    fn prune(&mut self) {
        self.0.retain(|p| p.strong_count() != 0);
    }
    fn admit(&mut self, peer: &Arc<Peer>) -> bool {
        self.prune();
        if self.0.len() >= MAX_VIEWERS {
            return false;
        }
        self.0.push(Arc::downgrade(peer));
        true
    }
    fn controls(&mut self, peer: &Arc<Peer>) -> bool {
        self.prune();
        self.0
            .first()
            .is_some_and(|p| std::ptr::eq(p.as_ptr(), Arc::as_ptr(peer)))
    }
}

struct Hub {
    lane: Mutex<input::Lane>,
    group: Option<u64>,
    viewers: Mutex<Viewers>,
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
);
fn authorize(
    bytes: &[u8],
    secret: &[u8; 32],
    grant: Option<&Grant>,
) -> Result<Authorized, &'static str> {
    if bytes.strip_suffix(b"\n").unwrap_or(bytes).len() > MAX_REQUEST {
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
    let preview = match req.get("preview") {
        None => Preview::Normal,
        Some(v) if v == "compact" => Preview::Compact,
        Some(v) if v == "avc" => Preview::Avc,
        _ => return Err("bad_request"),
    };
    let burst = req["op"] == "burst";
    if (req["op"] != "live" && !burst)
        || ((burst || preview != Preview::Normal) && (input.is_some() || !req["base"].is_u64()))
        || req.as_object().is_none_or(|map| {
            map.len()
                != 3 + usize::from(follow.is_some())
                    + usize::from(quality.is_some())
                    + usize::from(input.is_some())
                    + usize::from(req.get("sound").is_some())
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
        if !(1..=8).contains(&events.len())
            || (events.len() != 1
                && events
                    .iter()
                    .any(|e| clipboard::is_clip(e) || e["kind"] == "resolution"))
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
    Ok((base, input.cloned(), sound, follow, quality, burst, preview))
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
        let mut source = None;
        let mut _permit = None;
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
            let pushed = continuation.is_some();
            let (base, input, sound, follow, quality, burst, preview) =
                if let Some(next) = continuation.take() {
                    next
                } else {
                    let request = reader.read()?;
                    if source.is_none()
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
                        reader.send(&json!({"ok":true,"token": self.token}))?;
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
            if quality.is_some() && (quality_base.is_none() || quality_base != base) {
                return reader.reject("bad_request");
            }
            if source.is_none() {
                if self.group.is_none() {
                    let Ok(guard) = self.viewer.try_lock() else {
                        return reader.reject("busy");
                    };
                    _permit = Some(guard);
                }
                if !self.viewers.lock().unwrap().admit(&peer) {
                    return reader.reject("busy");
                }
                audio = Some(self.audio.subscribe());
                peer.authenticated.store(true, Ordering::Release);
                reader
                    .tls()
                    .sock
                    .set_read_timeout(Some(Duration::from_secs(if self.group.is_some() {
                        15
                    } else {
                        120
                    })))?;
                source = match self.source.connect(&peer) {
                    Ok(s) => Some(s),
                    Err(_) => return reader.reject("unavailable"),
                };
            }
            if self.stopped.load(Ordering::Acquire) {
                return Ok(());
            }
            let clip = input
                .as_ref()
                .and_then(|events| events.get(0))
                .filter(|e| clipboard::is_clip(e));
            let src = source.as_mut().ok_or(io::ErrorKind::NotConnected)?;
            let mut generation = None;
            let reply = (|| -> io::Result<Value> {
                let mut req = self.source.request(base);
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
                generation = local["displayGeneration"].as_u64();
                let mut clean = sanitize(&local)?;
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
            match reply {
                Ok(mut value) => {
                    if !self.viewers.lock().unwrap().controls(&peer) {
                        for k in [
                            "control",
                            "instant",
                            "ime",
                            "winIme",
                            "pasteText",
                            "cursor",
                            "inputOk",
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
                    audio.as_ref().unwrap().attach(&mut value, sound);
                    quality_base = value
                        .get("displayModes")
                        .and_then(|_| value["video"]["seq"].as_u64());
                    let next = Grant::advertised(&value);
                    if native_lan {
                        owner.publish(&mut value, next.as_ref(), generation, pushed);
                    }
                    last_desktop = value["video"]["seq"]
                        .as_u64()
                        .filter(|_| value["desktop"] == true);
                    reader.send(&value)?;
                    grant = next;
                    if burst {
                        let Some(seq) = last_desktop else {
                            return reader.reject("unavailable");
                        };
                        // Preserve only options that the just-sent frame still offers.
                        let follow = follow && grant.as_ref().is_some_and(|g| g.copy_out);
                        let quality = quality.filter(|_| quality_base == Some(seq));
                        continuation =
                            Some((Some(seq), None, sound, follow, quality, false, preview));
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
    pub fn start_configured(endpoint: &str, bind: &str) -> Result<Self, &'static str> {
        if !addresses().iter().any(|ip| ip == bind) {
            return Err("invalid_bind");
        }
        let ip = bind.parse().map_err(|_| "invalid_bind")?;
        let mut current = settings::CURRENT.lock().map_err(|_| "share_settings")?;
        let cfg = settings::load()?;
        let source = Source::parse(endpoint)?;
        let identity = identity::open(&settings::path()?.with_file_name("host.identity"), ip)?;
        let direct = Self::bind_identity(source, ip, None, Some(cfg.clone()), identity)?;
        settings::remember(cfg, direct.bound_port)?;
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
            viewer: Mutex::new(()),
            peers: Mutex::new(Vec::new()),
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
    pub fn enable_copy_out(&self, source: Arc<dyn CopySource>) {
        let _ = self.hub.copies.set(source);
        self.set_copy_out(true);
    }
    pub fn disable_copy_out(&self) {
        self.set_copy_out(false);
    }
    fn set_copy_out(&self, enabled: bool) {
        let _ = self.hub.copy_epoch.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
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
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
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
        for (base, text) in [(2, "中文🙂"), (3, "pilot+tls://example"), (4, "https://example/#web=test")] {
            watch["base"] = json!(base);
            assert_eq!(exchange(&mut peers[0], watch.clone())["copied"], text);
        }
        drop(peers.remove(0));
        let until = Instant::now() + Duration::from_secs(2);
        while count() != 3 {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(exchange(&mut peers[0], live.clone())["control"], true);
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
                Preview::Normal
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
        for text in ["", &"a".repeat(2049)] {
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
