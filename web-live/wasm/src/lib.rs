//! Lossless DesktopPilot receiver. One decoder per ordered connection.
#[cfg(not(target_arch = "wasm32"))]
pub mod agent;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;

fn audio_samples(msg: &Value) -> Option<Vec<u8>> {
    use std::io::Read;
    if msg["desktop"] != true {
        return None;
    }
    let parse = |v: &Value| {
        v.as_str()
            .filter(|s| s.len() <= 7680)
            .and_then(|s| STANDARD.decode(s).ok())
    };
    if let Some(delta) = msg.get("audioDelta") {
        if msg.get("audio").is_some() {
            return None;
        }
        let z = parse(delta)?;
        let mut bytes = Vec::new();
        flate2::read::ZlibDecoder::new(z.as_slice())
            .take(5761)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.is_empty() || bytes.len() > 5760 || !bytes.len().is_multiple_of(2) {
            return None;
        }
        let mut last = 0i16;
        for word in bytes.chunks_exact_mut(2) {
            last = last.wrapping_add(i16::from_le_bytes([word[0], word[1]]));
            word.copy_from_slice(&last.to_le_bytes());
        }
        Some(bytes)
    } else {
        parse(&msg["audio"]).filter(|pcm| pcm.len().is_multiple_of(2))
    }
}
const MAX_INPUT: usize = 32 * 1024 * 1024;

#[derive(Debug)]
pub struct Frame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub seq: u64,
    pub kind: String,
    pub title: String,
    pub window: Value,
    pub controls: Value,
    pub desktop: bool,
    pub cursor: Value,
    pub ime: bool,
    pub instant: bool,
    pub control: bool,
    pub input_ok: Option<bool>,
    pub audio: Option<Vec<u8>>,
    pub sound_modes: bool,
    pub copy_out: bool,
    pub copied: Option<String>,
    pub clipboard: bool,
    pub clip_text: Option<String>,
}

#[derive(Default)]
pub struct Decoder {
    seq: u64,
    width: usize,
    height: usize,
    rgb: Vec<u8>,
    rgba: Vec<u8>,
    digest: String,
    window: Value,
    controls: Value,
}

fn index(value: &Value) -> Result<usize, &'static str> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or("invalid_dimension")
}

fn paint(
    rgb: &mut [u8],
    width: usize,
    height: usize,
    full: bool,
    blocks: &[Value],
) -> Result<(), &'static str> {
    let mut remaining = width * height;
    for block in blocks {
        let [x, y, data] = block.as_array().ok_or("invalid_block")?.as_slice() else {
            return Err("invalid_block");
        };
        let (x, y) = (index(x)?, index(y)?);
        let payload = STANDARD
            .decode(data.as_str().ok_or("invalid_block")?)
            .map_err(|_| "invalid_base64")?;
        let mut decoder = png::Decoder::new(Cursor::new(payload));
        decoder.set_limits(png::Limits {
            bytes: 16 * 1024 * 1024,
        });
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        let mut reader = decoder.read_info().map_err(|_| "invalid_png")?;
        let info = reader.info();
        let (w, h) = (info.width as usize, info.height as usize);
        if info.color_type != png::ColorType::Rgb
            || info.bit_depth != png::BitDepth::Eight
            || info.animation_control.is_some()
            || w == 0
            || h == 0
            || w > width
            || h > height
            || x > width - w
            || y > height - h
            || w * h > remaining
            || (full && (w != width || h != height))
        {
            return Err("invalid_block");
        }
        remaining -= w * h;
        let mut pixels = vec![0; 3 * w * h];
        reader.next_frame(&mut pixels).map_err(|_| "invalid_png")?;
        reader.finish().map_err(|_| "invalid_png")?;
        for (row, line) in pixels.chunks_exact(w * 3).enumerate() {
            let start = ((y + row) * width + x) * 3;
            rgb[start..start + w * 3].copy_from_slice(line);
        }
    }
    Ok(())
}

fn apply_controls(previous: &Value, delta: &Value, seq: u64) -> Result<Value, &'static str> {
    const BAD: &str = "invalid_control_delta";
    if delta["base"].as_u64() != Some(seq) {
        return Err("resync_required");
    }
    let old = previous.as_array().ok_or("resync_required")?;
    let upserts = delta["upserts"].as_array().ok_or(BAD)?;
    let removals = delta["removals"].as_array().ok_or(BAD)?;
    if upserts.len() > 512 || removals.len() > old.len() {
        return Err(BAD);
    }
    let mut items = HashMap::with_capacity(old.len());
    let mut original = Vec::with_capacity(old.len());
    for item in old {
        let key = item["id"].as_str().ok_or(BAD)?;
        if key.is_empty() || items.insert(key, item).is_some() {
            return Err(BAD);
        }
        original.push(key);
    }
    let mut changed = HashSet::new();
    for id in removals {
        let key = id.as_str().ok_or(BAD)?;
        if !changed.insert(key) || items.remove(key).is_none() {
            return Err(BAD);
        }
    }
    for item in upserts {
        let key = item["id"].as_str().ok_or(BAD)?;
        if key.is_empty() || !changed.insert(key) {
            return Err(BAD);
        }
        items.insert(key, item);
    }
    if items.len() > 512 {
        return Err(BAD);
    }
    let order = if let Some(value) = delta.get("order") {
        let ids = value.as_array().ok_or(BAD)?;
        if ids.len() != items.len() {
            return Err(BAD);
        }
        ids.iter()
            .map(|id| id.as_str().ok_or(BAD))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        original
    };
    if order.len() != items.len() {
        return Err(BAD);
    }
    let mut result = Vec::with_capacity(order.len());
    for id in order {
        result.push(items.remove(id).ok_or(BAD)?.clone());
    }
    Ok(Value::Array(result))
}

impl Decoder {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn decode(&mut self, json: &str) -> Result<Frame, &'static str> {
        self.decode_frame(json, true)
    }

    // FFI reads decoder.rgba directly. Avoid copying 8 MiB just for metadata.
    fn decode_frame(&mut self, json: &str, copy_pixels: bool) -> Result<Frame, &'static str> {
        if json.len() > MAX_INPUT {
            return Err("input_too_large");
        }
        let msg: Value = serde_json::from_str(json).map_err(|_| "invalid_json")?;
        if msg["ok"] != true {
            return Err("remote_error");
        }
        let pkt = &msg["video"];
        let seq = pkt["seq"].as_u64().ok_or("invalid_sequence")?;
        if seq <= self.seq || seq > 9_007_199_254_740_991 {
            return Err("stale_sequence");
        }
        let [w, h] = pkt["size"].as_array().ok_or("invalid_size")?.as_slice() else {
            return Err("invalid_size");
        };
        let (width, height) = (index(w)?, index(h)?);
        if !(1..=2560).contains(&width) || !(1..=1600).contains(&height) {
            return Err("unsupported_window_size");
        }
        let kind = pkt["kind"].as_str().ok_or("invalid_kind")?;
        let blocks = pkt["blocks"].as_array().ok_or("invalid_blocks")?;
        match kind {
            "full" if pkt.get("base") == Some(&Value::Null) && blocks.len() == 1 => {}
            "same" | "patch" => {
                if self.seq == 0
                    || pkt["base"].as_u64() != Some(self.seq)
                    || seq != self.seq + 1
                    || (width, height) != (self.width, self.height)
                {
                    return Err("resync_required");
                }
                if (kind == "same" && !blocks.is_empty())
                    || (kind == "patch" && !(1..=32).contains(&blocks.len()))
                {
                    return Err("invalid_blocks");
                }
            }
            _ => return Err("invalid_kind"),
        }
        let (window, controls) = match (
            msg.get("window"),
            msg.get("controls"),
            msg.get("control_delta"),
        ) {
            (Some(win), Some(items), None) if items.as_array().is_some_and(|a| a.len() <= 512) => {
                (win.clone(), items.clone())
            }
            (None, None, Some(delta)) if kind != "full" => (
                self.window.clone(),
                apply_controls(&self.controls, delta, self.seq)?,
            ),
            (None, None, None) if kind != "full" && self.seq != 0 && seq == self.seq + 1 => {
                (self.window.clone(), self.controls.clone())
            }
            _ => return Err("missing_metadata"),
        };
        let rect = window["rect"].as_array().ok_or("invalid_window")?;
        if rect.len() != 4
            || index(&rect[2])? != width
            || index(&rect[3])? != height
            || window["xid"].as_u64().is_none()
        {
            return Err("invalid_window");
        }
        let title = window["title"].as_str().ok_or("invalid_window")?.to_owned();

        // Commit pixels and control state together only after every patch and the RGB digest pass.
        let digest = pkt["sha256"].as_str().ok_or("missing_digest")?;
        if kind == "same" {
            if digest != self.digest {
                return Err("corrupt_frame");
            }
        } else {
            let mut rgb = if kind == "full" {
                vec![0; width * height * 3]
            } else {
                self.rgb.clone()
            };
            paint(&mut rgb, width, height, kind == "full", blocks)?;
            let actual = format!("{:x}", Sha256::digest(&rgb));
            if digest != actual {
                return Err("corrupt_frame");
            }
            self.rgba.resize(width * height * 4, 255);
            for (src, dst) in rgb.chunks_exact(3).zip(self.rgba.chunks_exact_mut(4)) {
                dst[..3].copy_from_slice(src);
            }
            self.rgb = rgb;
            self.digest = actual;
        }
        self.seq = seq;
        self.width = width;
        self.height = height;
        self.window = window.clone();
        self.controls = controls.clone();
        let clipboard =
            msg["clipboard"] == true && msg["desktop"] == true && msg["control"] == true;
        let copy_out = msg["copyOut"] == true && msg["desktop"] == true && msg["control"] == true;
        Ok(Frame {
            copy_out,
            copied: msg["copied"]
                .as_str()
                .filter(|s| copy_out && !s.is_empty() && s.len() <= 2048 && !s.contains('\0'))
                .map(str::to_owned),
            clipboard,
            clip_text: msg["clipText"]
                .as_str()
                .filter(|s| {
                    clipboard && msg["inputOk"] == true && s.len() <= 2048 && !s.contains('\0')
                })
                .map(str::to_owned),
            rgba: if copy_pixels {
                self.rgba.clone()
            } else {
                Vec::new()
            },
            width: width as u32,
            height: height as u32,
            seq,
            kind: kind.to_owned(),
            title,
            window,
            controls,
            cursor: match msg["cursor"].as_array().map(Vec::as_slice) {
                Some([]) => Value::Array(Vec::new()),
                Some([w, h, x, y, data])
                    if [w, h, x, y]
                        .iter()
                        .all(|v| v.as_u64().is_some_and(|n| n <= 96))
                        && data.as_str().is_some_and(|s| s.len() <= 49152) =>
                {
                    msg["cursor"].clone()
                }
                _ => Value::Null,
            },
            ime: msg["ime"] == true,
            instant: msg["instant"] == true,
            desktop: msg["desktop"] == true,
            control: msg["control"] == true,
            input_ok: msg["inputOk"].as_bool(),
            // One live packet holds up to 120 ms of PCM16 mono at 24 kHz.
            // Missing or malformed audio never spoils the lossless video stream.
            sound_modes: msg["soundModes"] == true && msg["desktop"] == true,
            audio: audio_samples(&msg),
        })
    }
}

// One decoder per native thread or browser module. Calls are synchronous; exported
// slices remain valid until the next prepare/decode/reset on this instance.
mod ffi {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    #[derive(Default)]
    struct State {
        input: Vec<u8>,
        decoder: Decoder,
        metadata: Vec<u8>,
        audio: Vec<u8>,
    }
    thread_local! {static STATE:RefCell<State>=RefCell::new(State::default());}

    #[unsafe(no_mangle)]
    pub extern "C" fn prepare(size: usize) -> *mut u8 {
        if size == 0 || size > MAX_INPUT {
            return std::ptr::null_mut();
        }
        STATE.with_borrow_mut(|s| {
            s.input.resize(size, 0);
            s.input.as_mut_ptr()
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn decode() -> u32 {
        STATE.with_borrow_mut(|s|{
            s.audio.clear();
            match std::str::from_utf8(&s.input).map_err(|_|"invalid_utf8").and_then(|text|s.decoder.decode_frame(text, false)){
                Ok(f)=>{
                    s.metadata=json!({"width":f.width,"height":f.height,"seq":f.seq,"kind":f.kind,"window":f.window,"controls":f.controls,"cursor":f.cursor,"ime":f.ime,"instant":f.instant,"desktop":f.desktop,"control":f.control,"audio":f.audio.is_some(),"soundModes":f.sound_modes,"copyOut":f.copy_out,"copied":f.copied,"clipboard":f.clipboard,"clipText":f.clip_text,"inputOk":f.input_ok}).to_string().into_bytes();
                    s.audio = f.audio.unwrap_or_default();
                    1
                }
                Err(err)=>{s.metadata=err.as_bytes().to_vec();0}
            }
        })
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn pcm() -> *const u8 {
        STATE.with_borrow(|s| s.audio.as_ptr())
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn pcm_len() -> usize {
        STATE.with_borrow(|s| s.audio.len())
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn metadata() -> *const u8 {
        STATE.with_borrow(|s| s.metadata.as_ptr())
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn metadata_len() -> usize {
        STATE.with_borrow(|s| s.metadata.len())
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn pixels() -> *const u8 {
        STATE.with_borrow(|s| s.decoder.rgba.as_ptr())
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn reset() {
        STATE.with_borrow_mut(|s| *s = State::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn block(x: u32, rgb: &[u8]) -> Value {
        let mut bytes = vec![];
        let mut enc = png::Encoder::new(&mut bytes, (rgb.len() / 3) as u32, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.write_header().unwrap().write_image_data(rgb).unwrap();
        json!([x, 0, STANDARD.encode(bytes)])
    }

    fn start() -> Value {
        let raw = [1, 2, 3, 4, 5, 6];
        json!({"ok":true,"window":{"title":"test","xid":3,"rect":[-5,12,2,1]},
               "controls":[{"id":"a"}],"video":{"kind":"full","seq":1,"base":null,"size":[2,1],
               "sha256":format!("{:x}",Sha256::digest(raw)),"blocks":[block(0,&raw)]}})
    }

    fn update() -> Value {
        json!({"ok":true,"video":{"kind":"patch","seq":2,"base":1,"size":[2,1],
            "sha256":format!("{:x}",Sha256::digest([1,2,3,7,8,9])),"blocks":[block(1,&[7,8,9])]}})
    }

    #[cfg(unix)]
    #[test]
    fn region_lookup_change_and_manual_handoff() {
        use std::{
            io::{BufRead, BufReader, Write},
            os::unix::net::UnixStream,
        };
        let (local, remote) = UnixStream::pair().unwrap();
        let mut client = agent::Agent::new(local).unwrap();
        let server = std::thread::spawn(move || {
            let mut stream = BufReader::new(remote);
            let mut first = start();
            first["frame"] = json!("first");
            first["controls"] = json!([
                {"id":"a","name":"Save","enabled":true,"rect":[-5,12,1,1]},
                {"id":"b","name":"Save","enabled":true,"rect":[-4,12,1,1],"actions":["invoke"]}]);
            let mut next = update();
            next["frame"] = json!("next");
            for (base, response) in [
                (Value::Null, first.clone()),
                (json!(1), next),
                (Value::Null, first),
            ] {
                let mut line = String::new();
                stream.read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&line).unwrap(),
                    json!({"op":"live","base":base,"control_base":base})
                );
                writeln!(stream.get_mut(), "{response}").unwrap();
            }
        });
        let result = client
            .wait_for(&json!({"name":"Save","region":"right"}))
            .unwrap();
        assert_eq!(result["control"]["id"], "b");
        let result = client.wait_change(&json!({"region":[1,0,1,1]})).unwrap();
        assert_eq!(result["changed_pixels"], 1);
        assert_eq!(result["changed_rect"], json!([1, 0, 1, 1]));
        assert_eq!(
            client.act("next", "b", "invoke", None).unwrap()["error"],
            "expired_frame"
        );
        client.release();
        assert_eq!(
            client.wait_change(&json!({})).unwrap()["error"],
            "observe_first"
        );
        client.observe().unwrap();
        client.release();
        assert_eq!(
            client.act("first", "b", "invoke", None).unwrap()["error"],
            "expired_frame"
        );
        server.join().unwrap();
    }

    #[test]
    fn rgba_metadata_and_reset() {
        let mut d = Decoder::default();
        let frame = d.decode(&start().to_string()).unwrap();
        assert_eq!(frame.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
        let mut patch = update();
        let second = d.decode(&patch.to_string()).unwrap();
        assert_eq!(second.rgba, [1, 2, 3, 255, 7, 8, 9, 255]);
        assert_eq!(second.controls, frame.controls);
        patch["video"]["kind"] = json!("same");
        patch["video"]["seq"] = json!(3);
        patch["video"]["base"] = json!(2);
        patch["video"]["blocks"] = json!([]);
        let same = d.decode(&patch.to_string()).unwrap();
        assert_eq!(same.rgba, second.rgba);
        assert_eq!(same.title, "test");
        d.reset();
        assert!(d.decode(&patch.to_string()).is_err());
        d.decode(&start().to_string()).unwrap();
    }

    #[test]
    fn malformed_updates_are_atomic() {
        let mut d = Decoder::default();
        d.decode(&start().to_string()).unwrap();
        for (key, value) in [
            ("kind", json!("h264")),
            ("seq", json!(4)),
            ("base", json!(0)),
            ("size", json!([0, 0])),
            ("blocks", json!([block(2, &[7, 8, 9])])),
            ("sha256", json!("wrong")),
        ] {
            let mut patch = update();
            patch["video"][key] = value;
            assert!(d.decode(&patch.to_string()).is_err());
        }
        assert_eq!(d.decode(&update().to_string()).unwrap().seq, 2);
    }

    #[test]
    fn new_copies_require_authorized_desktop() {
        let mut msg = start();
        msg["copied"] = json!("中文🙂");
        for field in ["copyOut", "desktop", "control"] {
            let f = Decoder::default().decode(&msg.to_string()).unwrap();
            assert!(!f.copy_out && f.copied.is_none());
            msg[field] = json!(true);
        }
        let f = Decoder::default().decode(&msg.to_string()).unwrap();
        assert_eq!(f.copied.as_deref(), Some("中文🙂"));
    }

    #[test]
    fn clipboard_requires_authorized_desktop_and_ack() {
        let mut msg = start();
        msg["clipText"] = json!("你好");
        for field in ["clipboard", "desktop", "control", "inputOk"] {
            assert!(
                Decoder::default()
                    .decode(&msg.to_string())
                    .unwrap()
                    .clip_text
                    .is_none()
            );
            msg[field] = json!(true);
        }
        let mut decoder = Decoder::default();
        assert_eq!(
            decoder
                .decode(&msg.to_string())
                .unwrap()
                .clip_text
                .as_deref(),
            Some("你好")
        );
        assert!(!decoder.decode(&update().to_string()).unwrap().clipboard);
        msg["clipText"] = json!("a".repeat(2049));
        assert!(
            Decoder::default()
                .decode(&msg.to_string())
                .unwrap()
                .clip_text
                .is_none()
        );
    }

    #[test]
    fn audio_is_frame_local_and_bounded() {
        for (desktop, data, expected) in [
            (true, String::new(), Some(vec![])),
            (true, STANDARD.encode([0, 128]), Some(vec![0, 128])),
            (false, STANDARD.encode([0, 128]), None),
            (true, STANDARD.encode([0]), None),
            (true, STANDARD.encode([0; 5762]), None),
            (true, "!!!!".into(), None),
        ] {
            let mut msg = start();
            msg["audio"] = json!(data);
            msg["desktop"] = json!(desktop);
            let mut d = Decoder::default();
            assert_eq!(d.decode(&msg.to_string()).unwrap().audio, expected);
            assert!(d.decode(&update().to_string()).unwrap().audio.is_none());
        }
    }

    #[test]
    fn ffi_lifecycle() {
        ffi::reset();
        let mut msg = start();
        msg["desktop"] = json!(true);
        msg["audio"] = json!("AIA=");
        let input = msg.to_string();
        let ptr = ffi::prepare(input.len());
        assert!(!ptr.is_null());
        // SAFETY: prepare returned a writable allocation for precisely this message.
        unsafe { std::ptr::copy_nonoverlapping(input.as_ptr(), ptr, input.len()) };
        assert_eq!(ffi::decode(), 1);
        // SAFETY: no subsequent write to the receiver until reset.
        let metadata = unsafe { std::slice::from_raw_parts(ffi::metadata(), ffi::metadata_len()) };
        let parsed: Value = serde_json::from_slice(metadata).unwrap();
        assert_eq!(parsed["window"]["title"], "test");
        assert_eq!(parsed["audio"], true);
        assert_eq!(ffi::pcm_len(), 2);
        // SAFETY: same lifetime as metadata above.
        assert_eq!(
            unsafe { std::slice::from_raw_parts(ffi::pcm(), 2) },
            [0, 128]
        );
        assert_ne!(ffi::pixels(), std::ptr::null());
        assert_eq!(ffi::decode(), 0);
        assert_eq!(ffi::pcm_len(), 0);
        ffi::reset();
        assert!(ffi::prepare(MAX_INPUT + 1).is_null());
    }

    #[test]
    fn control_changes_require_an_exact_base_and_commit_with_pixels() {
        let mut decoder = Decoder::default();
        let mut first = start();
        first["controls"] = json!([{"id":"a"},{"id":"b"}]);
        decoder.decode(&first.to_string()).unwrap();
        let mut msg = update();
        let delta = json!({"base":1,"order":["c","a"],"removals":["b"],"upserts":[{"id":"a","enabled":false},{"id":"c"}]});
        for (field, bad) in [
            ("base", json!(9)),
            ("base", Value::Null),
            ("order", json!(["c", "c"])),
            ("order", json!(["missing", "a"])),
            ("order", json!(["a"])),
            ("upserts", json!([{"id":"c"},{"id":"c"}])),
            ("removals", json!(["b", "a"])),
        ] {
            msg["control_delta"] = delta.clone();
            msg["control_delta"][field] = bad;
            assert!(decoder.decode(&msg.to_string()).is_err());
        }
        msg["control_delta"] = delta.clone();
        msg["control_delta"]
            .as_object_mut()
            .unwrap()
            .remove("order");
        assert!(decoder.decode(&msg.to_string()).is_err());
        msg["control_delta"] = delta;
        let mut broken = msg.clone();
        broken["video"]["sha256"] = json!("bad");
        assert!(decoder.decode(&broken.to_string()).is_err());
        let frame = decoder.decode(&msg.to_string()).unwrap();
        assert_eq!(
            frame.controls,
            json!([{"id":"c"},{"id":"a","enabled":false}])
        );
        let mut same = msg;
        same["video"] = json!({"kind":"same","seq":3,"base":2,"size":[2,1],"blocks":[],"sha256":same["video"]["sha256"]});
        same["control_delta"] = json!({"base":2,"removals":[],"upserts":[{"id":"c","name":"new"}]});
        let changed = decoder.decode(&same.to_string()).unwrap();
        assert_eq!(changed.rgba, frame.rgba);
        assert_eq!(changed.controls[0]["name"], "new");
        let mut invalid = start();
        invalid["video"]["seq"] = json!(4);
        invalid["control_delta"] = json!({"base":3,"upserts":[],"removals":[]});
        assert!(decoder.decode(&invalid.to_string()).is_err());
    }
}

#[test]
fn delta_audio_is_bounded_and_packet_local() {
    use std::io::Write;
    let delta = |bytes: &[u8]| {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(bytes).unwrap();
        serde_json::json!({"desktop":true,"audioDelta":STANDARD.encode(z.finish().unwrap())})
    };
    let mut m = delta(&[255, 127, 1, 0, 255, 255]);
    for _ in 0..2 {
        assert_eq!(audio_samples(&m).unwrap(), [255, 127, 0, 128, 255, 127]);
    }
    m["desktop"] = Value::Bool(false);
    assert_eq!(audio_samples(&m), None);
    for n in [0, 1, 5761, 5762, 100000] {
        assert_eq!(audio_samples(&delta(&vec![0; n])), None)
    }
}
