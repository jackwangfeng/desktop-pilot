//! One passive, latest-value subscription per authorized desktop connection.
//! Only the ordered session worker touches the decoder. No input tokens here.
use super::*;

pub const CHANNELS: &[&str] = &["video", "keyframes", "controls", "ocr", "events", "state"];

#[derive(Default)]
pub(super) struct Subscription {
    observer: Option<observer::Observer>,
    channels: Vec<String>,
    fps: u64,
    delivered: Option<Instant>,
    last_seq: u64,
    size: (usize, usize),
    digest: String,
    video: Vec<u8>,
    controls: Value,
    sent_controls: Option<Value>,
    inspected: Option<Instant>,
    controls_seq: u64,
    observed: bool,
    started: Option<Instant>,
}

impl Subscription {
    fn parse(q: &Value) -> Result<Self, &'static str> {
        if q.as_object().is_none_or(|m| {
            m.keys()
                .any(|k| !matches!(&**k, "op" | "streams" | "max_fps"))
        }) {
            return Err("invalid_arguments");
        }
        let channels: Vec<String> =
            serde_json::from_value(q["streams"].clone()).map_err(|_| "invalid_streams")?;
        if channels.is_empty()
            || channels.len() > CHANNELS.len()
            || channels
                .iter()
                .enumerate()
                .any(|(i, c)| !CHANNELS.contains(&c.as_str()) || channels[..i].contains(c))
        {
            return Err("invalid_streams");
        }
        let mut s = Self {
            channels,
            started: Some(Instant::now()),
            ..Default::default()
        };
        if s.has("video") && s.has("keyframes") {
            return Err("choose_one_image_stream");
        }
        if !cfg!(target_os = "linux") && s.has("ocr") {
            return Err("ocr_unavailable");
        }
        s.fps = match q.get("max_fps") {
            None => 2,
            Some(v) => v
                .as_u64()
                .filter(|n| (1..=15).contains(n))
                .ok_or("invalid_fps")?,
        };
        Ok(s)
    }
    fn has(&self, name: &str) -> bool {
        self.channels.iter().any(|c| c == name)
    }
    pub fn interval(&self, adaptive: Duration) -> Duration {
        if self.observer.is_some() {
            return if self.has("controls") {
                Duration::from_secs(1)
            } else {
                HEARTBEAT
            };
        }
        let cap = Duration::from_millis(1000u64.div_ceil(self.fps));
        if self.has("video") {
            cap
        } else {
            adaptive.max(cap)
        }
    }
    pub fn inspect(&self) -> bool {
        self.has("controls")
            && self
                .inspected
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
    }
    pub fn observe(&mut self, f: &Frame, inspect: bool, writable: bool, changed: bool) {
        self.observed = true;
        if changed && !inspect {
            self.controls = Value::Null;
            self.inspected = None;
            self.controls_seq = f.seq;
        }
        if self.has("controls") && (inspect || !writable) {
            self.controls = if writable && f.focus_epoch.is_some() && f.controls.is_array() {
                f.controls.clone()
            } else {
                Value::Null
            };
            self.inspected = Some(Instant::now());
            self.controls_seq = f.seq;
        }
    }
    fn controls_delta(&mut self, out: &mut Value) {
        out["controls_seq"] = json!(self.controls_seq);
        out["controls_partial"] = json!(
            self.controls
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["partial"] == true))
        );
        let now = &self.controls;
        if let (Some(old), Some(rows)) = (
            self.sent_controls.as_ref().and_then(Value::as_array),
            now.as_array(),
        ) {
            let upserts: Vec<_> = rows.iter().filter(|r| !old.contains(*r)).collect();
            let removals: Vec<_> = old
                .iter()
                .filter(|o| !rows.iter().any(|r| r["id"] == o["id"]))
                .map(|r| &r["id"])
                .collect();
            let order: Vec<_> = rows.iter().map(|r| &r["id"]).collect();
            out["control_delta"] =
                json!({"base":self.last_seq,"upserts":upserts,"removals":removals,"order":order});
        } else {
            out["controls"] = now.clone();
        }
        self.sent_controls = Some(now.clone());
    }
    fn sample(
        &mut self,
        d: &crate::Decoder,
        m: &mut perception::Monitor,
        reset: bool,
        runtime: &runtime::Runtime,
    ) -> Result<Value, &'static str> {
        let min = Duration::from_millis(1000u64.div_ceil(self.fps));
        let left = self
            .delivered
            .map_or(Duration::ZERO, |t| min.saturating_sub(t.elapsed()));
        if !left.is_zero() {
            return Ok(json!({"ok":true,"ready":false,"retry_ms":left.as_millis()+1}));
        }
        let image = self.observer.as_ref().map(|o| o.latest()).transpose()?;
        let (seq, width, height, rgb, digest) = match &image {
            Some(frame) => (
                frame.seq,
                frame.width,
                frame.height,
                frame.rgb.as_slice(),
                frame.digest.as_str(),
            ),
            None => (
                d.seq,
                d.width,
                d.height,
                d.rgb.as_slice(),
                d.digest.as_str(),
            ),
        };
        let size = (width, height);
        let full = reset || self.size != size || self.last_seq == 0;
        if full {
            self.sent_controls = None;
        }
        let mut out = json!({"ok":true,"ready":true,"seq":seq,"size":[width,height],"streams":self.channels,
            "elapsed_ms":self.started.unwrap().elapsed().as_millis(),"next":"Observation only. Use look before acting. Historical events are not receipts."});
        if let Some(frame) = &image {
            out["capture"] = json!({"mode":"parallel","age_ms":frame.at.elapsed().as_millis(),"controller_seq":d.seq});
        } else {
            out["capture"] = json!({"mode":"single"});
        }
        if self.has("state") {
            out["state"] = runtime.snapshot();
        }

        if self.has("events") || self.has("ocr") {
            let mut history = json!({});
            if let Some(frame) = &image {
                history = frame.history.clone();
                let mut control_history = json!({});
                m.report(&mut control_history);
                let mut recent = history["recent_events"]
                    .take()
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                for event in &mut recent {
                    event["lane"] = json!("observer");
                    event["age_ms"] = json!(
                        event["age_ms"].as_u64().unwrap_or(0)
                            + frame.at.elapsed().as_millis() as u64
                    );
                }
                for mut event in control_history["recent_events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v["kind"] == "controls_changed")
                    .cloned()
                {
                    event["lane"] = json!("controller");
                    recent.push(event);
                }
                recent.sort_by_key(|v| std::cmp::Reverse(v["age_ms"].as_u64().unwrap_or(0)));
                history["recent_events"] = Value::Array(recent);
            } else {
                m.report(&mut history);
            }
            let events = history["recent_events"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if self.has("ocr") {
                out["ocr"] = Value::Array(
                    events
                        .iter()
                        .filter(|e| e.get("signal").is_some())
                        .cloned()
                        .collect(),
                );
            }
            if self.has("events") {
                out["events"] = Value::Array(
                    events
                        .into_iter()
                        .map(|mut e| {
                            e.as_object_mut().unwrap().remove("signal");
                            e
                        })
                        .collect(),
                );
            }
        }
        let video = self.has("video");
        if video || self.has("keyframes") {
            let rect = if full {
                Some([0, 0, width, height])
            } else if digest == self.digest {
                None
            } else if video {
                diff(&self.video, rgb, width, height)
            } else {
                Some([0, 0, width, height])
            };
            if let Some(bounds) = rect {
                out["png_base64"] = json!(encode(rgb, width, bounds)?);
                let patch = bounds != [0, 0, width, height];
                out["image"] = json!({"kind":if patch{"patch"}else{"full"},"region":bounds,"base":patch.then_some(self.last_seq)});
            } else {
                out["image"] = json!({"kind":"same","base":self.last_seq});
            }
            if video && rect.is_some() {
                self.video.clear();
                self.video.extend_from_slice(rgb);
            }
            self.digest.clear();
            self.digest.push_str(digest);
        }
        if self.has("controls") {
            self.controls_delta(&mut out);
        }
        self.size = size;
        self.last_seq = seq;
        self.delivered = Some(Instant::now());
        Ok(out)
    }
}

// Return a standalone PNG without advancing the normal video or controls bases.
pub(super) fn peek(tap: &observer::Tap, last: &mut Option<Instant>) -> Result<Value, &'static str> {
    let (frame, fps) = tap.read()?;
    if let Some(t) = last {
        let left = Duration::from_millis(1000u64.div_ceil(fps)).saturating_sub(t.elapsed());
        if !left.is_zero() {
            return Ok(json!({"ok":true,"ready":false,"retry_ms":left.as_millis()+1}));
        }
    }
    let region = [0, 0, frame.width, frame.height];
    let png = encode(&frame.rgb, frame.width, region)?;
    *last = Some(Instant::now());
    Ok(
        json!({"ok":true,"ready":true,"seq":frame.seq,"size":[frame.width,frame.height],"capture":{"mode":"parallel","age_ms":frame.at.elapsed().as_millis()},
        "image":{"kind":"full","region":region},"png_base64":png}),
    )
}

fn diff(prev: &[u8], next: &[u8], w: usize, h: usize) -> Option<[usize; 4]> {
    if prev.len() != next.len() {
        return Some([0, 0, w, h]);
    }
    let (mut l, mut t, mut r, mut b) = (w, h, 0, 0);
    for (y, (a, c)) in prev
        .chunks_exact(w * 3)
        .zip(next.chunks_exact(w * 3))
        .enumerate()
    {
        if a == c {
            continue;
        }
        t = t.min(y);
        b = y + 1;
        l = l.min(a.iter().zip(c).position(|(x, y)| x != y).unwrap() / 3);
        r = r.max(w - a.iter().zip(c).rev().position(|(x, y)| x != y).unwrap() / 3);
    }
    if l >= r {
        None
    } else {
        Some([l, t, r - l, b - t])
    }
}

pub(super) fn encode(
    rgb: &[u8],
    stride: usize,
    [x, y, w, h]: [usize; 4],
) -> Result<String, &'static str> {
    let mut bytes = Vec::new();
    let mut enc = png::Encoder::new(&mut bytes, w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut pixels = Vec::with_capacity(w * h * 3);
    for row in y..y + h {
        let i = (row * stride + x) * 3;
        pixels.extend_from_slice(&rgb[i..i + w * 3]);
    }
    enc.write_header()
        .and_then(|mut writer| {
            writer.write_image_data(&pixels)?;
            writer.finish()
        })
        .map_err(|_| "encode_failed")?;
    Ok(STANDARD.encode(bytes))
}

impl State {
    pub(super) fn observer_error(&self) -> Option<&'static str> {
        let observer = self.subscription.as_ref()?.observer.as_ref()?;
        match observer.latest() {
            Err(_) => Some("observer_lost"),
            Ok(frame) if frame.alert => Some("inspect_alert"),
            Ok(_) => None,
        }
    }
    pub(super) fn stream_command(&mut self, q: &Value) -> Value {
        match q["op"].as_str() {
            Some("subscribe") => {
                let mut next = match Subscription::parse(q) {
                    Ok(s) => s,
                    Err(e) => return fail(e),
                };
                if self.monitor.is_none() {
                    let shot = self.command(json!({"op":"look"}));
                    if shot["ok"] != true {
                        return fail("observation_required");
                    }
                }
                if self.write
                    && !self.retired
                    && let Some(v) = self.viewer.as_ref().filter(|v| v.seats)
                    && ["video", "keyframes", "ocr", "events"]
                        .iter()
                        .any(|c| next.has(c))
                {
                    self.subscription = None;
                    match observer::Observer::new(v, next.fps) {
                        Ok(o) => next.observer = Some(o),
                        Err(e) => return fail(e),
                    }
                }
                let result = json!({"ok":true,"capture":if next.observer.is_some(){"parallel"}else{"single"},"streams":next.channels,"max_fps":next.fps,"next":"Read sample. Use reset=true to recover a missed base."});
                self.tap.bind(
                    next.observer
                        .as_ref()
                        .filter(|_| next.has("video") || next.has("keyframes"))
                        .map(|o| (o, next.fps)),
                );
                self.subscription = Some(next);
                result
            }
            Some("unsubscribe") if q == &json!({"op":"unsubscribe"}) => {
                self.tap.bind(None);
                self.subscription = None;
                json!({"ok":true,"subscribed":false})
            }
            Some("sample")
                if q.as_object()
                    .is_some_and(|o| o.keys().all(|k| matches!(&**k, "op" | "reset")))
                    && q.get("reset").is_none_or(Value::is_boolean) =>
            {
                let Some(s) = self.subscription.as_ref() else {
                    return fail("not_subscribed");
                };
                if !s.observed
                    || (q["reset"] == true && s.has("controls") && s.inspect())
                    || self.last_capture.elapsed() >= s.interval(Duration::from_millis(180))
                {
                    if let Err(reason) = self.heartbeat() {
                        self.disconnected();
                        return fail(reason);
                    }
                }
                let (Some(s), Some(m)) = (&mut self.subscription, &mut self.monitor) else {
                    return fail("not_subscribed");
                };
                s.sample(&self.client.decoder, m, q["reset"] == true, &self.runtime)
                    .unwrap_or_else(fail)
            }
            _ => fail("invalid_arguments"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn video_patch_includes_first_and_last_changed_pixels() {
        let old = vec![0; 4 * 6 * 3];
        let mut new = old.clone();
        assert_eq!(diff(&old, &new, 6, 4), None);
        new[(6 + 1) * 3 + 2] = 255;
        new[(2 * 6 + 4) * 3] = 22;
        let bounds = diff(&old, &new, 6, 4).unwrap();
        assert_eq!(bounds, [1, 1, 4, 2]);
        let png = STANDARD.decode(encode(&new, 6, bounds).unwrap()).unwrap();
        let mut reader = png::Decoder::new(io::Cursor::new(png)).read_info().unwrap();
        let mut pixels = vec![0; 24];
        reader.next_frame(&mut pixels).unwrap();
        assert_eq!(pixels[2], 255);
        assert_eq!(pixels[21], 22);
    }
    #[test]
    fn incremental_controls_follow_delivered_base() {
        let mut s = Subscription::default();
        let mut out = json!({});
        s.controls = json!([{"id":"c0"},{"id":"c1","enabled":false}]);
        s.controls_delta(&mut out);
        assert_eq!(out["controls"], s.controls);
        s.last_seq = 6;
        s.controls = json!([{"id":"c1","enabled":true}]);
        s.controls_delta(&mut out);
        assert_eq!(
            out["control_delta"],
            json!({"base":6,"upserts":[{"id":"c1","enabled":true}],"order":["c1"],"removals":["c0"]})
        );
    }
}
