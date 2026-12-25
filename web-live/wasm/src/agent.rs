//! Native client for a single ordered, lossless DesktopPilot session.
use super::{Decoder, Frame, MAX_INPUT};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    thread,
    time::{Duration, Instant},
};

mod lan;
pub mod desktop;
mod region;
#[cfg(unix)]
use std::{os::unix::net::UnixStream, path::Path};
trait Channel: Read + Write + Send {}
impl<T: Read + Write + Send> Channel for T {}
type LocalDispatch = Box<dyn FnMut(Value) -> io::Result<Value> + Send>;
#[derive(Default)]
pub struct Agent {
    local: Option<LocalDispatch>,
    socket: Option<BufReader<Box<dyn Channel>>>,
    bearer: Option<String>,
    decoder: Decoder,
    token: Option<String>,
}

/// `frame` is a single-use action token. `image.seq` is only a decoder sequence.
pub struct Observation {
    pub frame: String,
    pub image: Frame,
    pub stats: Value,
}

impl Observation {
    pub fn metadata(&self) -> Value {
        json!({"ok":true,"frame":self.frame,"window":self.image.window,
               "controls":self.image.controls,"stats":self.stats})
    }

    pub fn png(&self) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        let mut encoder = png::Encoder::new(&mut data, self.image.width, self.image.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&self.image.rgba)?;
        writer.finish()?;
        Ok(data)
    }
}

impl Agent {
    pub fn from_source(source: &std::ffi::OsStr, input: &mut impl BufRead) -> io::Result<Self> {
        if source == "--password-stdin" {
            return Self::password(input);
        }
        if source == "--invite-stdin" {
            let (stream, key) = lan::connect(input)?;
            return Ok(Self::with_channel(stream, Some(key)));
        }
        #[cfg(unix)]
        {
            Self::connect(source)
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::other("use --invite-stdin on Windows"))
        }
    }

    fn with_channel(stream: impl Channel + 'static, bearer: Option<String>) -> Self {
        Self {
            local: None,
            socket: Some(BufReader::new(Box::new(stream))),
            bearer,
            decoder: Decoder::default(),
            token: None,
        }
    }

    /// Bind this agent to an in-process, single-window host for its lifetime.
    pub fn local(dispatch: impl FnMut(Value) -> io::Result<Value> + Send + 'static) -> Self {
        Self {
            local: Some(Box::new(dispatch)),
            socket: None,
            bearer: None,
            decoder: Decoder::default(),
            token: None,
        }
    }

    pub fn is_lan(&self) -> bool {
        self.bearer.is_some()
    }

    #[cfg(unix)]
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::new(UnixStream::connect(path)?)
    }

    #[cfg(unix)]
    pub fn new(stream: UnixStream) -> io::Result<Self> {
        let timeout = Some(Duration::from_secs(8));
        stream.set_read_timeout(timeout)?;
        stream.set_write_timeout(timeout)?;
        Ok(Self::with_channel(stream, None))
    }

    fn exchange(&mut self, mut msg: Value) -> io::Result<(String, usize)> {
        if let Some(dispatch) = self.local.as_mut() {
            let reply = dispatch(msg).inspect_err(|_| self.token = None)?;
            return Ok((reply.to_string(), 0));
        }
        if let Some(key) = &self.bearer {
            if !matches!(
                msg["op"].as_str(),
                Some(
                    "live"
                        | "invoke"
                        | "set_text"
                        | "list_windows"
                        | "select_window"
                        | "wait_event"
                        | "handoff"
                )
            ) {
                return Ok((json!({"ok":false,"error":"outside_scope"}).to_string(), 0));
            }
            msg["token"] = json!(key);
        }
        let wire = msg.to_string();
        let limit = if self.is_lan() { 4096 } else { 8192 };
        if wire.len() >= limit {
            return Ok((
                json!({"ok":false,"error":"request_too_large"}).to_string(),
                0,
            ));
        }
        let result = (|| {
            let socket = self
                .socket
                .as_mut()
                .ok_or_else(|| io::Error::other("session closed"))?;
            writeln!(socket.get_mut(), "{wire}")?;
            socket.get_mut().flush()?;
            let mut response = String::new();
            socket
                .by_ref()
                .take(MAX_INPUT as u64)
                .read_line(&mut response)?;
            if !response.ends_with('\n') {
                return Err(io::Error::new(
                    if response.len() >= MAX_INPUT {io::ErrorKind::InvalidData}else{io::ErrorKind::UnexpectedEof},
                    "incomplete or oversized remote message"));
            }
            if self
                .bearer
                .as_ref()
                .is_some_and(|key| response.contains(key))
            {
                return Err(io::Error::other("unexpected credential in remote response"));
            }
            Ok((response, wire.len() + 1))
        })();
        if result.is_err() {
            // An unread response could be mistaken for the next request. Never replay writes.
            self.socket = None;
            self.invalidate();
        }
        result
    }

    fn command(&mut self, request: Value) -> io::Result<Value> {
        let reply: Value = serde_json::from_str(&self.exchange(request)?.0)?;
        if !reply["ok"].is_boolean() {
            return Err(io::Error::other("invalid command response"));
        }
        Ok(reply)
    }

    /// List windows exposed by the remote operator without changing capture.
    pub fn list_windows(&mut self) -> io::Result<Value> {
        if self.is_lan() {
            self.invalidate();
        }
        self.command(json!({"op":"list_windows"}))
    }

    /// Select without focusing. Bind the one-use lease to the listed window.
    pub fn inspect_window(&mut self, title: &str) -> io::Result<Value> {
        self.invalidate();
        if title.trim().is_empty() || title.len() > 1024 || title.chars().any(char::is_control) {
            return Ok(json!({"ok":false,"error":"invalid_title"}));
        }
        let list = self.list_windows()?;
        if list["ok"] != true {
            return Ok(list);
        }
        let rows = list["windows"]
            .as_array()
            .ok_or_else(|| io::Error::other("invalid_window_list"))?;
        let mut matches = rows.iter().filter(|w| w["title"] == title);
        let Some(w) = matches.next() else {
            return Ok(json!({"ok":false,"error":"window_not_found"}));
        };
        if matches.next().is_some() {
            return Ok(json!({"ok":false,"error":"ambiguous_window"}));
        }
        let xid = w["xid"]
            .as_u64()
            .and_then(|id| u32::try_from(id).ok())
            .unwrap_or_default();
        let selected = self.select_window(xid)?;
        if selected["ok"] != true {
            return Ok(selected);
        }
        // LAN hosts pin the raw xid/pid/title server-side and expose only
        // the per-list alias plus a redacted title on subsequent frames.
        if self.is_lan() && selected["xid"] != xid {
            return Ok(json!({"ok":false,"error":"target_changed"}));
        }
        let view = self.observe_controls()?;
        if view["ok"] == true
            && ["xid", "title", "pid", "process_started"].iter().any(|&k| {
                !w[k].is_null()
                    && view["window"][k] != w[k]
                    && !(self.is_lan() && k == "title" && view["window"][k] == "DesktopPilot")
            })
        {
            self.invalidate();
            return Ok(json!({"ok":false,"error":"target_changed"}));
        }
        Ok(view)
    }

    fn invalidate(&mut self) {
        self.token = None;
        self.decoder.reset();
    }

    /// Forget the frame and baseline for manual handoff. This does not cancel
    /// an action already delivered to the host or revoke the invitation.
    pub fn release(&mut self) -> Value {
        self.invalidate();
        json!({"ok":true,"observe_required":true})
    }

    /// Switch the capture target only. Do not raise the selected window.
    pub fn select_window(&mut self, xid: u32) -> io::Result<Value> {
        self.invalidate();
        if xid == 0 {
            return Ok(json!({"ok":false, "error":"invalid_xid"}));
        }
        self.command(json!({"op":"select_window","xid":xid}))
    }

    /// Raise the current capture target. A fresh observation is required to act.
    pub fn focus_window(&mut self) -> io::Result<Value> {
        self.invalidate();
        self.command(json!({"op":"focus_window"}))
    }

    /// Fetch a single-use control lease without receiving or decoding a picture.
    /// Keep the video sequence empty so a later image always starts from a full frame.
    pub fn observe_controls(&mut self) -> io::Result<Value> {
        self.control_exchange(json!({"op":"live","controls_only":true}))
    }

    /// Drop the local host or end the LAN grant, including future reconnects.
    pub fn handoff(&mut self) -> io::Result<Value> {
        self.invalidate();
        if self.local.take().is_some() {
            return Ok(json!({"ok":true,"revoked":true}));
        }
        if !self.is_lan() {
            return Ok(json!({"ok":false,"error":"outside_scope"}));
        }
        let result = self.command(json!({"op":"handoff"}));
        self.socket = None;
        result
    }

    /// Wait at the host. The old lease is spent even on timeout.
    pub fn wait_event(&mut self, args: &Value) -> io::Result<Value> {
        let prior = self.token.take();
        let baseline = self
            .local
            .is_some()
            .then(|| (self.decoder.window.take(), self.decoder.controls.take()));
        self.invalidate();
        let Some(frame) = prior.filter(|f| args["frame"] == *f) else {
            return Ok(json!({"ok":false,"error":"expired_frame"}));
        };
        let Some(ms @ 1..=4000) = args["timeout_ms"].as_u64() else {
            return Ok(json!({"ok":false,"error":"invalid_timeout"}));
        };
        if args.as_object().is_none_or(|o| o.len() != 2) {
            return Ok(json!({"ok":false,"error":"invalid_arguments"}));
        }
        if let Some((window, controls)) = baseline {
            let start = Instant::now();
            let timeout = Duration::from_millis(ms);
            let mut samples = 0u32;
            loop {
                let mut result = self.observe_controls()?;
                samples += 1;
                if result["ok"] != true {
                    return Ok(result);
                }
                if self.decoder.window != window || self.decoder.controls != controls {
                    result["event"] = json!(if self.decoder.window != window {
                        "window_changed"
                    } else {
                        "controls_changed"
                    });
                    result["stats"]["samples"] = json!(samples);
                    result["stats"]["ms"] = json!(start.elapsed().as_secs_f64() * 1000.);
                    return Ok(result);
                }
                self.invalidate();
                let left = timeout.saturating_sub(start.elapsed());
                if left.is_zero() {
                    return Ok(json!({"ok":false,"error":"timeout","samples":samples}));
                }
                thread::sleep(left.min(Duration::from_millis(65)));
            }
        }
        if !self.is_lan() {
            return Ok(json!({"ok":false,"error":"invalid_arguments"}));
        }
        self.control_exchange(json!({"op":"wait_event","frame":frame,"timeout_ms":ms}))
    }

    fn control_exchange(&mut self, req: Value) -> io::Result<Value> {
        self.invalidate();
        let start = Instant::now();
        let (response, request_bytes) = self.exchange(req)?;
        let msg: Value = serde_json::from_str(&response)?;
        if msg["ok"] != true {
            return Ok(json!({"ok":false,"error":msg["error"].as_str().unwrap_or("remote_error")}));
        }
        if msg["controls_only"] != true || msg.get("video").is_some() || msg["preview"] == true {
            return Ok(json!({"ok":false,"error":"controls_only_unsupported"}));
        }
        let w = &msg["window"];
        let valid = msg["frame"].as_str().is_some_and(|s| !s.is_empty())
            && msg["controls"]
                .as_array()
                .is_some_and(|rows| rows.len() <= 512)
            && w["xid"].as_u64().is_some_and(|id| id > 0)
            && w["title"].is_string()
            && w["rect"].as_array().is_some_and(|a| {
                a.len() == 4
                    && a.iter().all(Value::is_i64)
                    && (1..=3840).contains(&a[2].as_i64().unwrap())
                    && (1..=2160).contains(&a[3].as_i64().unwrap())
            });
        if !valid {
            return Err(io::Error::other("invalid_control_snapshot"));
        }
        self.decoder.window = w.clone();
        self.decoder.controls = msg["controls"].clone();
        self.token = msg["frame"].as_str().map(str::to_owned);
        let mut reply = json!({"ok":true,"frame":msg["frame"],"window":w,"controls":msg["controls"],
            "stats":{"kind":"controls","bytes":response.len(),"video_bytes":0,"request":request_bytes,
                "ms":start.elapsed().as_secs_f64()*1000.0}});
        if let Some(event) = msg["event"].as_str() {
            reply["event"] = json!(event);
            reply["stats"]["samples"] = msg["samples"].clone();
        }
        Ok(reply)
    }

    pub fn observe(&mut self) -> io::Result<Observation> {
        self.token = None;
        for attempt in 0..3 {
            let base = (self.decoder.seq != 0).then_some(self.decoder.seq);
            let request = json!({"op":"live","base":base,"control_base":base});
            let start = Instant::now();
            let (response, request_bytes) = self.exchange(request)?;
            let elapsed = start.elapsed();
            let msg: Value = serde_json::from_str(&response)?;
            if msg["ok"] != true {
                let error = msg["error"].as_str().unwrap_or("remote_error");
                if attempt < 2
                    && matches!(
                        error,
                        "unstable_window" | "window_moved" | "window_unavailable"
                    )
                {
                    thread::sleep(Duration::from_millis(40));
                    continue;
                }
                return Err(io::Error::other(error.to_owned()));
            }
            if msg["preview"] == true {
                return Err(io::Error::other("preview_only"));
            }
            let frame = msg["frame"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| io::Error::other("missing_frame"))?
                .to_owned();
            let image = match self.decoder.decode(&response) {
                Ok(image) => image,
                Err(error) => {
                    self.decoder.reset();
                    if attempt == 2 {
                        return Err(io::Error::other(error));
                    }
                    continue;
                }
            };
            self.token = Some(frame.clone());
            let delta = msg.get("control_delta");
            let control_bytes = delta
                .or_else(|| msg.get("controls"))
                .map(serde_json::to_vec)
                .transpose()?
                .map_or(0, |v| v.len());
            let stats = json!({
                "kind":image.kind, "seq":image.seq, "lossless":true,
                "ms":elapsed.as_secs_f64()*1000.0,"bytes":response.len(),
                "request":request_bytes,"metadata":msg.get("controls").is_some() || delta.is_some(),
                "control_base":base, "control_delta":delta.is_some(),"control_bytes":control_bytes,
                "control_upserts":msg["control_delta"]["upserts"].as_array().map_or(0,Vec::len),
                "control_removals":msg["control_delta"]["removals"].as_array().map_or(0,Vec::len),
                "reads":msg["reads"],"damage":msg["damage"],
                "video_bytes":serde_json::to_vec(&msg["video"])?.len()
            });
            return Ok(Observation {
                frame,
                image,
                stats,
            });
        }
        Err(io::Error::other("unstable_window"))
    }

    fn wait_options(args: &Value) -> Result<(u64, u64), &'static str> {
        let valid = |v: &Value| {
            v.as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 1024)
        };
        let Some(timeout) = args
            .get("timeout_ms")
            .map_or(Some(2000), Value::as_u64)
            .filter(|n| (1..=5000).contains(n))
        else {
            return Err("invalid_timeout");
        };
        let Some(stable_ms) = args
            .get("stable_ms")
            .map_or(Some(0), Value::as_u64)
            .filter(|&ms| ms < timeout && ms <= 1000)
        else {
            return Err("invalid_stability");
        };
        if !valid(&args["name"])
            || args.get("role").is_some_and(|r| !valid(r))
            || args.as_object().is_none_or(|map| {
                map.keys().any(|k| {
                    !matches!(
                        k.as_str(),
                        "name" | "role" | "timeout_ms" | "region" | "stable_ms"
                    )
                })
            })
        {
            return Err("invalid_query");
        }
        Ok((timeout, stable_ms))
    }

    /// Send once and verify a newly enabled, unique result in the selected window.
    /// An unknown acknowledgement never authorizes replay.
    pub fn act_and_wait(&mut self, args: &Value) -> Value {
        let reject =
            |error: &str| json!({"ok":false,"verified":false,"acknowledged":false,"error":error});
        let (Some(frame), Some(id), Some(op)) = (
            args["frame"].as_str(),
            args["control_id"].as_str(),
            args["op"].as_str(),
        ) else {
            return reject("invalid_action");
        };
        if self.token.as_deref() != Some(frame) {
            return reject("expired_frame");
        }
        let expect = &args["expect"];
        if !(args["value"].is_null() || args["value"].is_string())
            || args.as_object().unwrap().keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "frame" | "control_id" | "op" | "value" | "expect"
                )
            })
            || expect.get("region").is_some()
        {
            return reject("invalid_arguments");
        }
        if let Err(error) = Self::wait_options(expect) {
            return reject(error);
        }
        if self
            .decoder
            .controls
            .as_array()
            .into_iter()
            .flatten()
            .any(|c| {
                c["enabled"] == true
                    && c["name"] == expect["name"]
                    && expect.get("role").is_none_or(|role| role == &c["role"])
            })
        {
            return reject("already_present");
        }
        let xid = self.decoder.window["xid"].clone();
        match self.act(frame, id, op, args["value"].as_str()) {
            Err(_) => {
                self.invalidate();
                return json!({"ok":false,"verified":false,"acknowledged":null,"outcome_unknown":true,"error":"unknown_outcome"});
            }
            Ok(reply) if reply["ok"] != true => {
                return reject(reply["error"].as_str().unwrap_or("action_failed"));
            }
            Ok(_) => {}
        }
        let mut result = self.wait_for(expect).unwrap_or_else(|_| {
            self.invalidate();
            json!({"ok":false,"error":"verification_unavailable"})
        });
        if result["ok"] == true && result["xid"] != xid {
            self.invalidate();
            result = json!({"ok":false,"error":"window_changed"});
        }
        result["acknowledged"] = json!(true);
        result["verified"] = result["ok"].clone();
        result
    }

    /// Poll locally so the planner does not receive an image on every tick.
    /// Return only a single enabled match and its fresh, single-use lease.
    pub fn wait_for(&mut self, args: &Value) -> io::Result<Value> {
        self.token = None;
        let (timeout, stable_ms) = match Self::wait_options(args) {
            Ok(pair) => pair,
            Err(error) => return Ok(json!({"ok":false,"error":error})),
        };
        let mut candidate: Option<(Instant, Value, Value)> = None;
        let start = Instant::now();
        let budget = Duration::from_millis(timeout);
        let mut polls = 0;
        let mut bytes = 0;
        while start.elapsed() < budget {
            let obs = self.observe()?;
            polls += 1;
            bytes += obs.stats["bytes"].as_u64().unwrap_or_default();
            self.token = None;
            if start.elapsed() > budget {
                break;
            }
            let Some(region) =
                region::Region::parse(args.get("region"), self.decoder.width, self.decoder.height)
            else {
                return Ok(json!({"ok":false,"error":"invalid_region"}));
            };
            let mut matches = obs
                .image
                .controls
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| {
                    c["name"] == args["name"]
                        && c["enabled"] == true
                        && c["id"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 1024)
                        && (args.get("region").is_none() || region.contains(c, &obs.image.window))
                        && args.get("role").is_none_or(|role| role == &c["role"])
                });
            if let Some(control) = matches.next() {
                if matches.next().is_some() {
                    return Ok(json!({"ok":false,"error":"ambiguous_control","polls":polls}));
                }
                // Count only consecutive identical samples, including all control metadata.
                // An observation can wait for settling. A write must never be retried here.
                if stable_ms > 0
                    && (obs.image.kind != "same"
                        || candidate.as_ref().is_none_or(|(_, w, c)| {
                            w != &obs.image.window || c != &obs.image.controls
                        }))
                {
                    candidate = Some((
                        Instant::now(),
                        obs.image.window.clone(),
                        obs.image.controls.clone(),
                    ));
                }
                if stable_ms == 0
                    || candidate
                        .as_ref()
                        .is_some_and(|(at, _, _)| at.elapsed() >= Duration::from_millis(stable_ms))
                {
                    self.token = Some(obs.frame.clone());
                    return Ok(json!({"ok":true,"control":control,"frame":obs.frame,
                        "xid":obs.image.window["xid"],"polls":polls,"bytes":bytes,"ms":start.elapsed().as_millis()}));
                }
            } else {
                candidate = None;
            }
            thread::sleep(Duration::from_millis(80).min(budget.saturating_sub(start.elapsed())));
        }
        Ok(json!({"ok":false,"error":"wait_timeout","polls":polls,"bytes":bytes}))
    }

    /// Only the last observation can authorize a write. The remote additionally
    /// verifies the pixels, control state, window pin and write permissions.
    pub fn act(
        &mut self,
        frame: &str,
        control_id: &str,
        op: &str,
        value: Option<&str>,
    ) -> io::Result<Value> {
        if self.token.take().as_deref() != Some(frame) {
            return Ok(json!({"ok":false,"error":"expired_frame"}));
        }
        // Never downgrade a verification into a write on a legacy host.
        let verify = self.local.is_some() && op == "verify_text" && value.is_some();
        let permission = if verify { "set_text" } else { op };
        if !(verify || matches!((op, value), ("invoke", None) | ("set_text", Some(_))))
            || control_id.is_empty()
            || !self.decoder.controls.as_array().is_some_and(|rows| {
                rows.iter().any(|c| {
                    c["id"] == control_id
                        && c["enabled"] == true
                        && c["actions"]
                            .as_array()
                            .is_some_and(|ops| ops.iter().any(|v| v == permission))
                })
            })
        {
            return Ok(json!({"ok":false,"error":"invalid_action"}));
        }
        if value.is_some_and(|v| {
            v.is_empty() || v.chars().count() > 256 || v.chars().any(char::is_control)
        }) {
            return Ok(json!({"ok":false,"error":"invalid_text"}));
        }
        self.command(json!({"op":op,"frame":frame,"id":control_id,"value":value}))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn controls_only_no_decoder_or_replay() {
        let (local, remote) = UnixStream::pair().unwrap();
        let mut agent = Agent::new(local).unwrap();
        let handle = thread::spawn(move || {
            let mut socket = BufReader::new(remote);
            let mut line = String::new();
            socket.read_line(&mut line).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                json!({"op":"live","controls_only":true})
            );
            let response = json!({"ok":true,"controls_only":true,"frame":"one",
                "window":{"title":"A","xid":1,"rect":[0,0,1,1]},
                "controls":[{"id":"c0","enabled":true,"actions":["invoke"]}]});
            writeln!(socket.get_mut(), "{response}").unwrap();
            line.clear();
            socket.read_line(&mut line).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap()["frame"],
                "one"
            );
            writeln!(socket.get_mut(), "{}", json!({"ok":true})).unwrap();
        });
        let meta = agent.observe_controls().unwrap();
        assert_eq!(meta["stats"]["video_bytes"], 0);
        assert_eq!(agent.decoder.seq, 0);
        assert!(agent.act("one", "c0", "invoke", None).unwrap()["ok"] == true);
        assert_eq!(
            agent.act("one", "c0", "invoke", None).unwrap()["error"],
            "expired_frame"
        );
        handle.join().unwrap();
    }

    #[test]
    fn inspect_unique_title_no_focus_or_writes() {
        let (local, remote) = UnixStream::pair().unwrap();
        let mut agent = Agent::new(local).unwrap();
        let handle = thread::spawn(move || {
            let mut socket = BufReader::new(remote);
            let mut exchange = |request: Value, response: Value| {
                let mut line = String::new();
                socket.read_line(&mut line).unwrap();
                assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), request);
                writeln!(socket.get_mut(), "{response}").unwrap();
            };
            let w = json!({"title":"Lab","xid":5,"pid":12,"rect":[0,0,20,20]});
            for key in ["none", "title", "pid", "xid"] {
                exchange(
                    json!({"op":"list_windows"}),
                    json!({"ok":true,"windows":[w]}),
                );
                exchange(json!({"op":"select_window","xid":5}), json!({"ok":true}));
                let mut actual = w.clone();
                if key != "none" {
                    actual[key] = if key == "title" {
                        json!("Other")
                    } else {
                        json!(7)
                    };
                }
                exchange(
                    json!({"op":"live","controls_only":true}),
                    json!({"ok":true,"controls_only":true,"frame":"one","window":actual,"controls":[]}),
                );
            }
            for windows in [json!([w, w]), json!([])] {
                exchange(
                    json!({"op":"list_windows"}),
                    json!({"ok":true,"windows":windows}),
                );
            }
        });
        assert_eq!(agent.inspect_window("Lab").unwrap()["frame"], "one");
        assert!(agent.token.is_some());
        for error in [
            "target_changed",
            "target_changed",
            "target_changed",
            "ambiguous_window",
            "window_not_found",
            "invalid_title",
        ] {
            let title = if error == "invalid_title" { " " } else { "Lab" };
            assert_eq!(agent.inspect_window(title).unwrap()["error"], error);
            assert!(agent.token.is_none());
        }
        handle.join().unwrap();
    }

    #[test]
    fn live_bases_and_window_changes() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use sha2::{Digest, Sha256};
        let (local, remote) = UnixStream::pair().unwrap();
        let mut agent = Agent::new(local).unwrap();
        let handle = thread::spawn(move || {
            let mut socket = BufReader::new(remote);
            let mut exchange = |request: Value, response: Value| {
                let mut line = String::new();
                socket.read_line(&mut line).unwrap();
                assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), request);
                writeln!(socket.get_mut(), "{response}").unwrap();
            };
            let pixel = [25u8, 50, 75];
            let mut png = Vec::new();
            let mut encoder = png::Encoder::new(&mut png, 1, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&pixel)
                .unwrap();
            let hash = format!("{:x}", Sha256::digest(pixel));
            let full = json!({"ok":true,"frame":"valid","window":{"title":"a","xid":5,"rect":[0,0,1,1]},"controls":[],
                "video":{"kind":"full","base":null,"seq":1,"size":[1,1],"blocks":[[0,0,STANDARD.encode(png)]],"sha256":hash}});
            let start = json!({"op":"live","base":null,"control_base":null});
            exchange(start.clone(), full.clone());
            exchange(
                json!({"op":"list_windows"}),
                json!({"ok":true,"windows":[{"xid":5}]}),
            );
            exchange(
                json!({"op":"live","base":1,"control_base":1}),
                json!({"ok":true,"frame":"valid","control_delta":{"base":1,"upserts":[{"id":"b"}],"removals":[],"order":["b"]},"video":{"kind":"same","seq":2,"base":1,"size":[1,1],"blocks":[],"sha256":hash}}),
            );
            exchange(json!({"op":"select_window","xid":5}), json!({"ok":true}));
            exchange(start.clone(), full.clone());
            exchange(
                json!({"op":"focus_window"}),
                json!({"ok":false,"error":"read_only"}),
            );
            exchange(start, full);
            let controls = json!([
                {"name":"Save","id":"1","role":"button","enabled":true},
                {"name":"Save","id":"2","role":"label","enabled":true},
                {"name":"Save","id":"3","role":"button","enabled":false}
            ]);
            for base in 1..=5 {
                let mut controls = controls.clone();
                if base >= 4 {
                    controls[0]["focused"] = json!(true)
                }
                exchange(
                    json!({"op":"live","base":base,"control_base":base}),
                    json!({"ok":true,"frame":"fresh","window":{"title":"a","xid":5,"rect":[0,0,1,1]},
                        "controls":controls, "video":{"kind":"same","seq":base+1,"base":base,"size":[1,1],"blocks":[],"sha256":hash}}),
                );
            }
        });
        assert_eq!(agent.select_window(0).unwrap()["ok"], false);
        let first = agent.observe().unwrap();
        assert!(first.stats["control_base"].is_null());
        assert_eq!(agent.list_windows().unwrap()["windows"][0]["xid"], 5);
        let second = agent.observe().unwrap();
        assert_eq!(second.stats["control_base"], 1);
        assert_eq!(second.stats["control_delta"], true);
        assert_eq!(second.stats["control_upserts"], 1);
        assert_eq!(second.image.controls[0]["id"], "b");
        assert_eq!(agent.select_window(5).unwrap()["ok"], true);
        assert_eq!(
            agent.act("valid", "a", "invoke", None).unwrap()["error"],
            "expired_frame"
        );
        agent.observe().unwrap();
        assert_eq!(agent.focus_window().unwrap()["error"], "read_only");
        assert_eq!(
            agent.act("valid", "a", "invoke", None).unwrap()["error"],
            "expired_frame"
        );
        agent.observe().unwrap();
        let ambiguous = agent.wait_for(&json!({"name":"Save"})).unwrap();
        assert_eq!(ambiguous["error"], "ambiguous_control");
        assert!(agent.token.is_none());
        let unique = agent
            .wait_for(&json!({"name":"Save","role":"button"}))
            .unwrap();
        assert_eq!(unique["control"]["id"], "1");
        assert_eq!(unique["frame"], "fresh");
        assert_eq!(
            agent
                .wait_for(&json!({"name":"Save","stable_ms":10,"timeout_ms":10}))
                .unwrap()["error"],
            "invalid_stability"
        );
        let settled = agent
            .wait_for(&json!({"name":"Save","role":"button","stable_ms":50}))
            .unwrap();
        assert_eq!(settled["polls"], 3);
        assert_eq!(settled["control"]["focused"], true);
        assert_eq!(
            agent.wait_for(&json!({"name":"x","timeout_ms":0})).unwrap()["error"],
            "invalid_timeout"
        );
        assert!(agent.token.is_none());
        handle.join().unwrap();
    }

    #[test]
    fn verification_never_resends_even_when_the_reply_is_lost() {
        for acknowledged in [false, true] {
            let (local, remote) = UnixStream::pair().unwrap();
            let mut agent = Agent::new(local).unwrap();
            agent.decoder.controls =
                json!([{"id":"b","name":"Apply","actions":["invoke"],"enabled":true}]);
            agent.token = Some("ticket".into());
            let mut query =
                json!({"frame":"ticket","op":"invoke","control_id":"b","expect":{"name":"Apply"}});
            assert_eq!(agent.act_and_wait(&query)["error"], "already_present");
            query["expect"] = json!({"name":"Success","stable_ms":50,"timeout_ms":10});
            assert_eq!(agent.act_and_wait(&query)["error"], "invalid_stability");
            query["expect"] = json!({"name":"Success","unknown":true});
            assert_eq!(agent.act_and_wait(&query)["error"], "invalid_query");
            query["expect"] = json!({"name":"Success"});
            let handle = thread::spawn(move || {
                let mut reader = BufReader::new(remote);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&line).unwrap()["op"],
                    "invoke"
                );
                if acknowledged {
                    writeln!(reader.get_mut(), "{}", json!({"ok":true})).unwrap();
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["op"], "live");
                }
            });
            let result = agent.act_and_wait(&query);
            assert_eq!(result["verified"], false);
            if acknowledged {
                assert_eq!(result["acknowledged"], true);
                assert_eq!(result["error"], "verification_unavailable");
            } else {
                assert!(result["acknowledged"].is_null());
                assert_eq!(result["outcome_unknown"], true);
            }
            assert_eq!(agent.act_and_wait(&query)["error"], "expired_frame");
            handle.join().unwrap();
        }
    }

    #[test]
    fn replay_and_wrong_control_never_reach_the_wire() {
        let (local, remote) = UnixStream::pair().unwrap();
        let mut agent = Agent::new(local).unwrap();
        agent.decoder.controls = json!([{"id":"a","enabled":true,"actions":["set_text"]}]);
        agent.token = Some("current".into());
        assert_eq!(
            agent.act("current", "b", "set_text", Some("bad")).unwrap()["error"],
            "invalid_action"
        );
        assert_eq!(
            agent.act("current", "a", "set_text", Some("ok")).unwrap()["error"],
            "expired_frame"
        );
        let handle = thread::spawn(move || {
            let mut reader = BufReader::new(remote);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                json!({"op":"set_text","value":"42","frame":"next","id":"a"})
            );
            reader.get_mut().write_all(b"{\"ok\":true}\n").unwrap();
        });
        agent.token = Some("next".into());
        assert_eq!(
            agent.act("next", "a", "set_text", Some("42")).unwrap()["ok"],
            true
        );
        assert_eq!(
            agent.act("next", "a", "set_text", Some("42")).unwrap()["error"],
            "expired_frame"
        );
        handle.join().unwrap();
    }
}
