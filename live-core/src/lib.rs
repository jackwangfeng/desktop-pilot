//! Per-connection live protocol shared by the Mac and X11 window adapters.
//! Only platform adapters read controls, capture pixels or issue native actions.
pub mod direct;
mod direct_ffi;
pub mod display;
mod encoder;
mod ffi;
mod transfer;
mod update;
#[cfg(windows)]
mod credentials;
pub use encoder::Encoder;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, &'static str>;
type Video<'a> = dyn FnMut(&str, bool) -> Option<String> + 'a;

struct Lease {
    token: String,
    issued: Instant,
    state: Value,
    image: Option<[u8; 32]>,
}

pub struct Session {
    writable: bool,
    encoder: Encoder,
    lease: Option<Lease>,
    // Actions consume a lease, but never the receiver's last confirmed image.
    control_base: Option<(u64, Value)>,
}

fn token() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "entropy_unavailable")?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

struct Sample<'a> {
    width: usize,
    height: usize,
    pixels: &'a [u8],
}

impl<'a> Sample<'a> {
    fn new(input: &Value, rgb: &'a [u8]) -> Result<Self> {
        let (w, h) = (
            input["width"].as_u64().unwrap_or(0),
            input["height"].as_u64().unwrap_or(0),
        );
        if !(1..=3840).contains(&w) || !(1..=2160).contains(&h) || rgb.len() != (w * h * 3) as usize
        {
            return Err("unsupported_window_size");
        }
        Ok(Self {
            width: w as usize,
            height: h as usize,
            pixels: rgb,
        })
    }
}

impl Session {
    pub fn new(writable: bool) -> Self {
        Self {
            writable,
            encoder: Encoder::default(),
            lease: None,
            control_base: None,
        }
    }
    pub fn reset(&mut self) {
        self.lease = None;
        self.control_base = None;
    }

    /// A focused edit may alternate between two caret phases. This hint only
    /// permits another sample. process still checks every pixel before a write.
    pub fn wait_for_caret(&self, req: &Value, state: &Value, rgb: &[u8]) -> bool {
        let Some(lease) = &self.lease else {
            return false;
        };
        self.writable
            && req["frame"].as_str() == Some(&lease.token)
            && lease.issued.elapsed() < Duration::from_secs(15)
            && *state == lease.state
            && state["controls"].as_array().is_some_and(|rows| {
                rows.iter().any(|r| {
                    r["focused"] == true && matches!(r["role"].as_str(), Some("text" | "text-area"))
                })
            })
            && lease
                .image
                .is_some_and(|expected| expected != <[u8; 32]>::from(Sha256::digest(rgb)))
    }

    /// Each call consumes the prior lease. Only an identical live observation
    /// may retain it so display polling cannot invalidate an in-flight decision.
    pub fn process(&mut self, input: &Value, rgb: &[u8], video: &mut Video<'_>) -> Result<Value> {
        let old = self.lease.take();
        let req = &input["request"];
        let op = req["op"].as_str().ok_or("bad_request")?;
        let base = req["base"].as_u64();
        let codecs: Vec<_> = req["codecs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| matches!(*s, "h264" | "hevc"))
            .map(str::to_owned)
            .collect();
        let sample = if !rgb.is_empty() || matches!(op, "live" | "encode") {
            Some(Sample::new(input, rgb)?)
        } else {
            None
        };
        if op == "encode" {
            self.control_base = None;
            if !input["state"].is_null() {
                return Err("bad_request");
            }
            let s = sample.ok_or("invalid_frame")?;
            #[cfg(any(windows, target_os = "macos"))]
            if req["fastDesktop"] == true {
                self.encoder.compact_preview = req["compactPreview"] == true;
                let packet = self.encoder.encode_motion(
                    s.pixels,
                    s.width,
                    s.height,
                    base,
                    req["motionCopy"] == true,
                    req["adaptiveMotion"] == true,
                    req["cacheBackground"] == true,
                    req["previewRepair"] == true,
                    serde_json::from_value(req["damage"].clone()).ok(),
                    (req["hardwarePreview"] == true).then_some(video),
                )?;
                return Ok(json!({"ok":true,"video":packet}));
            }
            let packet = self
                .encoder
                .encode(s.pixels, s.width, s.height, base, &codecs, video)?;
            return Ok(json!({"ok":true,"video":packet}));
        }
        let state = &input["state"];
        let controls = state["controls"].as_array().ok_or("invalid_state")?;
        if controls.len() > 512 {
            return Err("tree_limit");
        }
        let stable = if let Some(s) = &sample {
            let rect = &state["window"]["rect"];
            if rect[2].as_u64() != Some(s.width as u64) || rect[3].as_u64() != Some(s.height as u64)
            {
                return Err("unstable_window");
            }
            let after = &input["after"];
            if after["window"] != state["window"] {
                return Err("unstable_window");
            }
            after == state
        } else {
            true
        };
        if !stable && (op != "live" || codecs.is_empty()) {
            return Err("unstable_window");
        }
        let image = sample.as_ref().map(|s| Sha256::digest(s.pixels).into());
        if !matches!(op, "live" | "observe") {
            if !self.writable {
                return Err("read_only");
            }
            let prev = old.ok_or("expired_frame")?;
            if req["frame"].as_str() != Some(prev.token.as_str())
                || prev.issued.elapsed() >= Duration::from_secs(15)
            {
                return Err("expired_frame");
            }
            if prev.state != *state {
                return Err("stale_controls");
            }
            if prev.image != image {
                return Err("stale_image");
            }
            return authorize(req, op, controls);
        }
        if op == "observe" && sample.is_some() {
            return Err("bad_request");
        }
        // Keep pixel-backed action leases even when no pixels are sent. A
        // controls-only read cannot acknowledge or advance a decoder baseline.
        if op == "live" && req["controls_only"] == true {
            if !stable {
                return Err("unstable_window");
            }
            self.control_base = None;
            let frame = token()?;
            self.lease = Some(Lease {
                token: frame.clone(),
                issued: Instant::now(),
                state: state.clone(),
                image,
            });
            return Ok(json!({"ok":true, "controls_only":true, "frame":frame,
                "window":state["window"], "controls":controls}));
        }
        let mut out = json!({"ok":true});
        let mut reuse = false;
        let mut preview = false;
        if let Some(s) = sample {
            let packet = self
                .encoder
                .encode(s.pixels, s.width, s.height, base, &codecs, video)?;
            preview = !stable || matches!(packet["kind"].as_str(), Some("h264" | "hevc"));
            reuse = packet["kind"] == "same"
                && old.as_ref().is_some_and(|prev| {
                    prev.state == *state
                        && prev.image == image
                        && prev.issued.elapsed() < Duration::from_secs(14)
                });
            out["video"] = packet;
            out["reads"] = input["reads"].clone();
            out["damage"] = input["damage"].clone();
        }
        if preview {
            self.control_base = None;
            out["controls"] = json!([]);
            out["window"] = state["window"].clone();
            out["frame"] = Value::String(token()?);
            out["preview"] = Value::Bool(true);
            return Ok(out);
        }
        let mut needs_full = !reuse;
        if op == "live" {
            let previous = self.control_base.take();
            if let Some(ack) = req.get("control_base") {
                needs_full = true;
                if let Some((seq, prior)) = previous
                    && ack.as_u64() == Some(seq)
                    && base == Some(seq)
                    && out["video"]["base"] == seq
                    && out["video"]["kind"] != "full"
                    && prior["window"] == state["window"]
                {
                    if prior["controls"] == state["controls"] {
                        needs_full = false;
                    } else if let Some(delta) =
                        control_delta(seq, &prior["controls"], controls, state)
                    {
                        out["control_delta"] = delta;
                        needs_full = false;
                    }
                }
                self.control_base = Some((self.encoder.seq(), state.clone()));
            }
        }
        if needs_full {
            out["controls"] = state["controls"].clone();
            out["window"] = state["window"].clone();
        }
        let lease = if reuse {
            old.ok_or("expired_frame")?
        } else {
            Lease {
                token: token()?,
                issued: Instant::now(),
                state: state.clone(),
                image,
            }
        };
        out["frame"] = Value::String(lease.token.clone());
        self.lease = Some(lease);
        Ok(out)
    }
}

// A missing or ambiguous ID is valid for an old full-only sender but cannot
// identify an incremental operation. Fall back to the complete snapshot.
fn control_delta(base: u64, prior: &Value, current: &[Value], state: &Value) -> Option<Value> {
    fn id(item: &Value) -> Option<&str> {
        item["id"].as_str().filter(|key| !key.is_empty())
    }
    let old = prior.as_array()?;
    let mut lookup = HashMap::with_capacity(old.len());
    let mut original = Vec::with_capacity(old.len());
    for item in old {
        let key = id(item)?;
        if lookup.insert(key, item).is_some() {
            return None;
        }
        original.push(key);
    }
    let mut present = HashSet::with_capacity(current.len());
    let mut order = Vec::with_capacity(current.len());
    let mut upserts = Vec::new();
    for item in current {
        let key = id(item)?;
        if !present.insert(key) {
            return None;
        }
        order.push(key);
        if lookup.get(key).copied() != Some(item) {
            upserts.push(item);
        }
    }
    let removals: Vec<_> = original
        .iter()
        .copied()
        .filter(|key| !present.contains(key))
        .collect();
    let mut delta = json!({"base":base,"upserts":upserts,"removals":removals});
    if original != order {
        delta["order"] = json!(order);
    }
    let full = json!({"window":state["window"],"controls":current});
    let cost = serde_json::to_vec(&delta).ok()?.len() + r#"{"control_delta":}"#.len();
    (cost < serde_json::to_vec(&full).ok()?.len()).then_some(delta)
}

fn authorize(req: &Value, op: &str, controls: &[Value]) -> Result<Value> {
    let id = req["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("invalid_action")?;
    let mut candidates = controls.iter().filter(|c| c["id"] == id);
    let item = candidates.next().ok_or("invalid_action")?;
    if candidates.next().is_some()
        || item["enabled"] != true
        || !item["actions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == op))
    {
        return Err("invalid_action");
    }
    match op {
        "invoke" if req["value"].is_null() => {}
        "set_text" => {
            let text = req["value"].as_str().ok_or("invalid_text")?;
            if text.is_empty() || text.chars().count() > 256 || text.chars().any(char::is_control) {
                return Err("invalid_text");
            }
        }
        _ => return Err("invalid_action"),
    }
    Ok(json!({"ok":true,"execute":true,"id":id,"op":op,"value":req["value"]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observe(session: &mut Session) -> Value {
        let state = json!({"window":{"rect":[0,0,1,1]},"controls":[{"id":"ok","actions":["invoke"],"enabled":true}]});
        let mut input =
            json!({"request":{"op":"live"},"state":state,"after":state,"width":1,"height":1});
        let frame = session.process(&input, &[0; 3], &mut |_, _| None).unwrap();
        input["request"] = json!({"op":"invoke","id":"ok","frame":frame["frame"]});
        input
    }

    #[test]
    fn action_requires_fresh_matching_pixels_and_single_use() {
        let mut s = Session::new(true);
        let req = observe(&mut s);
        s.lease.as_mut().unwrap().issued -= Duration::from_secs(16);
        assert_eq!(
            s.process(&req, &[0; 3], &mut |_, _| None),
            Err("expired_frame")
        );
        let req = observe(&mut s);
        assert_eq!(
            s.process(&req, &[1; 3], &mut |_, _| None),
            Err("stale_image")
        );
        let req = observe(&mut s);
        assert_eq!(
            s.process(&req, &[0; 3], &mut |_, _| None).unwrap()["execute"],
            true
        );
        assert_eq!(
            s.process(&req, &[0; 3], &mut |_, _| None),
            Err("expired_frame")
        );
    }

    #[test]
    fn controls_only_keeps_pixel_checks_without_advancing_video() {
        let mut s = Session::new(true);
        let mut input = observe(&mut s);
        let read = json!({"op":"live","controls_only":true});
        input["request"] = read.clone();
        let frame = s.process(&input, &[0; 3], &mut |_, _| panic!()).unwrap();
        assert!(frame.get("video").is_none());
        assert_eq!(frame["controls"], input["state"]["controls"]);
        assert_eq!(s.encoder.seq(), 1);
        input["request"] = json!({"op":"invoke","id":"ok","frame":frame["frame"]});
        assert_eq!(
            s.process(&input, &[1; 3], &mut |_, _| None),
            Err("stale_image")
        );
        assert_eq!(
            s.process(&input, &[0; 3], &mut |_, _| None),
            Err("expired_frame")
        );
        input["request"] = read;
        input["after"]["controls"][0]["enabled"] = json!(false);
        assert_eq!(
            s.process(&input, &[0; 3], &mut |_, _| None),
            Err("unstable_window")
        );
        input["after"] = input["state"].clone();
        let frame = s.process(&input, &[0; 3], &mut |_, _| None).unwrap();
        input["request"] = json!({"op":"invoke","id":"ok","frame":frame["frame"]});
        assert_eq!(
            s.process(&input, &[0; 3], &mut |_, _| None).unwrap()["execute"],
            true
        );
        assert_eq!(
            s.process(&input, &[0; 3], &mut |_, _| None),
            Err("expired_frame")
        );
    }

    #[test]
    fn caret_wait_never_authorizes_changed_pixels() {
        let mut s = Session::new(true);
        let mut input = observe(&mut s);
        input["state"]["controls"][0]["role"] = json!("text");
        input["state"]["controls"][0]["focused"] = json!(true);
        input["after"] = input["state"].clone();
        input["request"] = json!({"op":"live"});
        let frame = s.process(&input, &[0; 3], &mut |_, _| None).unwrap();
        input["request"] = json!({"op":"invoke","id":"ok","frame":frame["frame"]});
        assert!(s.wait_for_caret(&input["request"], &input["state"], &[1; 3]));
        assert!(!s.wait_for_caret(&input["request"], &input["state"], &[0; 3]));
        assert_eq!(
            s.process(&input, &[1; 3], &mut |_, _| None),
            Err("stale_image")
        );
        assert!(!s.wait_for_caret(&input["request"], &input["state"], &[1; 3]));
    }

    #[test]
    fn read_only_blocks_actions() {
        let mut s = Session::new(false);
        let req = observe(&mut s);
        assert_eq!(s.process(&req, &[0; 3], &mut |_, _| None), Err("read_only"));
    }

    fn poll(session: &mut Session, state: &Value, request: Value) -> Value {
        let input = json!({"request":request,"state":state,"after":state,"width":1,"height":1});
        session.process(&input, &[0; 3], &mut |_, _| None).unwrap()
    }

    #[test]
    fn metadata_is_independent_of_pixels_and_action_lease() {
        let mut session = Session::new(true);
        let mut state = json!({"window":{"xid":5,"title":"demo","rect":[0,0,1,1]},
            "controls":[{"id":"ok","name":"Apply","enabled":true,"actions":["invoke"]},
            {"id":"label","name":"before"},{"id":"other","name":"a long unmodified string"}]});
        let init = poll(
            &mut session,
            &state,
            json!({"op":"live","control_base":null}),
        );
        assert_eq!(init["controls"], state["controls"]);
        assert_eq!(
            poll(
                &mut session,
                &state,
                json!({"op":"invoke","id":"ok","frame":init["frame"]})
            )["execute"],
            true
        );
        state["controls"][1]["name"] = json!("after");
        let next = poll(
            &mut session,
            &state,
            json!({"op":"live","base":1,"control_base":1}),
        );
        assert_eq!(next["video"]["kind"], "same");
        assert_ne!(init["frame"], next["frame"]);
        assert_eq!(
            next["control_delta"],
            json!({"base":1,"upserts":[state["controls"][1]],"removals":[]})
        );
        assert!(next.get("controls").is_none());
        state["controls"] = json!([state["controls"][2],{"id":"new"},state["controls"][0]]);
        let changed = poll(
            &mut session,
            &state,
            json!({"op":"live","base":2,"control_base":2}),
        );
        assert_eq!(
            changed["control_delta"],
            json!({"base":2,"upserts":[{"id":"new"}],"removals":["label"],"order":["other","new","ok"]})
        );
        let same = poll(
            &mut session,
            &state,
            json!({"op":"live","base":3,"control_base":3}),
        );
        assert_eq!(same["frame"], changed["frame"]);
        assert!(same.get("controls").is_none() && same.get("control_delta").is_none());
        // An incorrect control base requires full controls even on a reused lease.
        let resync = poll(
            &mut session,
            &state,
            json!({"op":"live","base":4,"control_base":2}),
        );
        assert_eq!(resync["controls"], state["controls"]);
        state["window"]["xid"] = json!(8);
        let switch = poll(
            &mut session,
            &state,
            json!({"op":"live","base":5,"control_base":5}),
        );
        assert_eq!(switch["window"]["xid"], 8);
        assert_eq!(switch["controls"], state["controls"]);
        let dropped = poll(
            &mut session,
            &state,
            json!({"op":"live","base":null,"control_base":6}),
        );
        assert_eq!(dropped["video"]["kind"], "full");
        assert_eq!(dropped["controls"], state["controls"]);
        state["controls"][0]["name"] = json!("legacy");
        let legacy = poll(&mut session, &state, json!({"op":"live","base":7}));
        assert_eq!(legacy["controls"], state["controls"]);
        assert!(legacy.get("control_delta").is_none());
    }

    #[test]
    fn delta_requires_unique_ids_and_smaller_payload() {
        let state = json!({"window":{},"controls":[]});
        assert!(control_delta(1, &json!([{"id":"old"}]), &[], &state).is_none());
        assert!(control_delta(1, &json!([{"id":"x"},{"id":"x"}]), &[], &state).is_none());
        assert!(
            control_delta(
                1,
                &json!([]),
                &[json!({"id":"x"}), json!({"id":"x"})],
                &state
            )
            .is_none()
        );
    }
}
