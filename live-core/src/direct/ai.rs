//! A dedicated, time-limited AI capability. Local identifiers and leases
//! never leave the host, even when the same window is observed repeatedly.
use super::*;
use std::collections::HashMap;

pub(super) struct Invitation {
    writable: bool,
    desktop: bool,
    deadline: Instant,
    pin: Mutex<Option<Value>>,
}
struct Lease {
    at: Instant,
    external: String,
    internal: String,
    actions: HashMap<String, (String, Vec<String>)>,
}

// Only the most recent discovery can select a window. IDs are opaque and
// never recycled within the connection. A listing invalidates selection.
#[derive(Default)]
struct Directory {
    serial: u32,
    rows: HashMap<u32, Value>,
    selected: Option<u32>,
}

fn identity(w: &Value) -> Value {
    json!([w["xid"], w["pid"], w["title"]])
}

impl Directory {
    fn list(&mut self, raw: &Value, writable: bool) -> io::Result<Value> {
        self.rows.clear();
        self.selected = None;
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        if raw["scope"] != "desktop" {
            return Err(bad());
        }
        let mut items = vec![];
        for w in raw["windows"].as_array().ok_or_else(bad)?.iter().take(256) {
            let title = w["title"].as_str().unwrap_or_default();
            let rect = &w["rect"];
            if w["pid"].as_u64().unwrap_or_default() == 0
                || !matches!(w["xid"].as_u64(), Some(1..=4294967295))
                || title.trim().is_empty()
                || title.len() > 512
                || title.chars().any(char::is_control)
                || w["fits"] == false
                || w["protected"] == true
                || !matches!(rect[2].as_u64(), Some(1..=1600))
                || !matches!(rect[3].as_u64(), Some(1..=1200))
            {
                continue;
            }
            let label =
                format!("{} {}", w["app"].as_str().unwrap_or_default(), title).to_lowercase();
            if [
                "desktoppilot",
                "credential",
                "keychain",
                "password",
                "钥匙串",
                "密码",
                "凭据",
                "securityagent",
                "loginwindow",
                "user account control",
                "用户帐户控制",
            ]
            .iter()
            .any(|needle| label.contains(needle))
            {
                continue;
            }
            self.serial = self.serial.checked_add(1).ok_or_else(bad)?;
            self.rows.insert(self.serial, identity(w));
            items.push(json!({"xid":self.serial,"title":title,"rect":[0,0,rect[2],rect[3]]}));
        }
        Ok(json!({"ok":true,"scope":"desktop","windows":items,"writable":writable,"selected":null}))
    }
    fn request(&mut self, source: &Source, q: &Value) -> Result<Value, &'static str> {
        self.selected = None;
        let mut req = source.request(None);
        req.as_object_mut().unwrap().remove("base");
        req["op"] = q["op"].clone();
        let keys = q.as_object().ok_or("bad_request")?;
        if q["op"] == "list_windows" {
            self.rows.clear();
            if keys.len() != 2 {
                return Err("bad_request");
            }
        } else {
            if keys.len() != 3 {
                return Err("bad_request");
            }
            let id = q["xid"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("invalid_xid")?;
            req["xid"] = self.rows.get(&id).ok_or("window_not_listed")?[0].clone();
        }
        Ok(req)
    }
}

impl Invitation {
    pub(super) fn new(writable: bool) -> Self {
        Self {
            writable,
            desktop: false,
            deadline: Instant::now() + Duration::from_secs(900),
            pin: Mutex::new(None),
        }
    }
    pub(super) fn desktop(writable: bool) -> Self {
        Self {
            desktop: true,
            ..Self::new(writable)
        }
    }

    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    fn observation(&self, raw: &Value) -> io::Result<(Value, Lease)> {
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        let w = &raw["window"];
        if raw["desktop"] == true
            || raw["control"] == true
            || raw["preview"] == true
            || w["xid"].as_u64().unwrap_or_default() == 0
        {
            return Err(bad());
        }
        let identity = identity(w);
        if self
            .pin
            .lock()
            .unwrap()
            .get_or_insert_with(|| identity.clone())
            != &identity
        {
            return Err(bad());
        }
        let mut out = if raw["controls_only"] == true {
            if !raw["controls"]
                .as_array()
                .is_some_and(|rows| rows.len() <= 512)
            {
                return Err(bad());
            }
            json!({"ok":true,"controls_only":true})
        } else {
            sanitize(raw)?
        };
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(|_| bad())?;
        let mut lease = Lease {
            at: Instant::now(),
            external: format!("{:x}", Sha256::digest(random)),
            internal: raw["frame"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(bad)?
                .to_owned(),
            actions: HashMap::new(),
        };
        let mut rows = vec![];
        let mut aliases = HashMap::new();
        let rect = &w["rect"];
        out["window"] = json!({"xid":1,"title":"DesktopPilot","rect":[0,0,rect[2],rect[3]]});
        for (i, c) in raw["controls"]
            .as_array()
            .ok_or_else(bad)?
            .iter()
            .enumerate()
        {
            let role = c["role"].as_str().unwrap_or_default();
            if c["visible"] == false
                || ["password", "protected", "secure", "offscreen"]
                    .iter()
                    .any(|k| c[*k] == true)
                || ["password", "secure", "protected"]
                    .iter()
                    .any(|k| role.to_lowercase().contains(k))
            {
                continue;
            }
            let Some(id) = c["id"].as_str() else { continue };
            let alias = format!("c{i}");
            let mut actions = vec![];
            if self.writable && c["enabled"] == true {
                for op in ["invoke", "set_text"] {
                    if c["actions"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == op))
                    {
                        actions.push(op.to_owned())
                    }
                }
            }
            let mut bounds = c["rect"].clone();
            if !bounds
                .as_array()
                .is_some_and(|a| a.len() == 4 && a.iter().all(Value::is_i64))
            {
                continue;
            }
            for axis in 0..2 {
                bounds[axis] = json!(
                    bounds[axis]
                        .as_i64()
                        .unwrap()
                        .checked_sub(rect[axis].as_i64().ok_or_else(bad)?)
                        .ok_or_else(bad)?
                )
            }
            let name = if role == "window" || c["name"] == w["title"] {
                ""
            } else {
                c["name"].as_str().unwrap_or_default()
            };
            let parent = c["parent"].as_str().and_then(|p| aliases.get(p));
            rows.push(json!({"id":alias,"role":role,"name":name,"rect":bounds,"parent":parent,
            "enabled":c["enabled"]==true,"focused":c["focused"]==true,"checked":c["checked"].as_bool(),"actions":actions}));
            aliases.insert(id, alias.clone());
            lease.actions.insert(alias, (id.to_owned(), actions));
        }
        out["controls"] = Value::Array(rows);
        out["frame"] = json!(lease.external);
        Ok((out, lease))
    }
    fn request(
        &self,
        source: &Source,
        q: &Value,
        lease: Option<Lease>,
    ) -> Result<Value, &'static str> {
        let fields = q.as_object().ok_or("bad_request")?;
        if q["op"] == "live" {
            if fields.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "op" | "token" | "base" | "control_base" | "controls_only"
                )
            }) {
                return Err("bad_request");
            }
            let mut req = source.request(if q["base"].is_null() {
                None
            } else {
                Some(q["base"].as_u64().ok_or("bad_request")?)
            });
            if let Some(flag) = q.get("controls_only") {
                if flag != true || !q["base"].is_null() || !q["control_base"].is_null() {
                    return Err("bad_request");
                }
                req["controls_only"] = json!(true);
            }
            req["control_base"] = Value::Null;
            return Ok(req);
        }
        if !self.writable {
            return Err("read_only");
        }
        if fields
            .keys()
            .any(|k| !matches!(k.as_str(), "op" | "token" | "id" | "frame" | "value"))
        {
            return Err("bad_request");
        }
        let l = lease
            .filter(|l| l.at.elapsed() < Duration::from_secs(15) && q["frame"] == l.external)
            .ok_or("expired_frame")?;
        let (id, ops) = q["id"]
            .as_str()
            .and_then(|a| l.actions.get(a))
            .ok_or("invalid_control")?;
        if !ops.iter().any(|op| q["op"] == *op) {
            return Err("invalid_action");
        }
        if if q["op"] == "invoke" {
            !q["value"].is_null()
        } else {
            !q["value"].as_str().is_some_and(|s| {
                !s.is_empty() && s.chars().count() <= 256 && !s.chars().any(char::is_control)
            })
        } {
            return Err("invalid_value");
        }
        let mut req = source.request(None);
        req.as_object_mut().unwrap().remove("base");
        req["op"] = q["op"].clone();
        req["frame"] = json!(l.internal);
        req["id"] = json!(id);
        req["value"] = q["value"].clone();
        Ok(req)
    }
    pub(super) fn serve(
        &self,
        hub: &Hub,
        mut stream: BufReader<Tls>,
        peer: Arc<Peer>,
    ) -> io::Result<()> {
        stream.fill_buf()?;
        if stream.get_ref().conn.alpn_protocol() != Some(b"pilot-ai1") {
            return Ok(());
        }
        let mut reader = Transport::Native(Box::new(stream));
        let mut permit = None;
        let mut upstream = None;
        let mut lease: Option<Lease> = None;
        let mut directory = Directory::default();
        // The baseline is sanitized, so hidden controls never trigger an event.
        let mut baseline: Option<Value> = None;
        let stopped = || self.expired() || hub.stopped.load(Ordering::Acquire);
        while !stopped() {
            let q: Value = serde_json::from_slice(&reader.read()?)?;
            if !q["token"].as_str().is_some_and(|s| {
                s.len() == 64 && Sha256::digest(s.as_bytes())[..] == hub.secret[..]
            }) {
                return reader.reject("unauthorized");
            }
            if q["op"] == "handoff" && q.as_object().unwrap().len() == 2 {
                hub.stopped.store(true, Ordering::Release);
                return reader.send(&json!({"ok":true,"revoked":true}));
            }
            let prior = lease.take();
            let old = baseline.take();
            let wait = q["op"] == "wait_event";
            let window = matches!(q["op"].as_str(), Some("list_windows" | "select_window"));
            let mut budget = Duration::ZERO;
            let result = if window {
                if self.desktop {
                    directory.request(&hub.source, &q)
                } else {
                    Err("outside_scope")
                }
            } else if self.desktop && directory.selected.is_none() {
                Err("select_window_required")
            } else if wait {
                match q["timeout_ms"].as_u64() {
                    Some(ms @ 1..=4000)
                        if q.as_object().unwrap().len() == 4
                            && old.is_some()
                            && prior.is_some_and(|l| {
                                l.at.elapsed() < Duration::from_secs(15) && q["frame"] == l.external
                            }) =>
                    {
                        budget = Duration::from_millis(ms);
                        self.request(
                            &hub.source,
                            &json!({"op":"live","controls_only":true}),
                            None,
                        )
                    }
                    _ => Err("invalid_wait_or_frame"),
                }
            } else {
                self.request(&hub.source, &q, prior)
            };
            let req = match result {
                Ok(v) => v,
                Err(e) => {
                    reader.send(&json!({"ok":false,"error":e}))?;
                    continue;
                }
            };
            if permit.is_none() {
                let Ok(guard) = hub.viewer.try_lock() else {
                    return reader.reject("busy");
                };
                permit = Some(guard);
                peer.authenticated.store(true, Ordering::Release);
                reader
                    .tls()
                    .sock
                    .set_read_timeout(Some(Duration::from_secs(120)))?;
                upstream = Some(hub.source.connect(&peer)?);
            }
            let source = upstream.as_mut().unwrap();
            let start = Instant::now();
            let mut samples = 0u32;
            loop {
                samples += 1;
                if stopped() {
                    break;
                }
                writeln!(source.get_mut(), "{req}")?;
                let raw: Value = serde_json::from_slice(&line(source, MAX_REPLY)?)?;
                if stopped() {
                    break;
                }
                if raw["ok"] != true {
                    let error = match raw["error"].as_str() {
                        Some(
                            e @ ("unstable_window" | "window_moved" | "expired_frame"
                            | "stale_image" | "stale_controls" | "invalid_control"
                            | "read_only" | "action_failed"),
                        ) => e,
                        _ => {
                            hub.stopped.store(true, Ordering::Release);
                            return reader.reject("window_unavailable");
                        }
                    };
                    reader.send(&json!({"ok":false,"error":error}))?;
                } else if q["op"] == "list_windows" {
                    reader.send(&directory.list(&raw, self.writable)?)?;
                } else if q["op"] == "select_window" {
                    let id = q["xid"].as_u64().unwrap() as u32;
                    if directory.rows[&id] != identity(&raw["window"]) {
                        return reader.reject("window_changed");
                    }
                    directory.selected = Some(id);
                    *self.pin.lock().unwrap() = Some(directory.rows[&id].clone());
                    reader.send(&json!({"ok":true,"xid":id,"observe_required":true}))?;
                } else if q["op"] == "live" || wait {
                    let Ok((mut out, next)) = self.observation(&raw) else {
                        hub.stopped.store(true, Ordering::Release);
                        return reader.reject("window_changed");
                    };
                    if let Some(id) = directory.selected {
                        out["window"]["xid"] = json!(id);
                    }
                    let current = json!([out["window"], out["controls"]]);
                    if wait {
                        if out["controls_only"] != true {
                            return reader.reject("controls_only_unsupported");
                        }
                        if old.as_ref() == Some(&current) {
                            let left = budget.saturating_sub(start.elapsed());
                            if left.is_zero() {
                                reader.send(
                                    &json!({"ok":false,"error":"timeout","samples":samples}),
                                )?;
                                break;
                            }
                            thread::sleep(left.min(Duration::from_millis(65)));
                            continue;
                        }
                        out["event"] = json!(if old.as_ref().unwrap()[0] != current[0] {
                            "window_changed"
                        } else {
                            "controls_changed"
                        });
                        out["samples"] = json!(samples);
                    }
                    baseline = Some(current);
                    lease = Some(next);
                    reader.send(&out)?;
                } else {
                    reader.send(&json!({"ok":true}))?
                }
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_only_redacts_and_binds_the_original_action() {
        let source = Source::parse(&format!("pilot://127.0.0.1:7#{}", "a".repeat(64))).unwrap();
        let invite = Invitation::new(true);
        let read = json!({"op":"live","controls_only":true});
        assert_eq!(
            invite.request(&source, &read, None).unwrap()["controls_only"],
            true
        );
        assert!(
            invite
                .request(
                    &source,
                    &json!({"op":"live","controls_only":true,"base":2}),
                    None
                )
                .is_err()
        );
        let raw = json!({"ok":true,"controls_only":true,"frame":"secret",
            "window":{"xid":3,"title":"secret","pid":21,"rect":[20,30,200,100]},
            "controls":[{"id":"secret-id","name":"Save","role":"button","rect":[25,36,10,10],
                "enabled":true,"actions":["invoke"],"value":"secret"},
                {"id":"password","role":"password","name":"secret","rect":[25,36,10,10]}]});
        let (out, lease) = invite.observation(&raw).unwrap();
        assert!(!out.to_string().contains("secret"));
        assert!(out.get("video").is_none());
        assert_eq!(out["controls"].as_array().unwrap().len(), 1);
        assert_eq!(out["controls"][0]["rect"], json!([5, 6, 10, 10]));
        let invoke = json!({"op":"invoke","frame":out["frame"],"id":"c0"});
        assert_eq!(
            invite.request(&source, &invoke, Some(lease)).unwrap()["id"],
            "secret-id"
        );
        assert_eq!(
            Invitation::new(false).observation(&raw).unwrap().0["controls"][0]["actions"],
            json!([])
        );
    }

    #[test]
    fn desktop_tls_maps_only_last_listing_and_spends_leases() {
        use crate::direct::tests::{client, exchange};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let key = "e".repeat(64);
        let endpoint = format!("pilot://{}#{key}", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            let window = json!({"xid":9090,"pid":80,"title":"Office","rect":[96,120,440,310]});
            let mut reads = 0;
            let mut writes = 0;
            while let Ok(bytes) = line(&mut reader, 512) {
                let r: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(r["token"], key);
                let reply = match r["op"].as_str().unwrap() {
                    "list_windows" => json!({"ok":true,"scope":"desktop","windows":[window,
                        {"xid":85,"pid":6,"title":"Password","rect":[0,0,35,35]},
                        {"xid":90,"pid":10,"title":"Skip","rect":[0,0,35,35],"protected":true}]}),
                    "select_window" => {
                        assert_eq!(r["xid"], 9090);
                        json!({"ok":true,"window":window})
                    }
                    "live" => {
                        reads += 1;
                        assert_eq!(r["controls_only"], true);
                        json!({"ok":true,"frame":format!("internal-{reads}"),"controls_only":true,
                          "window":window,"controls":[{"name":"Save","rect":[98,122,20,35],"id":"unexported",
                          "role":"button","enabled":reads>=3,"actions":["invoke"]}]})
                    }
                    "invoke" => {
                        writes += 1;
                        assert_eq!(r["id"], "unexported");
                        assert_eq!(r["frame"], "internal-3");
                        json!({"ok":true})
                    }
                    other => panic!("unexpected request: {other}"),
                };
                writeln!(reader.get_mut(), "{reply}").unwrap();
            }
            assert_eq!((reads, writes), (3, 1));
        });
        let direct = Direct::bind(
            Source::parse(&endpoint).unwrap(),
            Ipv4Addr::LOCALHOST,
            Some(Invitation::desktop(true)),
        )
        .unwrap();
        let (addr, fragment) = direct
            .uri()
            .strip_prefix("pilot+ai://")
            .unwrap()
            .split_once('#')
            .unwrap();
        let (_, token) = fragment.split_once('.').unwrap();
        let mut viewer = client(&direct, addr);
        let mut send = |mut q: Value| {
            q["token"] = json!(token);
            exchange(&mut viewer, q)
        };
        let read = json!({"op":"live","controls_only":true});
        assert_eq!(send(read.clone())["error"], "select_window_required");
        let first = send(json!({"op":"list_windows"}));
        let last = send(json!({"op":"list_windows"}));
        assert_eq!(last["windows"].as_array().unwrap().len(), 1);
        let id = &last["windows"][0]["xid"];
        assert_eq!(
            last["windows"][0],
            json!({"xid":id,"title":"Office","rect":[0,0,440,310]})
        );
        let select = |id: &Value| json!({"op":"select_window","xid":id});
        assert_eq!(
            send(select(&first["windows"][0]["xid"]))["error"],
            "window_not_listed"
        );
        assert_eq!(send(select(&json!(9090)))["error"], "window_not_listed");
        assert_eq!(send(select(id))["ok"], true);
        let obs = send(read);
        let updated = send(json!({"op":"wait_event","frame":obs["frame"],"timeout_ms":1500}));
        assert_eq!(updated["event"], "controls_changed");
        assert_eq!(updated["samples"], 2);
        assert_eq!(updated["window"]["xid"], *id);
        assert!(!updated.to_string().contains("unexported"));
        let action = json!({"op":"invoke","frame":updated["frame"],"id":"c0"});
        assert_eq!(send(action.clone())["ok"], true);
        assert_eq!(send(action)["error"], "expired_frame");
        assert_eq!(send(json!({"op":"handoff"}))["revoked"], true);
        assert!(!direct.active());
        worker.join().unwrap();
    }

    #[test]
    fn host_takeover_interrupts_pending_wait_without_replaying() {
        use crate::direct::tests::{client, exchange};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = format!(
            "pilot://{}#{}",
            listener.local_addr().unwrap(),
            "e".repeat(64)
        );
        let (started, ready) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            let snapshot = json!({"ok":true,"controls_only":true,"frame":"one","controls":[],
              "window":{"xid":4,"title":"test","pid":90,"rect":[0,0,128,128]}});
            for _ in 0..2 {
                let req: Value = serde_json::from_slice(&line(&mut reader, 512).unwrap()).unwrap();
                assert_eq!(req["op"], "live");
                writeln!(reader.get_mut(), "{snapshot}").unwrap();
            }
            started.send(()).unwrap();
            while let Ok(bytes) = line(&mut reader, 512) {
                let req: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(
                    req["op"], "live",
                    "no action may reach the application after stop"
                );
            }
        });
        let direct = Direct::bind(
            Source::parse(&endpoint).unwrap(),
            Ipv4Addr::LOCALHOST,
            Some(Invitation::new(true)),
        )
        .unwrap();
        let (addr, fragment) = direct
            .uri()
            .strip_prefix("pilot+ai://")
            .unwrap()
            .split_once('#')
            .unwrap();
        let (_, token) = fragment.split_once('.').unwrap();
        let mut viewer = client(&direct, addr);
        let first = exchange(
            &mut viewer,
            json!({"op":"live","token":token,"controls_only":true}),
        );
        assert_eq!(first["ok"], true);
        let wait =
            json!({"op":"wait_event","token":token,"frame":first["frame"],"timeout_ms":4000});
        writeln!(viewer.get_mut(), "{wait}").unwrap();
        viewer.get_mut().flush().unwrap();
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(direct);
        assert!(line(&mut viewer, 1024).is_err());
        worker.join().unwrap();
    }
}
