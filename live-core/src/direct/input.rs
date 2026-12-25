//! A native controller may send input while its capture request is in flight.
//! The bearer for this socket is unique to that viewer, never the invitation.
use super::*;

pub trait DesktopInput: Send {
    fn apply(&mut self, generation: u64, size: (usize, usize), events: &[Value]) -> bool;
    fn release(&mut self);
    fn tick(&mut self);
}

#[derive(Default)]
pub(super) struct Lane {
    target: Option<Box<dyn DesktopInput>>,
    session: Option<Session>,
}
struct Session {
    key: String,
    generation: u64,
    current: Grant,
    previous: Option<Grant>,
    // While the pushed frame is in flight the viewer may still be showing
    // the frame that authorized the pair. Retain its original expiry.
    burst_base: Option<Grant>,
    // Keep exact issuance times for identical refreshes. A cold TLS handshake
    // can span several frames on a fast, stationary desktop.
    unchanged: std::collections::VecDeque<(u64, Instant)>,
    socket: Weak<Peer>,
}

impl Direct {
    pub fn enable_input(&self, target: Box<dyn DesktopInput>) {
        self.hub.lane.lock().unwrap().target = Some(target);
    }
}

/// Scoped to the main viewer worker. Even an early return on a failed write
/// closes the auxiliary socket and releases any held buttons.
pub(super) struct Owner<'a> {
    lane: &'a Mutex<Lane>,
    active: bool,
}
impl<'a> Owner<'a> {
    pub fn new(lane: &'a Mutex<Lane>) -> Self {
        Self {
            lane,
            active: false,
        }
    }

    pub fn publish(
        &mut self,
        msg: &mut Value,
        grant: Option<&Grant>,
        generation: Option<u64>,
        pushed: bool,
    ) {
        let Some((grant, generation)) = grant.filter(|g| g.desktop && g.instant).zip(generation)
        else {
            self.clear();
            return;
        };
        let mut lane = self.lane.lock().unwrap();
        if lane.target.is_none() {
            return;
        }
        if let Some(s) = &mut lane.session {
            if !self.active {
                return;
            }
            let same = s.generation == generation && s.current.size == grant.size;
            if same && msg["video"]["kind"] == "same" && msg["video"]["base"] == s.current.seq {
                if s.unchanged.len() == 128 {
                    s.unchanged.pop_front();
                }
                s.unchanged.push_back((s.current.seq, s.current.at));
            } else {
                s.unchanged.clear();
            }
            s.generation = generation;
            s.burst_base = if same && pushed {
                s.previous.take()
            } else {
                None
            };
            s.previous = same.then(|| s.current.clone());
            s.current = grant.clone();
            msg["inputLane"] = json!(s.key);
            if !same {
                lane.target.as_mut().unwrap().release();
            }
        } else {
            let mut bytes = [0u8; 32];
            if getrandom::fill(&mut bytes).is_err() {
                return;
            }
            let key = format!("{:x}", Sha256::digest(bytes));
            msg["inputLane"] = json!(key);
            lane.session = Some(Session {
                key,
                current: grant.clone(),
                generation,
                previous: None,
                burst_base: None,
                unchanged: Default::default(),
                socket: Weak::new(),
            });
            self.active = true;
        }
    }

    fn clear(&mut self) {
        if self.active {
            let mut lane = self.lane.lock().unwrap();
            lane.revoke();
            self.active = false;
        }
    }
}
impl Drop for Owner<'_> {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Lane {
    pub(super) fn revoke(&mut self) {
        if let Some(s) = self.session.take() {
            if let Some(socket) = s.socket.upgrade() {
                socket.stop();
            }
            if let Some(target) = &mut self.target {
                target.release();
            }
        }
    }

    pub fn tick(&mut self) {
        if self.session.is_some()
            && let Some(target) = &mut self.target
        {
            target.tick();
        }
    }

    fn submit(&mut self, peer: &Arc<Peer>, req: &Value) -> Result<bool, &'static str> {
        let s = self.session.as_mut().ok_or("read_only")?;
        if req["op"] != "input"
            || req["token"] != s.key
            || req.as_object().is_none_or(|m| m.len() != 4)
        {
            return Err("unauthorized");
        }
        if let Some(bound) = s.socket.upgrade()
            && !Arc::ptr_eq(&bound, peer)
        {
            return Err("busy");
        }
        let grant = std::iter::once(&s.current)
            .chain(&s.previous)
            .chain(&s.burst_base)
            .find(|g| Some(g.seq) == req["base"].as_u64() && g.at.elapsed() < INPUT_LIFETIME)
            .or_else(|| {
                s.unchanged
                    .iter()
                    .rev()
                    .any(|&(seq, at)| {
                        Some(seq) == req["base"].as_u64() && at.elapsed() < INPUT_LIFETIME
                    })
                    .then_some(&s.current)
            })
            .ok_or("expired_frame")?;
        let events = req["input"]
            .as_array()
            .filter(|a| (1..=8).contains(&a.len()))
            .ok_or("invalid_input")?;
        if !events
            .iter()
            .all(|e| !clipboard::is_clip(e) && e["kind"] != "resolution" && grant.accepts(e))
        {
            return Err("invalid_input");
        }
        s.socket = Arc::downgrade(peer);
        let target = self.target.as_mut().ok_or("read_only")?;
        Ok(target.apply(
            s.generation,
            (grant.size[0] as usize, grant.size[1] as usize),
            events,
        ))
    }
}

struct Bound<'a>(&'a Mutex<Lane>, &'a Arc<Peer>);
impl Drop for Bound<'_> {
    fn drop(&mut self) {
        let mut lane = self.0.lock().unwrap();
        if let Some(s) = &mut lane.session
            && std::ptr::eq(s.socket.as_ptr(), Arc::as_ptr(self.1))
        {
            s.socket = Weak::new();
            if let Some(target) = &mut lane.target {
                target.release();
            }
        }
    }
}
impl Hub {
    pub(super) fn serve_input(
        &self,
        mut reader: Transport,
        peer: &Arc<Peer>,
        mut req: Value,
    ) -> io::Result<()> {
        let _bound = Bound(&self.lane, peer);
        loop {
            if self.stopped.load(Ordering::Acquire) || self.desktop_paused.load(Ordering::Acquire) {
                return Ok(());
            }
            let result = self.lane.lock().unwrap().submit(peer, &req);
            let ok = match result {
                Ok(ok) => ok,
                Err(code) => return reader.reject(code),
            };
            if !peer.authenticated.swap(true, Ordering::AcqRel) {
                // Main channel teardown interrupts this read, even after a long idle.
                reader.tls().sock.set_read_timeout(None)?;
            }
            reader.send(&json!({"ok":true,"inputOk":ok}))?;
            if !ok {
                return Ok(());
            }
            req = serde_json::from_slice(&reader.read()?)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sink;
    impl DesktopInput for Sink {
        fn apply(&mut self, _: u64, _: (usize, usize), _: &[Value]) -> bool {
            true
        }
        fn release(&mut self) {}
        fn tick(&mut self) {}
    }

    #[test]
    fn only_the_outstanding_pair_preserves_the_original_input_base() {
        let lane = Mutex::new(Lane {
            target: Some(Box::new(Sink)),
            session: None,
        });
        let mut owner = Owner::new(&lane);
        let mut publish = |seq, generation, pushed, age| {
            let mut msg = json!({"control":true,"instant":true,"desktop":true,"video":{"seq":seq,"size":[100,80],"kind":"patch"}});
            let mut grant = Grant::advertised(&msg).unwrap();
            grant.at -= age;
            owner.publish(&mut msg, Some(&grant), Some(generation), pushed);
        };
        let held = || {
            lane.lock()
                .unwrap()
                .session
                .as_ref()
                .unwrap()
                .burst_base
                .clone()
        };
        publish(1, 7, false, INPUT_LIFETIME);
        publish(2, 7, false, Duration::ZERO);
        assert!(held().is_none());
        publish(3, 7, true, Duration::ZERO);
        let base = held().unwrap();
        assert_eq!(base.seq, 1);
        assert!(base.at.elapsed() >= INPUT_LIFETIME);
        publish(4, 7, false, Duration::ZERO);
        assert!(held().is_none());
        publish(5, 8, true, Duration::ZERO);
        assert!(held().is_none());
        owner.publish(&mut json!({}), None, None, true);
        assert!(lane.lock().unwrap().session.is_none());
    }
}
