//! Lossless DesktopPilot receiver. One decoder per ordered connection.
#[cfg(not(target_arch = "wasm32"))]
pub mod agent;
#[cfg(any(windows, target_os = "macos"))]
mod preview;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
#[cfg(any(test, not(any(windows, target_os = "macos"))))]
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;

// Keep the same wire digest. The Windows VM may have AVX2 but no SHA extensions.
fn frame_digest(rgb: &[u8]) -> String {
    #[cfg(any(windows, target_os = "macos"))]
    {
        use std::fmt::Write;
        let digest = ring::digest::digest(&ring::digest::SHA256, rgb);
        let mut out = String::with_capacity(64);
        for byte in digest.as_ref() {
            write!(out, "{byte:02x}").unwrap();
        }
        out
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    format!("{:x}", Sha256::digest(rgb))
}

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
const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;
const MAX_INPUT: usize = 40 * 1024 * 1024;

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
    pub focus_epoch: Option<u64>,
    pub focus_rect: Option<[usize; 4]>,
    pub browser_fill: bool,
    pub browser_rect: Option<[usize; 4]>,
    pub control_busy: bool,
    pub mac_app: Option<String>,
    pub windows_app: Option<String>,
    pub app_error: Option<String>,
    pub display_modes: Value,
    pub cursor: Value,
    pub paste_text: bool,
    pub ime: bool,
    pub win_ime: bool,
    pub instant: bool,
    pub control: bool,
    pub input_ok: Option<bool>,
    pub audio: Option<Vec<u8>>,
    pub sound_modes: bool,
    pub copy_out: bool,
    pub copied: Option<String>,
    pub clipboard: bool,
    pub clipboard_max_bytes: usize,
    pub clip_text: Option<String>,
}

#[derive(Default)]
pub struct Decoder {
    #[cfg(windows)]
    avc: Option<openh264::decoder::Decoder>,
    seq: u64,
    width: usize,
    height: usize,
    rgb: Vec<u8>,
    // A second validated RGB reference avoids a full-frame allocation and
    // page faults per patch. Only updated rows are mirrored after verification.
    #[cfg(any(windows, target_os = "macos"))]
    spare: Vec<u8>,
    #[cfg(any(windows, target_os = "macos"))]
    anchor: Vec<u8>,
    rgba: Vec<u8>,
    damage: Option<[usize; 4]>,
    motion_copy: Option<Value>,
    preview: bool,
    digest: String,
    window: Value,
    controls: Value,
    // Only the native FFI receiver needs this ephemeral credential. Keep it
    // out of the public/debuggable Frame and never inherit it across frames.
    input_lane: Option<String>,
}

fn expand_pixels(src: &[u8], dst: &mut [u8]) {
    // Four pixels per shuffle. Leave at least four source bytes beyond
    // each 12-byte group so the unaligned 16-byte load stays in the row.
    #[cfg(all(windows, target_arch = "x86_64"))]
    let (src, dst) = if src.len() >= 16 && std::arch::is_x86_feature_detected!("ssse3") {
        let n = (src.len() - 4) / 12;
        // SAFETY: the caller slices matching RGB and RGBA rows.
        assert!(dst.len() >= 16 * n);
        unsafe {
            expand_groups(src, dst, n);
        }
        (&src[n * 12..], &mut dst[n * 16..])
    } else {
        (src, dst)
    };
    for (pixel, out) in src.chunks_exact(3).zip(dst.chunks_exact_mut(4)) {
        out[..3].copy_from_slice(pixel);
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[target_feature(enable = "ssse3")]
unsafe fn expand_groups(src: &[u8], dst: &mut [u8], n: usize) {
    use std::arch::x86_64::*;
    let mask = _mm_setr_epi8(0, 1, 2, -1, 3, 4, 5, -1, 6, 7, 8, -1, 9, 10, 11, -1);
    let alpha = _mm_set1_epi32(-16777216);
    for i in 0..n {
        unsafe {
            let p = _mm_loadu_si128(src.as_ptr().add(12 * i).cast());
            _mm_storeu_si128(
                dst.as_mut_ptr().add(16 * i).cast(),
                _mm_or_si128(_mm_shuffle_epi8(p, mask), alpha),
            );
        }
    }
}

fn index(value: &Value) -> Result<usize, &'static str> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or("invalid_dimension")
}

struct Area {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

#[cfg(any(windows, target_os = "macos"))]
fn copy_rect(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    rect: &Value,
) -> Result<Area, &'static str> {
    let [sx, sy, x, y, w, h] = rect.as_array().ok_or("invalid_copy")?.as_slice() else {
        return Err("invalid_copy");
    };
    let (sx, sy, x, y, w, h) = (
        index(sx)?,
        index(sy)?,
        index(x)?,
        index(y)?,
        index(w)?,
        index(h)?,
    );
    if w == 0
        || h == 0
        || w > width
        || h > height
        || sx.max(x) > width - w
        || sy.max(y) > height - h
    {
        return Err("invalid_copy");
    }
    for row in 0..h {
        let off = ((sy + row) * width + sx) * 3;
        let to = ((y + row) * width + x) * 3;
        dst[to..to + w * 3].copy_from_slice(&src[off..off + w * 3]);
    }
    Ok(Area { x, y, w, h })
}

#[cfg(any(windows, target_os = "macos"))]
fn paint_fast(
    rgb: &mut [u8],
    width: usize,
    height: usize,
    blocks: &[Value],
) -> Result<Vec<Area>, &'static str> {
    let mut dirty = Vec::with_capacity(blocks.len());
    let mut remaining = width * height;
    let mut scratch = Vec::new();
    for block in blocks {
        let [x, y, w, h, encoded] = block.as_array().ok_or("invalid_block")?.as_slice() else {
            return Err("invalid_block");
        };
        let (x, y, w, h) = (index(x)?, index(y)?, index(w)?, index(h)?);
        if w == 0
            || h == 0
            || w > width
            || h > height
            || x > width - w
            || y > height - h
            || w * h > remaining
        {
            return Err("invalid_dimension");
        }
        remaining -= w * h;
        let expected = w * h * 3;
        let data = encoded.as_str().ok_or("invalid_block")?;
        if data.len() > lz4_flex::block::get_maximum_output_size(expected).div_ceil(3) * 4 {
            return Err("invalid_block");
        }
        let compressed = STANDARD.decode(data).map_err(|_| "invalid_block")?;
        scratch.resize(expected, 0);
        let raw = &mut scratch[..];
        if lz4_flex::block::decompress_into(&compressed, raw).map_err(|_| "invalid_block")?
            != expected
        {
            return Err("invalid_block");
        }
        for (i, row) in raw.chunks_exact(w * 3).enumerate() {
            let start = ((y + i) * width + x) * 3;
            rgb[start..start + w * 3].copy_from_slice(row);
        }
        dirty.push(Area { x, y, w, h });
    }
    Ok(dirty)
}

fn paint(
    rgb: &mut [u8],
    width: usize,
    height: usize,
    full: bool,
    blocks: &[Value],
) -> Result<Vec<Area>, &'static str> {
    let mut dirty = Vec::with_capacity(blocks.len());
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
            bytes: 32 * 1024 * 1024,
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
        dirty.push(Area { x, y, w, h });
        let mut pixels = vec![0; 3 * w * h];
        reader.next_frame(&mut pixels).map_err(|_| "invalid_png")?;
        reader.finish().map_err(|_| "invalid_png")?;
        for (row, line) in pixels.chunks_exact(w * 3).enumerate() {
            let start = ((y + row) * width + x) * 3;
            rgb[start..start + w * 3].copy_from_slice(line);
        }
    }
    Ok(dirty)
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
        if !(1..=3840).contains(&width) || !(1..=2160).contains(&height) {
            return Err("unsupported_window_size");
        }
        let kind = pkt["kind"].as_str().ok_or("invalid_kind")?;
        let copy = pkt.get("copyRect");
        if copy.is_some()
            && !(cfg!(any(windows, target_os = "macos"))
                && kind == "patch"
                && pkt["blake3"].is_string())
        {
            return Err("invalid_copy");
        }
        let blocks = pkt["blocks"].as_array().ok_or("invalid_blocks")?;
        match kind {
            "full" if pkt.get("base") == Some(&Value::Null) && blocks.len() == 1 => {}
            "same" | "patch" | "mjpeg" | "h264" => {
                if self.seq == 0
                    || pkt["base"].as_u64() != Some(self.seq)
                    || seq != self.seq + 1
                    || (width, height) != (self.width, self.height)
                {
                    return Err("resync_required");
                }
                if (kind == "same" && !blocks.is_empty())
                    || (kind == "patch"
                        && (blocks.len() > 32 || (blocks.is_empty() && copy.is_none())))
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
        let fast = cfg!(any(windows, target_os = "macos")) && pkt["blake3"].is_string();
        if pkt.get("anchor").is_some() && (!fast || kind != "full" || pkt["anchor"] != true)
            || pkt.get("restore").is_some() && (!fast || kind != "patch" || copy.is_none())
        {
            return Err("invalid_copy");
        }
        let repair = pkt.get("repair").is_some();
        let hold = pkt.get("hold").is_some();
        if repair
            && (!fast
                || !self.preview
                || kind != "patch"
                || copy.is_some()
                || pkt["repair"] != true)
            || hold && (!fast || !self.preview || kind != "same" || pkt["hold"] != true)
        {
            return Err("resync_required");
        }
        let digest = pkt[if fast { "blake3" } else { "sha256" }]
            .as_str()
            .ok_or("missing_digest")?;
        if kind == "h264" {
            #[cfg(not(windows))]
            return Err("invalid_kind");
            #[cfg(windows)]
            {
                use openh264::formats::YUVSource;
                let [payload] = blocks.as_slice() else {
                    return Err("invalid_blocks");
                };
                let text = payload.as_str().ok_or("invalid_blocks")?;
                if !fast
                    || text.len() > 8 * 1024 * 1024
                    || text.is_empty()
                    || blake3::hash(text.as_bytes()).to_hex().as_str() != digest
                {
                    return Err("corrupt_frame");
                }
                let data = STANDARD.decode(text).map_err(|_| "invalid_blocks")?;
                let mut decoder = match self.avc.take() {
                    Some(d) => d,
                    None => openh264::decoder::Decoder::new().map_err(|_| "video_decoder")?,
                };
                let yuv = decoder
                    .decode(&data)
                    .map_err(|_| "video_decoder")?
                    .ok_or("resync_required")?;
                if yuv.dimensions() != (width, height) {
                    return Err("invalid_size");
                }
                self.rgba.resize(width * height * 4, 255);
                yuv.write_rgba8(&mut self.rgba);
                self.damage = Some([0, 0, width, height]);
                self.avc = Some(decoder);
            }
        } else if kind == "mjpeg" {
            if !fast {
                return Err("invalid_kind");
            }
            #[cfg(any(windows, target_os = "macos"))]
            {
                self.rgba = preview::decode(width, height, blocks, digest)?;
                self.damage = Some([0, 0, width, height]);
            }
        } else if kind == "same" {
            if self.preview && !hold {
                return Err("resync_required");
            }
            if digest != self.digest {
                return Err("corrupt_frame");
            }
        } else {
            let mut rgb = if kind == "full" {
                vec![0; width * height * 3]
            } else {
                #[cfg(any(windows, target_os = "macos"))]
                if fast && self.spare.len() == self.rgb.len() {
                    // Errors discard this candidate. The next retry clones
                    // the immutable reference instead of using partial pixels.
                    std::mem::take(&mut self.spare)
                } else {
                    self.rgb.clone()
                }
                #[cfg(not(any(windows, target_os = "macos")))]
                self.rgb.clone()
            };
            let legacy = |rgb: &mut [u8]| paint(rgb, width, height, kind == "full", blocks);
            #[cfg(any(windows, target_os = "macos"))]
            let (dirty, actual) = if fast {
                let areas = if kind == "full" {
                    legacy(&mut rgb)?
                } else {
                    let moved = copy
                        .map(|rect| copy_rect(&self.rgb, &mut rgb, width, height, rect))
                        .transpose()?;
                    let mut dirty = Vec::new();
                    if let Some(restored) = pkt.get("restore") {
                        let rects = restored
                            .as_array()
                            .filter(|rs| (1..=2).contains(&rs.len()))
                            .ok_or("invalid_copy")?;
                        if self.anchor.len() != rgb.len() {
                            return Err("resync_required");
                        }
                        for rect in rects {
                            if rect[0] != rect[2] || rect[1] != rect[3] {
                                return Err("invalid_copy");
                            }
                            dirty.push(copy_rect(&self.anchor, &mut rgb, width, height, rect)?);
                        }
                    }
                    dirty.extend(paint_fast(&mut rgb, width, height, blocks)?);
                    dirty.extend(moved);
                    dirty
                };
                (
                    areas,
                    blake3::Hasher::new()
                        .update_rayon(&rgb)
                        .finalize()
                        .to_hex()
                        .to_string(),
                )
            } else {
                (legacy(&mut rgb)?, frame_digest(&rgb))
            };
            #[cfg(not(any(windows, target_os = "macos")))]
            let (dirty, actual) = (legacy(&mut rgb)?, frame_digest(&rgb));
            if digest != actual {
                return Err("corrupt_frame");
            }
            // RGB stayed lossless, but every displayed pixel may be JPEG.
            // Only rebuild the surface after verifying the entire candidate.
            let dirty = if repair {
                vec![Area {
                    x: 0,
                    y: 0,
                    w: width,
                    h: height,
                }]
            } else {
                dirty
            };
            if self.preview && kind == "patch" && !repair {
                let mut y = 0;
                for a in &dirty {
                    if a.x != 0 || a.w != width || a.y != y {
                        return Err("resync_required");
                    }
                    y += a.h;
                }
                if y != height || copy.is_some() {
                    return Err("resync_required");
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            if kind == "full" {
                if pkt["anchor"] == true {
                    self.anchor.clone_from(&rgb);
                } else {
                    self.anchor = Vec::new();
                }
            }
            self.rgba.resize(width * height * 4, 255);
            // Unchanged pixels already have valid RGBA. Update only decoded
            // rectangles, after the entire candidate RGB frame is verified.
            #[cfg(any(windows, target_os = "macos"))]
            if fast {
                if kind == "full" {
                    self.spare.clone_from(&rgb);
                } else {
                    self.spare = std::mem::take(&mut self.rgb);
                }
            } else {
                self.spare = Vec::new();
            }
            // The GPU surface already contains the last validated frame.
            // Include copy destinations and every residual in the upload.
            self.damage = dirty
                .iter()
                .map(|a| [a.x, a.y, a.x + a.w, a.y + a.h])
                .reduce(|a, b| {
                    [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ]
                });
            for Area { x, y, w, h } in dirty {
                for row in y..y + h {
                    let start = row * width + x;
                    let src = &rgb[start * 3..(start + w) * 3];
                    let dst = &mut self.rgba[start * 4..(start + w) * 4];
                    #[cfg(any(windows, target_os = "macos"))]
                    if fast && kind == "patch" {
                        self.spare[start * 3..(start + w) * 3].copy_from_slice(src);
                    }
                    expand_pixels(src, dst);
                }
            }
            self.rgb = rgb;
            self.digest = actual;
        }
        // Expose only a verified translation, never raw window handles.
        self.motion_copy = copy.cloned();
        self.preview = hold || matches!(kind, "mjpeg" | "h264");
        if self.preview && !hold {
            self.digest = digest.to_owned();
        }
        #[cfg(windows)]
        if kind != "h264" && !hold {
            self.avc = None;
        }
        self.input_lane = msg["inputLane"]
            .as_str()
            .filter(|s| {
                !cfg!(target_arch = "wasm32")
                    && !copy_pixels
                    && msg["desktop"] == true
                    && msg["control"] == true
                    && msg["instant"] == true
                    && s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .map(str::to_owned);
        self.seq = seq;
        self.width = width;
        self.height = height;
        self.window = window.clone();
        self.controls = controls.clone();
        let clipboard =
            msg["clipboard"] == true && msg["desktop"] == true && msg["control"] == true;
        let copy_out = msg["copyOut"] == true && msg["desktop"] == true && msg["control"] == true;
        Ok(Frame {
            focus_epoch: msg["focusEpoch"].as_u64(),
            focus_rect: serde_json::from_value::<[usize; 4]>(msg["focusRect"].clone())
                .ok()
                .filter(|&[x, y, w, h]| {
                    msg["focusEpoch"].is_u64()
                        && msg["control"] == true
                        && msg["desktop"] == true
                        && w > 0
                        && h > 0
                        && x.checked_add(w).is_some_and(|n| n <= width)
                        && y.checked_add(h).is_some_and(|n| n <= height)
                }),
            browser_fill: msg["browserFill"] == true
                && msg["windowsApp"] == "browser"
                && msg["control"] == true,
            browser_rect: serde_json::from_value::<[usize; 4]>(msg["browserRect"].clone())
                .ok()
                .filter(|&[x, y, w, h]| {
                    (msg["windowsApp"] == "browser"
                        || (msg["windowsApp"].is_null()
                            && matches!(msg["macApp"].as_str(), Some("safari" | "browser"))))
                        && msg["focusEpoch"].is_u64()
                        && msg["control"] == true
                        && msg["desktop"] == true
                        && w > 0
                        && h > 0
                        && x.checked_add(w).is_some_and(|n| n <= width)
                        && y.checked_add(h).is_some_and(|n| n <= height)
                }),
            mac_app: msg["macApp"]
                .as_str()
                .filter(|v| {
                    msg["control"] == true
                        && msg["windowsApp"].is_null()
                        && matches!(
                            *v,
                            "terminal"
                                | "textedit"
                                | "finder"
                                | "safari"
                                | "browser"
                                | "calculator"
                                | "other"
                        )
                })
                .map(str::to_owned),
            windows_app: msg["windowsApp"]
                .as_str()
                .filter(|v| {
                    msg["control"] == true
                        && matches!(
                            *v,
                            "powershell" | "notepad" | "explorer" | "browser" | "other"
                        )
                })
                .map(str::to_owned),
            app_error: msg["appError"]
                .as_str()
                .filter(|v| {
                    matches!(
                        *v,
                        "field_not_found"
                            | "field_not_editable"
                            | "field_not_empty"
                            | "launch_failed"
                            | "window_not_found"
                            | "ambiguous_window"
                            | "focus_denied"
                            | "focus_changed"
                            | "stale_image"
                            | "stale_controls"
                            | "unstable_window"
                            | "unsupported_input"
                    )
                })
                .map(str::to_owned),
            control_busy: msg["desktop"] == true
                && msg["control"] != true
                && msg["controlBusy"] == true,
            copy_out,
            copied: msg["copied"]
                .as_str()
                .filter(|s| {
                    copy_out && !s.is_empty() && s.len() <= MAX_CLIPBOARD_BYTES && !s.contains('\0')
                })
                .map(str::to_owned),
            clipboard,
            clipboard_max_bytes: if msg["clipboardMaxBytes"] == MAX_CLIPBOARD_BYTES {
                MAX_CLIPBOARD_BYTES
            } else {
                2048
            },
            clip_text: msg["clipText"]
                .as_str()
                .filter(|s| {
                    clipboard
                        && msg["inputOk"] == true
                        && s.len() <= MAX_CLIPBOARD_BYTES
                        && !s.contains('\0')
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
            paste_text: msg["desktop"] == true
                && msg["control"] == true
                && msg["pasteText"] == true,
            ime: msg["ime"] == true,
            win_ime: msg["ime"] == true
                && msg["winIme"] == true
                && msg["desktop"] == true
                && msg["control"] == true,
            instant: msg["instant"] == true,
            desktop: msg["desktop"] == true,
            display_modes: if msg["desktop"] == true
                && msg["displayModes"]["modes"]
                    .as_array()
                    .is_some_and(|m| m.len() <= 64)
            {
                msg["displayModes"].clone()
            } else {
                Value::Null
            },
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
        STATE.with_borrow_mut(decode_state)
    }

    fn decode_state(s: &mut State) -> u32 {
        s.audio.clear();
        match std::str::from_utf8(&s.input)
            .map_err(|_| "invalid_utf8")
            .and_then(|text| s.decoder.decode_frame(text, false))
        {
            Ok(f) => {
                s.metadata=json!({"copyRect":s.decoder.motion_copy,"damage":s.decoder.damage,"width":f.width,"height":f.height,"seq":f.seq,"kind":f.kind,"window":f.window,"controls":f.controls,"cursor":f.cursor,"ime":f.ime,"winIme":f.win_ime,"pasteText":f.paste_text,"instant":f.instant,"inputLane":s.decoder.input_lane.take(),"desktop":f.desktop,"displayModes":f.display_modes,"control":f.control,"audio":f.audio.is_some(),"soundModes":f.sound_modes,"copyOut":f.copy_out,"copied":f.copied,"clipboard":f.clipboard,"clipboardMaxBytes":f.clipboard_max_bytes,"clipText":f.clip_text,"inputOk":f.input_ok}).to_string().into_bytes();
                s.audio = f.audio.unwrap_or_default();
                1
            }
            Err(err) => {
                s.metadata = err.as_bytes().to_vec();
                0
            }
        }
    }

    // The Flutter thread keeps the borrowed-slice ABI. The worker takes
    // ownership of the entire decoder, including both RGB references. No
    // image buffer is shared with Dart while the worker is writing to it.
    #[cfg(any(windows, target_os = "macos"))]
    mod worker {
        use super::*;
        use std::sync::{
            atomic::{AtomicU64, Ordering},
            mpsc,
        };
        type Job = (u64, mpsc::Receiver<(State, u32)>);
        thread_local! {static JOB:RefCell<Option<Job>>=const {RefCell::new(None)};}
        static NEXT: AtomicU64 = AtomicU64::new(1);

        #[unsafe(no_mangle)]
        pub extern "C" fn decode_start(notify: extern "C" fn()) -> u64 {
            JOB.with_borrow_mut(|slot| {
                if slot.is_some() {
                    return 0;
                }
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let (tx, rx) = mpsc::sync_channel(1);
                let mut state = STATE.with_borrow_mut(std::mem::take);
                *slot = Some((id, rx));
                rayon::spawn(move || {
                    let status = decode_state(&mut state);
                    let _ = tx.send((state, status));
                    // Always wake the waiting client, including after reset.
                    notify();
                });
                id
            })
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn decode_finish(id: u64) -> u32 {
            JOB.with_borrow_mut(|slot| {
                let Some((pending, rx)) = slot else {
                    return 2;
                };
                if *pending != id {
                    return 2;
                }
                let Ok((state, status)) = rx.try_recv() else {
                    return 2;
                };
                *slot = None;
                STATE.with_borrow_mut(|s| *s = state);
                status
            })
        }
        #[test]
        fn reset_drops_background_frame_and_rejects_stale_completion() {
            use std::sync::atomic::AtomicUsize;
            use std::time::{Duration, Instant};
            static DONE: AtomicUsize = AtomicUsize::new(0);
            extern "C" fn notify() {
                DONE.fetch_add(1, Ordering::Release);
            }
            super::reset();
            let first = decode_start(notify);
            assert_ne!(first, 0);
            assert_eq!(decode_start(notify), 0);
            super::reset();
            let second = decode_start(notify);
            assert_ne!(first, second);
            let deadline = Instant::now() + Duration::from_secs(5);
            while DONE.load(Ordering::Acquire) < 2 {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(decode_finish(first), 2);
            assert_eq!(decode_finish(second), 0); // empty input is invalid
            assert_eq!(decode_finish(second), 2);
            super::reset();
        }
        pub(super) fn cancel() {
            JOB.with_borrow_mut(|slot| *slot = None);
        }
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
        #[cfg(any(windows, target_os = "macos"))]
        worker::cancel();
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
    fn full_4k_frame_and_mode_metadata() {
        let raw = vec![137u8; 3840 * 2160 * 3];
        let mut bytes = vec![];
        let mut enc = png::Encoder::new(&mut bytes, 3840, 2160);
        enc.set_color(png::ColorType::Rgb);
        enc.write_header().unwrap().write_image_data(&raw).unwrap();
        let mut msg = start();
        msg["desktop"] = json!(true);
        msg["displayModes"] = json!({"modes":[[3840,2160]],"current":[3840,2160],"original":[3840,2160],"output":"virtualMonitor"});
        msg["window"]["rect"] = json!([0, 0, 3840, 2160]);
        msg["video"] = json!({"kind":"full","seq":1,"base":null,"size":[3840,2160],
          "sha256":format!("{:x}",Sha256::digest(&raw)),"blocks":[[0,0,STANDARD.encode(bytes)]]});
        let f = Decoder::default().decode(&msg.to_string()).unwrap();
        assert_eq!(f.rgba.len(), 3840 * 2160 * 4);
        assert_eq!(f.display_modes, msg["displayModes"]);
        msg["video"]["size"] = json!([3841, 2160]);
        assert!(Decoder::default().decode(&msg.to_string()).is_err());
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
        msg["clipboardMaxBytes"] = json!(MAX_CLIPBOARD_BYTES);
        msg["clipText"] = json!("a".repeat(MAX_CLIPBOARD_BYTES));
        let frame = Decoder::default().decode(&msg.to_string()).unwrap();
        assert_eq!(frame.clipboard_max_bytes, MAX_CLIPBOARD_BYTES);
        assert_eq!(frame.clip_text.unwrap().len(), MAX_CLIPBOARD_BYTES);
        msg["clipText"] = json!("a".repeat(MAX_CLIPBOARD_BYTES + 1));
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
    fn input_lane_is_native_private_and_frame_local() {
        let mut packet = start();
        packet["desktop"] = json!(true);
        packet["instant"] = json!(true);
        packet["inputLane"] = json!("ab".repeat(32));
        let mut decoder = Decoder::default();
        decoder.decode_frame(&packet.to_string(), false).unwrap();
        assert!(decoder.input_lane.is_none());
        packet["control"] = json!(true);
        decoder.reset();
        decoder.decode_frame(&packet.to_string(), false).unwrap();
        assert!(decoder.input_lane.is_some());
        decoder.decode_frame(&update().to_string(), false).unwrap();
        assert!(decoder.input_lane.is_none());
        decoder.reset();
        packet["inputLane"] = json!("X".repeat(64));
        decoder.decode_frame(&packet.to_string(), false).unwrap();
        assert!(decoder.input_lane.is_none());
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
