//! Optional one-time password login and outbound byte relay. The relay never
//! terminates TLS and never receives credentials or chooses the capture source.
use super::*;

const RELAY: &str = "180.184.132.129:80";
pub(super) const UPGRADE: &[u8]=b"GET /dp1 HTTP/1.1\r\nHost: dp-relay.zzss.fun\r\nConnection: Upgrade\r\nUpgrade: desktop-pilot\r\n\r\n";

fn upgrade(socket: &mut TcpStream) -> io::Result<()> {
    socket.write_all(UPGRADE)?;
    let mut input = BufReader::new(socket);
    let mut remaining = 4096u64;
    let status = line(&mut input, remaining)?;
    if !(status.starts_with(b"HTTP/1.1 101 ") || status == b"HTTP/1.1 101\r\n")
        || !status.ends_with(b"\r\n")
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    remaining -= status.len() as u64;
    loop {
        let header = line(&mut input, remaining)?;
        if !header.ends_with(b"\r\n") {
            return Err(io::ErrorKind::InvalidData.into());
        }
        remaining -= header.len() as u64;
        if header == b"\r\n" {
            if !input.buffer().is_empty() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(());
        }
    }
}
const PASSWORD_LIFETIME: Duration = Duration::from_secs(600);
const LOCKOUT: Duration = Duration::from_secs(30);

struct Password {
    digest: [u8; 32],
    created: Instant,
}

#[derive(Default)]
pub(super) struct Access {
    #[cfg(test)]
    pub(super) fixture: Option<std::net::SocketAddr>,
    password: Option<Password>,
    pub(super) fixed: Option<settings::Verifier>,
    failures: usize,
    last_failure: Option<Instant>,
    pub(super) id: u32,
    slots: [Slot; MAX_VIEWERS],
}
#[derive(Default)]
struct Slot {
    socket: Option<TcpStream>,
    ready: bool,
    paired: bool,
}

impl Access {
    pub(super) fn stop(&mut self) {
        self.id = 0;
        self.password = None;
        for slot in &mut self.slots {
            if let Some(s) = slot.socket.take() {
                let _ = s.shutdown(Shutdown::Both);
            }
            *slot = Slot::default();
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.id != 0
    }

    pub(super) fn check(&mut self, req: &Value) -> Result<(), &'static str> {
        if self
            .password
            .as_ref()
            .is_some_and(|p| p.created.elapsed() >= PASSWORD_LIFETIME)
        {
            self.password = None;
        }
        if self.password.is_none() && self.fixed.is_none() {
            return Err("unauthorized");
        }
        if self.failures >= 5 {
            if self
                .last_failure
                .is_some_and(|last| last.elapsed() < LOCKOUT)
            {
                return Err("rate_limited");
            }
            self.failures = 0;
        }
        let candidate = req["password"].as_str().unwrap_or_default();
        let valid = req.as_object().is_some_and(|obj| obj.len() == 2);
        let temporary = valid
            && self.password.as_ref().is_some_and(|p| {
                let normalized = candidate.replace(' ', "").to_ascii_uppercase();
                normalized.len() == 12 && Sha256::digest(normalized.as_bytes())[..] == p.digest[..]
            });
        if temporary {
            self.password = None;
        } else if !valid || !self.fixed.as_ref().is_some_and(|v| v.accepts(candidate)) {
            self.last_failure = Some(Instant::now());
            self.failures += 1;
            return Err("unauthorized");
        }
        self.failures = 0;
        Ok(())
    }
}

impl Direct {
    pub fn access(&self, id: u32) -> Result<String, &'static str> {
        if self.hub.ai.is_some() || !self.active() {
            return Err("not_sharing");
        }
        if id != 0 && !(100_000_000..=999_999_999).contains(&id) {
            return Err("invalid_id");
        }
        const SYMBOLS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut bytes = [0; 12];
        getrandom::fill(&mut bytes).map_err(|_| "entropy_unavailable")?;
        let code: String = bytes
            .iter()
            .map(|b| SYMBOLS[(b & 31) as usize] as char)
            .collect();
        let mut access = self.hub.access.lock().unwrap();
        if id != 0 && access.enabled() && id != access.id {
            return Err("id_changed");
        }
        if id == 0 {
            access.stop();
        }
        access.id = id;
        let now = Instant::now();
        if access.fixed.is_none() {
            access.failures = 0;
        }
        access.password = Some(Password {
            digest: Sha256::digest(code.as_bytes()).into(),
            created: now,
        });
        Ok(code)
    }

    pub fn access_info(&self, id: u32) -> Result<Value, &'static str> {
        // UINT32_MAX is a local, read-only status poll, never a device ID.
        if self.hub.ai.is_some() || !self.active() {
            return Err("not_sharing");
        }
        let password = if id == u32::MAX {
            None
        } else {
            Some(self.access(id)?)
        };
        let access = self.hub.access.lock().unwrap();
        let remaining = access.password.as_ref().map_or(0, |p| {
            PASSWORD_LIFETIME
                .saturating_sub(p.created.elapsed())
                .as_secs()
        });
        let (addr, fragment) = self
            .uri
            .strip_prefix("pilot+tls://")
            .and_then(|v| v.split_once('#'))
            .ok_or("not_sharing")?;
        let (fingerprint, _) = fragment.split_once('.').ok_or("not_sharing")?;
        let count = {
            let mut viewers = self.hub.viewers.lock().unwrap();
            viewers.prune();
            viewers.0.len()
        };
        Ok(
            json!({"ok":true,"viewers":count,"remaining":remaining,"fixed":access.fixed.is_some(),"password":password,"address":addr,"fingerprint":fingerprint,"shareId":self.hub.group.map(|id|format!("{id:016x}"))}),
        )
    }

    pub fn relay_status(&self) -> i32 {
        let a = self.hub.access.lock().unwrap();
        if !a.enabled() {
            0
        } else if a.slots.iter().any(|s| s.paired) {
            3
        } else if a.slots.iter().any(|s| s.ready) {
            2
        } else {
            1
        }
    }
}

impl Hub {
    pub(super) fn relay(self: Arc<Self>) {
        thread::scope(|scope| {
            if self.group.is_some() {
                for slot in 1..MAX_VIEWERS {
                    let hub = &self;
                    let _ =
                        thread::Builder::new().spawn_scoped(scope, move || hub.relay_slot(slot));
                }
            }
            self.relay_slot(0);
        });
    }

    fn relay_slot(&self, slot: usize) {
        let Ok(addr) = RELAY.parse() else { return };
        #[cfg(test)]
        let addr = self.access.lock().unwrap().fixture.unwrap_or(addr);
        while !self.stopped.load(Ordering::Acquire) {
            let id = self.access.lock().unwrap().id;
            if id == 0 {
                return;
            }
            let started = Instant::now();
            let _ = self.relay_session(addr, id, slot);
            let paired = {
                let mut a = self.access.lock().unwrap();
                a.slots[slot].socket.take();
                a.slots[slot].ready = false;
                std::mem::take(&mut a.slots[slot].paired)
            };
            // Successful pairs can immediately reconnect after certificate discovery.
            if !paired && started.elapsed() < Duration::from_secs(3) {
                for _ in 0..20 {
                    if self.stopped.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }

    fn relay_session(&self, addr: std::net::SocketAddr, id: u32, slot: usize) -> io::Result<()> {
        let mut socket = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
        socket.set_nodelay(true)?;
        socket.set_write_timeout(Some(AUTH_TIME))?;
        socket.set_read_timeout(Some(AUTH_TIME))?;
        {
            let mut a = self.access.lock().unwrap();
            if self.stopped.load(Ordering::Acquire) || id != a.id {
                return Ok(());
            }
            a.slots[slot].socket = Some(socket.try_clone()?);
        }
        upgrade(&mut socket)?;
        if let Some(group) = self.group {
            writeln!(socket, "DP2 HOST {id} {group:016x}")?;
        } else {
            writeln!(socket, "DP1 HOST {id}")?;
        }
        let mut ready = [0; 6];
        socket.read_exact(&mut ready)?;
        if &ready != b"READY\n" {
            return Ok(());
        }
        {
            let mut a = self.access.lock().unwrap();
            if self.stopped.load(Ordering::Acquire) || id != a.id || a.slots[slot].socket.is_none()
            {
                return Ok(());
            }
            a.slots[slot].ready = true;
        }
        socket.set_read_timeout(Some(Duration::from_secs(55)))?;
        let mut reply = [0; 3];
        socket.read_exact(&mut reply)?;
        if &reply != b"OK\n" {
            return Ok(());
        }
        let peer = Arc::new(Peer {
            remote: socket.try_clone()?,
            upstream: Mutex::new(None),
            since: Instant::now(),
            authenticated: AtomicBool::new(false),
            live: AtomicBool::new(false),
            interrupted: AtomicBool::new(false),
        });
        {
            let mut a = self.access.lock().unwrap();
            if self.stopped.load(Ordering::Acquire) || id != a.id || a.slots[slot].socket.is_none()
            {
                return Ok(());
            }
            a.slots[slot].paired = true;
            self.peers.lock().unwrap().push(Arc::downgrade(&peer));
        }
        self.serve(socket, peer, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_password_is_removed() {
        let mut access = Access {
            password: Some(Password {
                digest: Sha256::digest(b"ABCDEFGHIJKL").into(),
                created: Instant::now() - PASSWORD_LIFETIME,
            }),
            ..Default::default()
        };
        assert_eq!(
            access.check(&json!({"op":"login","password":"ABCDEFGHIJKL"})),
            Err("unauthorized")
        );
        assert!(access.password.is_none());
    }
}
