//! A dedicated, time-limited window capability. Local identifiers and leases
//! never leave the host, even when the same window is observed repeatedly.
use super::*;
use std::collections::HashMap;

pub(super) struct Invitation {
    writable: bool,
    deadline: Instant,
    pin: Mutex<Option<Value>>,
}
struct Lease {
    at: Instant,
    external: String,
    internal: String,
    actions: HashMap<String, (String, Vec<String>)>,
}

impl Invitation {
    pub(super) fn new(writable: bool) -> Self {
        Self {
            writable,
            deadline: Instant::now() + Duration::from_secs(900),
            pin: Mutex::new(None),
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
        let identity = json!([w["xid"], w["pid"], w["title"]]);
        if self
            .pin
            .lock()
            .unwrap()
            .get_or_insert_with(|| identity.clone())
            != &identity
        {
            return Err(bad());
        }
        let mut out = sanitize(raw)?;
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
            if fields
                .keys()
                .any(|k| !matches!(k.as_str(), "op" | "token" | "base" | "control_base"))
            {
                return Err("bad_request");
            }
            let mut req = source.request(if q["base"].is_null() {
                None
            } else {
                Some(q["base"].as_u64().ok_or("bad_request")?)
            });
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
        let mut lease = None;
        let stopped = || self.expired() || hub.stopped.load(Ordering::Acquire);
        while !stopped() {
            let q: Value = serde_json::from_slice(&reader.read()?)?;
            if !q["token"].as_str().is_some_and(|s| {
                s.len() == 64 && Sha256::digest(s.as_bytes())[..] == hub.secret[..]
            }) {
                return reader.reject("unauthorized");
            }
            let req = match self.request(&hub.source, &q, lease.take()) {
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
                        e @ ("unstable_window" | "window_moved" | "expired_frame" | "stale_image"
                        | "stale_controls" | "invalid_control" | "read_only" | "action_failed"),
                    ) => e,
                    _ => {
                        hub.stopped.store(true, Ordering::Release);
                        return reader.reject("window_unavailable");
                    }
                };
                reader.send(&json!({"ok":false,"error":error}))?;
            } else if q["op"] == "live" {
                let Ok((out, next)) = self.observation(&raw) else {
                    hub.stopped.store(true, Ordering::Release);
                    return reader.reject("window_changed");
                };
                lease = Some(next);
                reader.send(&out)?;
            } else {
                reader.send(&json!({"ok":true}))?
            }
        }
        Ok(())
    }
}
