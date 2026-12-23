//! Separate, single-use LAN invitation for one user-selected file.
//! No viewer credentials, browsing, remote path parameters or automatic opens.
mod folder;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, c_char},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: u64 = 8 * 1024 * 1024 * 1024;
const IO: &str = "io";
const BAD: &str = "invalid";
const WAIT: Duration = Duration::from_secs(300);
const CHUNK: usize = 64 * 1024;
const PROTO: &[u8] = b"pilot-file2";
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Default)]
struct State {
    status: Value,
    destination: Option<PathBuf>,
    socket: Option<TcpStream>,
}
#[derive(Default)]
struct Transfer {
    state: Mutex<State>,
    cancelled: AtomicBool,
}
impl Transfer {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            Err("cancelled")
        } else {
            Ok(())
        }
    }
    fn cancel(&self) {
        let state = self.lock();
        self.cancelled.store(true, Ordering::Release);
        if let Some(socket) = &state.socket {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
    fn attach(&self, s: &TcpStream) -> Result<()> {
        let mut state = self.lock();
        self.check()?;
        state.socket = Some(s.try_clone().map_err(|_| IO)?);
        Ok(())
    }
    fn offer(&self, dir: PathBuf) -> Result<()> {
        let mut state = self.lock();
        if state.status["phase"] != "offer" || !dir.is_absolute() {
            return Err(BAD);
        }
        state.destination = Some(dir);
        state.status["phase"] = json!("saving");
        Ok(())
    }
    fn wait_for_approval(&self) -> Result<PathBuf> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(90) {
            self.check()?;
            if let Some(dir) = self.lock().destination.take() {
                return Ok(dir);
            }
            thread::sleep(Duration::from_millis(80));
        }
        Err("expired")
    }
    fn progress(&self, pos: u64, size: u64) {
        let mut state = self.lock();
        if state.status["phase"] != "stream" {
            state.status = json!({"phase":"stream","size":size});
        }
        state.status["done"] = json!(pos);
    }
    fn retry(&self, pos: u64, size: u64) -> Instant {
        let mut state = self.lock();
        state.socket = None;
        state.status = json!({"phase":"retry","done":pos,"size":size});
        Instant::now() + Duration::from_secs(45)
    }
    fn accept(
        &self,
        listener: &TcpListener,
        config: &Arc<ServerConfig>,
        token: &str,
        proof: &mut Option<[u8; 32]>,
        deadline: Instant,
    ) -> Result<StreamOwned<ServerConnection, TcpStream>> {
        loop {
            self.check()?;
            if Instant::now() >= deadline {
                return Err("expired");
            }
            let (socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(_) => return Err(IO),
            };
            // BSD can inherit O_NONBLOCK from the listening socket.
            socket.set_nonblocking(false).map_err(|_| IO)?;
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .map_err(|_| IO)?;
            socket
                .set_write_timeout(Some(Duration::from_secs(8)))
                .map_err(|_| IO)?;
            self.attach(&socket)?;
            let mut tls = StreamOwned::new(
                ServerConnection::new(config.clone()).map_err(|_| IO)?,
                socket,
            );
            let mut auth = [0u8; 96];
            if tls.read_exact(&mut auth).is_ok()
                && tls.conn.alpn_protocol() == Some(PROTO)
                && Sha256::digest(&auth[..64]) == Sha256::digest(token.as_bytes())
                && Instant::now() < deadline
            {
                // Lock this invitation to a fresh receiver-only secret on first use.
                let key: [u8; 32] = Sha256::digest(&auth[64..]).into();
                if *proof.get_or_insert(key) == key {
                    return Ok(tls);
                }
            }
            self.lock().socket = None;
        }
    }
    fn send(&self, ip: Ipv4Addr, path: &Path, priority: bool) -> Result<()> {
        let name = path.file_name().and_then(|s| s.to_str()).ok_or(BAD)?;
        valid_name(name)?;
        if !path.is_absolute() || !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(BAD);
        }
        let mut file = File::open(path).map_err(|_| IO)?;
        let meta = file.metadata().map_err(|_| IO)?;
        let size = meta.len();
        if !meta.is_file() || size > LIMIT {
            return Err("size");
        }
        let cert = rcgen::generate_simple_self_signed(vec![ip.to_string()]).map_err(|_| IO)?;
        let der = cert.cert.der();
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|_| IO)?
            .with_no_client_auth()
            .with_single_cert(
                vec![der.clone()],
                PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
            )
            .map_err(|_| IO)?;
        config.alpn_protocols = vec![PROTO.to_vec()];
        let config = Arc::new(config);
        let listener = TcpListener::bind((ip, 0)).map_err(|_| IO)?;
        listener.set_nonblocking(true).map_err(|_| IO)?;
        let token = format!("{}{}", crate::token()?, crate::token()?);
        let invite = format!(
            "pilot+file://{}#{}.{}",
            listener.local_addr().map_err(|_| IO)?,
            URL_SAFE_NO_PAD.encode(der),
            token
        );
        self.lock().status = json!({"phase":"waiting","invite":invite,"name":name,"size":size});
        let mut proof = None;
        let mut conn = self.accept(
            &listener,
            &config,
            &token,
            &mut proof,
            Instant::now() + WAIT,
        )?;
        self.check()?;
        self.lock().status = json!({"phase":"approval","name":name,"size":size});
        let info = json!({"name":name,"size":size}).to_string();
        conn.write_all(&(info.len() as u16).to_be_bytes())
            .map_err(|_| IO)?;
        conn.write_all(info.as_bytes()).map_err(|_| IO)?;
        conn.flush().map_err(|_| IO)?;
        conn.sock
            .set_read_timeout(Some(Duration::from_secs(95)))
            .map_err(|_| IO)?;
        expect_ack(&mut conn)?;
        let mut offset = 0;
        let mut hashed = 0;
        let mut sum = Sha256::new();
        let mut buf = vec![0; CHUNK];
        for attempt in 0..=3 {
            self.progress(offset, size);
            file.seek(SeekFrom::Start(offset)).map_err(|_| IO)?;
            let mut next = Instant::now();
            let stream = (|| {
                while offset < size {
                    self.check()?;
                    let n = (size - offset).min(CHUNK as u64) as usize;
                    file.read_exact(&mut buf[..n]).map_err(|_| "changed")?;
                    // A retry can only repeat whole chunks already hashed.
                    if offset == hashed {
                        sum.update(&buf[..n]);
                        hashed += n as u64;
                    }
                    if priority {
                        // Smooth bursts without accumulating credit over long stalls.
                        let now = Instant::now();
                        if next > now {
                            thread::sleep(next - now);
                        }
                        next = next.max(now) + Duration::from_micros(7813);
                    }
                    conn.write_all(&buf[..n]).map_err(|_| IO)?;
                    offset += n as u64;
                    self.progress(offset, size);
                }
                let now = file.metadata().map_err(|_| "changed")?;
                if now.len() != size || now.modified().ok() != meta.modified().ok() {
                    return Err("changed");
                }
                conn.write_all(&sum.clone().finalize()).map_err(|_| IO)?;
                conn.flush().map_err(|_| IO)
            })();
            if stream.is_ok() {
                conn.sock
                    .set_read_timeout(Some(Duration::from_secs(15)))
                    .map_err(|_| IO)?;
                if expect_ack(&mut conn).is_ok() {
                    return Ok(());
                }
            } else if stream != Err(IO) {
                return stream;
            }
            if attempt == 3 {
                break;
            }
            drop(conn);
            conn = self.accept(
                &listener,
                &config,
                &token,
                &mut proof,
                self.retry(offset, size),
            )?;
            let mut cursor = [0; 8];
            conn.read_exact(&mut cursor).map_err(|_| IO)?;
            offset = u64::from_be_bytes(cursor);
            if offset > hashed || (offset != size && !offset.is_multiple_of(CHUNK as u64)) {
                return Err(BAD);
            }
        }
        Err(IO)
    }
    fn receive(&self, invite: &str) -> Result<()> {
        let (addr, secret) = invite
            .strip_prefix("pilot+file://")
            .and_then(|s| s.split_once('#'))
            .ok_or(BAD)?;
        let addr = addr.parse::<SocketAddrV4>().map_err(|_| BAD)?;
        if !(addr.ip().is_private()
            || crate::direct::shared_address(*addr.ip())
            || (cfg!(test) && addr.ip().is_loopback()))
            || addr.port() == 0
        {
            return Err(BAD);
        }
        let (pin, token) = secret.split_once('.').ok_or(BAD)?;
        if pin.len() > 2048 || token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BAD);
        }
        let der = CertificateDer::from(URL_SAFE_NO_PAD.decode(pin).map_err(|_| BAD)?);
        let mut roots = RootCertStore::empty();
        roots.add(der.clone()).map_err(|_| BAD)?;
        let mut config = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|_| IO)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![PROTO.to_vec()];
        let config = Arc::new(config);
        let proof = crate::token()?;
        let connect = || {
            self.check()?;
            let s =
                TcpStream::connect_timeout(&addr.into(), Duration::from_secs(6)).map_err(|_| IO)?;
            self.attach(&s)?;
            s.set_read_timeout(Some(Duration::from_secs(10)))
                .map_err(|_| IO)?;
            s.set_write_timeout(Some(Duration::from_secs(8)))
                .map_err(|_| IO)?;
            let tls = ClientConnection::new(config.clone(), (*addr.ip()).into()).map_err(|_| IO)?;
            let mut conn = StreamOwned::new(tls, s);
            while conn.conn.is_handshaking() {
                conn.conn.complete_io(&mut conn.sock).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::InvalidData {
                        "tls"
                    } else {
                        IO
                    }
                })?;
            }
            if conn.conn.peer_certificates().and_then(|p| p.first()) != Some(&der)
                || conn.conn.alpn_protocol() != Some(PROTO)
            {
                return Err("tls");
            }
            conn.write_all(token.as_bytes()).map_err(|_| IO)?;
            conn.write_all(proof.as_bytes()).map_err(|_| IO)?;
            conn.flush().map_err(|_| IO)?;
            Ok::<_, &'static str>(conn)
        };
        let mut conn = connect()?;
        let mut header = [0; 2];
        conn.read_exact(&mut header).map_err(|_| IO)?;
        let len = u16::from_be_bytes(header) as usize;
        if len > 1024 {
            return Err(BAD);
        }
        let mut metadata = vec![0; len];
        conn.read_exact(&mut metadata).map_err(|_| IO)?;
        let info: Value = serde_json::from_slice(&metadata).map_err(|_| BAD)?;
        let size = info["size"]
            .as_u64()
            .filter(|s| *s <= LIMIT)
            .ok_or("size")?;
        let name = info["name"].as_str().ok_or(BAD)?;
        valid_name(name)?;
        self.lock().status =
            json!({"phase":"offer","name":name,"size":size,"ip":addr.ip().to_string()});
        let dir = self.wait_for_approval()?;
        let target = dir.join(name);
        if target.try_exists().map_err(|_| IO)? {
            return Err("exists");
        }
        let part = dir.join(format!(".pilot-{}.part", crate::token()?));
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(&part).map_err(|_| IO)?;
        let _cleanup = Temp(part.clone());
        let mut out = file;
        ack(&mut conn)?;
        let mut sum = Sha256::new();
        let mut offset = 0;
        let mut buf = vec![0; CHUNK];
        let mut original = [0; 32];
        for attempt in 0..=3 {
            self.progress(offset, size);
            while offset < size {
                self.check()?;
                let n = (size - offset).min(CHUNK as u64) as usize;
                if conn.read_exact(&mut buf[..n]).is_err() {
                    break;
                }
                out.write_all(&buf[..n]).map_err(|_| IO)?;
                sum.update(&buf[..n]);
                offset += n as u64;
                self.progress(offset, size);
            }
            if offset == size && conn.read_exact(&mut original).is_ok() {
                break;
            }
            if attempt == 3 {
                return Err(IO);
            }
            drop(conn);
            let deadline = self.retry(offset, size);
            conn = loop {
                self.check()?;
                if Instant::now() >= deadline {
                    return Err("expired");
                }
                match connect() {
                    Ok(mut c) if Instant::now() < deadline => {
                        if c.write_all(&offset.to_be_bytes())
                            .and_then(|_| c.flush())
                            .is_ok()
                        {
                            break c;
                        }
                    }
                    Err("tls") => return Err("tls"),
                    _ => {}
                }
                thread::sleep(Duration::from_millis(250));
            };
        }
        if original != <[u8; 32]>::from(sum.finalize()) {
            return Err("digest");
        }
        out.sync_all().map_err(|_| IO)?;
        drop(out);
        {
            let _state = self.lock();
            self.check()?;
            fs::hard_link(&part, target).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    "exists"
                } else {
                    "publish"
                }
            })?;
        }
        let _ = ack(&mut conn);
        Ok(())
    }
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn expect_ack(s: &mut impl Read) -> Result<()> {
    let mut ack = [0];
    s.read_exact(&mut ack).map_err(|_| IO)?;
    if ack != [1] {
        return Err(BAD);
    }
    Ok(())
}
fn ack(s: &mut impl Write) -> Result<()> {
    s.write_all(&[1]).and_then(|_| s.flush()).map_err(|_| IO)
}
fn valid_name(name: &str) -> Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if name.is_empty()
        || name.len() > 240
        || name.starts_with('.')
        || name.ends_with(['.', ' '])
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        || matches!(
            stem.as_str(),
            "CON" | "AUX" | "PRN" | "NUL" | "CONOUT$" | "CONIN$"
        )
        || (stem.starts_with("LPT") || stem.starts_with("COM"))
            && stem.chars().count() == 4
            && stem.ends_with(|c: char| c.is_numeric())
    {
        Err(BAD)
    } else {
        Ok(())
    }
}

static ACTIVE: Mutex<Option<Arc<Transfer>>> = Mutex::new(None);
fn command(req: &Value) -> Result<Value> {
    let mut active = ACTIVE.lock().unwrap_or_else(|p| p.into_inner());
    let string = |k: &str| req[k].as_str().map(str::to_owned).ok_or(BAD);
    match req["op"].as_str() {
        Some("addresses") => Ok(json!({"ips":crate::direct::addresses()})),
        Some("poll") => Ok(active.as_ref().ok_or(BAD)?.lock().status.clone()),
        Some("cancel") => {
            if let Some(job) = active.take() {
                job.cancel();
            }
            Ok(json!({}))
        }
        Some("save") => {
            active.as_ref().ok_or(BAD)?.offer(string("dir")?.into())?;
            Ok(json!({"phase":"saving"}))
        }
        Some("send" | "receive") => {
            if active.is_some() {
                return Err("busy");
            }
            let outgoing = if req["op"] == "send" {
                let ip = string("ip")?;
                if !crate::direct::addresses().contains(&ip) {
                    return Err(BAD);
                }
                Some((
                    ip.parse::<Ipv4Addr>().map_err(|_| BAD)?,
                    string("path")?,
                    req["priority"] == true,
                    req["folder"] == true,
                ))
            } else {
                None
            };
            let invite = if outgoing.is_none() {
                string("invite")?
            } else {
                String::new()
            };
            let job = Arc::new(Transfer::default());
            job.lock().status = json!({"phase":"connecting"});
            let worker = job.clone();
            thread::Builder::new()
                .name("pilot-file".into())
                .spawn(move || {
                    let result = match outgoing {
                        Some((ip, path, priority, true)) => {
                            folder::send(&worker, ip, Path::new(&path), priority)
                        }
                        Some((ip, path, priority, false)) => {
                            worker.send(ip, Path::new(&path), priority)
                        }
                        None => worker.receive(&invite),
                    };
                    let mut state = worker.lock();
                    state.socket = None;
                    state.status = match result {
                        Ok(()) => json!({"phase":"done"}),
                        Err(e) => json!({"phase":"error","error":e}),
                    };
                })
                .map_err(|_| IO)?;
            *active = Some(job);
            Ok(json!({"phase":"connecting"}))
        }
        _ => Err(BAD),
    }
}

// op=0 allocate request bytes, op=1 consume exactly that allocation and
// return a NUL-terminated JSON reply, op=2 release that reply.
#[unsafe(no_mangle)]
unsafe extern "C" fn dp_file(op: i32, p: *mut u8, n: usize) -> *mut u8 {
    unsafe { json_call(op, p, n, command) }
}

// Separate local settings entry point. Network peers cannot invoke either API.
#[unsafe(no_mangle)]
unsafe extern "C" fn dp_settings(op: i32, p: *mut u8, n: usize) -> *mut u8 {
    unsafe { json_call(op, p, n, crate::direct::settings::command) }
}

#[cfg(windows)]
#[unsafe(no_mangle)]
unsafe extern "C" fn dp_credentials(op: i32, p: *mut u8, n: usize) -> *mut u8 {
    unsafe { json_call(op, p, n, crate::credentials::command) }
}

// Local-only verification. The signed bytes, never an untrusted decoded
// manifest, cross the update trust boundary.
#[unsafe(no_mangle)]
unsafe extern "C" fn dp_update(op: i32, p: *mut u8, n: usize) -> *mut u8 {
    unsafe { json_call(op, p, n, crate::update::verify) }
}

unsafe fn json_call(
    op: i32,
    p: *mut u8,
    n: usize,
    dispatch: fn(&Value) -> Result<Value>,
) -> *mut u8 {
    let null = std::ptr::null_mut();
    match op {
        0 if (1..=65536).contains(&n) => Box::into_raw(vec![0u8; n].into_boxed_slice()).cast(),
        1 if !p.is_null() && (1..=65536).contains(&n) => {
            let mut bytes = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, n)) };
            let result = std::panic::catch_unwind(|| {
                serde_json::from_slice(&bytes)
                    .map_err(|_| BAD)
                    .and_then(|r| dispatch(&r))
            })
            .unwrap_or(Err(IO));
            bytes.fill(0);
            CString::new(
                result
                    .unwrap_or_else(|e| json!({"phase":"error","error":e}))
                    .to_string(),
            )
            .map_or(null, |s| s.into_raw().cast())
        }
        2 if !p.is_null() => {
            unsafe { CString::from_raw(p.cast::<c_char>()) }.into_bytes().fill(0);
            null
        }
        _ => null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wait(job: &Transfer, phase: &str) -> Value {
        let start = Instant::now();
        loop {
            let status = job.lock().status.clone();
            if status["phase"] == phase {
                return status;
            }
            assert!(start.elapsed() < Duration::from_secs(6));
            thread::sleep(Duration::from_millis(10));
        }
    }
    #[test]
    fn reject_remote_paths() {
        for s in [
            "",
            "..",
            "/tmp/a",
            "x/y",
            "d:\\x",
            "nul.txt",
            "COM1.msg",
            "a\0b",
            "x\u{202e}txt",
            "a.",
            ".profile",
            "a:b",
        ] {
            assert!(valid_name(s).is_err())
        }
    }
    #[test]
    fn folder_uses_file2_and_waits_for_confirmation() {
        let dir = std::env::temp_dir().join(crate::token().unwrap());
        let out = dir.join("out");
        let path = dir.join("目录");
        fs::create_dir_all(&out).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("hello.txt"), b"hello").unwrap();
        let sender = Arc::new(Transfer::default());
        let receiver = Arc::new(Transfer::default());
        let s = sender.clone();
        let a = thread::spawn(move || folder::send(&s, Ipv4Addr::LOCALHOST, &path, true));
        let invite = wait(&sender, "waiting")["invite"]
            .as_str()
            .unwrap()
            .to_owned();
        let r = receiver.clone();
        let b = thread::spawn(move || r.receive(&invite));
        let offer = wait(&receiver, "offer");
        assert_eq!(offer["name"], "目录.zip");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        receiver.offer(out.clone()).unwrap();
        b.join().unwrap().unwrap();
        a.join().unwrap().unwrap();
        let bytes = fs::read(out.join("目录.zip")).unwrap();
        assert_eq!(bytes.len(), offer["size"].as_u64().unwrap() as usize);
        assert!(bytes.windows(5).any(|w| w == b"hello"));
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn linked_tls_roundtrip_conflict_and_cancel() {
        let dir = std::env::temp_dir().join(crate::token().unwrap());
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let src = dir.join("中文 file.bin");
        let dst = out.join("中文 file.bin");
        let bytes = vec![0x59; 3 * CHUNK + 351];
        fs::write(&src, &bytes).unwrap();
        for mode in 0..3 {
            let sender = Arc::new(Transfer::default());
            let receiver = Arc::new(Transfer::default());
            let s = sender.clone();
            let path = src.clone();
            let a = thread::spawn(move || s.send(Ipv4Addr::LOCALHOST, &path, true));
            let invite = wait(&sender, "waiting")["invite"]
                .as_str()
                .unwrap()
                .to_owned();
            if mode == 0 {
                let (endpoint, secrets) = invite.split_once('#').unwrap();
                let (_, token) = secrets.split_once('.').unwrap();
                let other = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
                let invalid_cert = format!(
                    "{endpoint}#{}.{token}",
                    URL_SAFE_NO_PAD.encode(other.cert.der())
                );
                assert_eq!(Transfer::default().receive(&invalid_cert), Err("tls"));
                let mut invalid_token = invite.clone();
                let last = invalid_token.pop().unwrap();
                invalid_token.push(if last == '0' { '1' } else { '0' });
                assert!(Transfer::default().receive(&invalid_token).is_err());
                assert_eq!(sender.lock().status["phase"], "waiting");
            }
            let r = receiver.clone();
            let b = thread::spawn(move || {
                let res = r.receive(&invite);
                r.lock().socket = None;
                res
            });
            let offer = wait(&receiver, "offer");
            assert_eq!(offer["size"], bytes.len());
            if mode == 2 {
                receiver.cancel()
            } else {
                receiver.offer(out.clone()).unwrap()
            }
            let result = b.join().unwrap();
            let sent = a.join().unwrap();
            match mode {
                0 => {
                    result.unwrap();
                    sent.unwrap();
                    assert_eq!(fs::read(&dst).unwrap(), bytes);
                    fs::write(&dst, b"old").unwrap();
                }
                1 => assert_eq!(result, Err("exists")),
                _ => assert_eq!(result, Err("cancelled")),
            }
            assert_eq!(fs::read(&dst).unwrap(), b"old");
            assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
        }
        fs::remove_dir_all(dir).unwrap();
    }
    // Set the first and last bytes of each chunk differently, so a replay or
    // skipped chunk cannot pass the byte-for-byte comparison.
    fn interrupted_transfer(chunks: usize) {
        let dir = std::env::temp_dir().join(crate::token().unwrap());
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let src = dir.join("source.bin");
        let dst = out.join("source.bin");
        let mut buf = vec![0; CHUNK];
        let mut file = File::create(&src).unwrap();
        let mut expected = Sha256::new();
        for i in 0..chunks {
            buf[..8].copy_from_slice(&(i as u64).to_le_bytes());
            buf[CHUNK - 1] = i as u8;
            file.write_all(&buf).unwrap();
            expected.update(&buf);
        }
        drop(file);
        let sender = Arc::new(Transfer::default());
        let receiver = Arc::new(Transfer::default());
        let s = sender.clone();
        let a = thread::spawn(move || s.send(Ipv4Addr::LOCALHOST, &src, false));
        let invite = wait(&sender, "waiting")["invite"]
            .as_str()
            .unwrap()
            .to_owned();
        let r = receiver.clone();
        let b = thread::spawn(move || r.receive(&invite));
        wait(&receiver, "offer");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut ctrl = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        ctrl.set_nodelay(true).unwrap();
        let mut echo = listener.accept().unwrap().0;
        echo.set_nodelay(true).unwrap();
        let probe = thread::spawn(move || {
            let mut packet = [0; 64];
            while echo.read_exact(&mut packet).is_ok() {
                echo.write_all(&packet).unwrap();
            }
        });
        let start = Instant::now();
        receiver.offer(out.clone()).unwrap();
        let mut interrupted = 0;
        let mut rtt = Vec::new();
        let mut packet = [0; 64];
        while !b.is_finished() {
            let t = Instant::now();
            ctrl.write_all(&packet).unwrap();
            ctrl.read_exact(&mut packet).unwrap();
            rtt.push(t.elapsed().as_micros());
            if interrupted == 0 {
                let state = receiver.lock();
                if let Some(n) = state.status["done"]
                    .as_u64()
                    .filter(|n| *n >= (chunks * CHUNK / 4) as u64)
                {
                    interrupted = n;
                    state
                        .socket
                        .as_ref()
                        .unwrap()
                        .shutdown(Shutdown::Both)
                        .unwrap();
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        drop(ctrl);
        probe.join().unwrap();
        b.join().unwrap().unwrap();
        a.join().unwrap().unwrap();
        assert!(interrupted > 0);
        rtt.sort_unstable();
        eprintln!(
            "{} bytes in {:?}, interrupted at {}, control echo RTT p50={}us p95={}us (n={})",
            chunks * CHUNK,
            start.elapsed(),
            interrupted,
            rtt[rtt.len() / 2],
            rtt[rtt.len() * 95 / 100],
            rtt.len()
        );
        let mut actual = Sha256::new();
        let mut file = File::open(dst).unwrap();
        while let Ok(n) = file.read(&mut buf) {
            if n == 0 {
                break;
            }
            actual.update(&buf[..n]);
        }
        assert_eq!(actual.finalize(), expected.finalize());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn resumes_after_socket_loss() {
        interrupted_transfer(256)
    }
    #[test]
    #[ignore = "writes two 1 GiB files in the temporary directory"]
    fn large_file_resume() {
        interrupted_transfer(16384)
    }
}
