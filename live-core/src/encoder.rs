//! Ordered RGB stream. The only reference for a lossless patch is a lossless frame.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Encoder {
    seq: u64,
    size: [usize; 2],
    previous: Vec<u8>,
    digest: String,
    sampled: Option<Instant>,
    motion: bool,
    codec: Option<&'static str>,
    retry_after: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Rect {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}
impl Rect {
    fn area(self) -> usize {
        (self.right - self.left) * (self.bottom - self.top)
    }

    fn png(self, rgb: &[u8], stride: usize) -> Result<String, &'static str> {
        let mut out = Vec::new();
        let w = self.right - self.left;
        let h = self.bottom - self.top;
        let mut encoder = png::Encoder::new(&mut out, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_deflate_compression(png::DeflateCompression::Level(2));
        encoder.set_filter(png::Filter::Sub);
        let mut writer = encoder.write_header().map_err(|_| "png_header")?;
        let mut cropped = Vec::new();
        let data = if w == stride {
            &rgb[self.top * stride * 3..self.bottom * stride * 3]
        } else {
            cropped.reserve(w * h * 3);
            for y in self.top..self.bottom {
                let start = (y * stride + self.left) * 3;
                cropped.extend_from_slice(&rgb[start..start + w * 3]);
            }
            &cropped
        };
        writer.write_image_data(data).map_err(|_| "png_encode")?;
        writer.finish().map_err(|_| "png_finish")?;
        Ok(STANDARD.encode(out))
    }
}

struct Changes {
    tiles: Vec<u16>,
    columns: usize,
    rows: Vec<bool>,
    count: usize,
    bounds: Rect,
}

impl Changes {
    fn scan(old: &[u8], new: &[u8], w: usize, h: usize) -> Self {
        let columns = w.div_ceil(32);
        let mut tiles = vec![0u16; columns * h.div_ceil(32)];
        let mut rows = vec![false; h];
        let mut bounds = Rect {
            left: w,
            top: h,
            right: 0,
            bottom: 0,
        };
        let mut count = 0;
        for (y, (a, b)) in old
            .chunks_exact(w * 3)
            .zip(new.chunks_exact(w * 3))
            .enumerate()
        {
            if a == b {
                continue;
            }
            rows[y] = true;
            bounds.top = bounds.top.min(y);
            bounds.bottom = y + 1;
            for (x, (p, q)) in a.chunks_exact(3).zip(b.chunks_exact(3)).enumerate() {
                if p != q {
                    tiles[y / 32 * columns + x / 32] += 1;
                    count += 1;
                    bounds.left = bounds.left.min(x);
                    bounds.right = bounds.right.max(x + 1);
                }
            }
        }
        Self {
            tiles,
            columns,
            rows,
            count,
            bounds,
        }
    }

    // Desktop sessions without video codecs need tile occupancy, not per-pixel
    // motion scores. Compare contiguous RGB slices and merge identical runs.
    fn desktop_boxes(old: &[u8], new: &[u8], w: usize, h: usize) -> Vec<Rect> {
        const TILE: usize = 32;
        let mut out: Vec<Rect> = Vec::new();
        let mut dirty = vec![false; w.div_ceil(TILE)];
        for top in (0..h).step_by(TILE) {
            let bottom = (top + TILE).min(h);
            dirty.fill(false);
            for y in top..bottom {
                let range = y * w * 3..(y + 1) * w * 3;
                let (a, b) = (&old[range.clone()], &new[range]);
                if a != b {
                    for (slot, (x, z)) in dirty
                        .iter_mut()
                        .zip(a.chunks(TILE * 3).zip(b.chunks(TILE * 3)))
                    {
                        *slot = *slot || x != z;
                    }
                }
            }
            let mut i = 0;
            while i < dirty.len() {
                if !dirty[i] {
                    i += 1;
                    continue;
                }
                let left = i * TILE;
                while i < dirty.len() && dirty[i] {
                    i += 1;
                }
                let right = (i * TILE).min(w);
                if let Some(r) = out
                    .iter_mut()
                    .rev()
                    .find(|r| r.bottom == top && r.left == left && r.right == right)
                {
                    r.bottom = bottom;
                } else {
                    out.push(Rect {
                        left,
                        top,
                        right,
                        bottom,
                    });
                    if out.len() > 32 {
                        return vec![Rect {
                            left: 0,
                            top: 0,
                            right: w,
                            bottom: h,
                        }];
                    }
                }
            }
        }
        // Collapse a near-solid moving window to one PNG instead of several
        // narrow strips when padding adds no more than 10 percent.
        if out.len() > 1 {
            let bounds = Rect {
                left: out.iter().map(|r| r.left).min().unwrap(),
                top: out.iter().map(|r| r.top).min().unwrap(),
                right: out.iter().map(|r| r.right).max().unwrap(),
                bottom: out.iter().map(|r| r.bottom).max().unwrap(),
            };
            if bounds.area() * 10 <= out.iter().map(|r| r.area()).sum::<usize>() * 11 {
                return vec![bounds];
            }
        }
        out
    }

    fn wide(&self, pixels: usize) -> bool {
        self.count * 100 >= pixels * 2
            && self.tiles.iter().filter(|&&n| n >= 24).count() * 100 >= self.tiles.len() * 30
    }

    // Merge gaps up to 16 pixels to amortize PNG headers.
    fn spans(axis: &[bool]) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        for (i, &dirty) in axis.iter().enumerate() {
            if !dirty {
                continue;
            }
            if let Some(last) = out.last_mut().filter(|r| i <= r.1 + 16) {
                last.1 = i + 1;
            } else {
                out.push((i, i + 1));
            }
        }
        out
    }

    fn boxes(&self, old: &[u8], new: &[u8], w: usize) -> Vec<Rect> {
        let b = self.bounds;
        if b.area() <= 4096 || self.tiles.iter().all(|&n| n >= 24) {
            return vec![b];
        }
        let mut out = Vec::new();
        let mut cols = vec![false; w];
        for (top, bottom) in Self::spans(&self.rows) {
            cols.fill(false);
            for y in top..bottom {
                if !self.rows[y] {
                    continue;
                }
                for (x, v) in cols.iter_mut().enumerate().take(b.right).skip(b.left) {
                    let i = (y * w + x) * 3;
                    if self.tiles[y / 32 * self.columns + x / 32] > 0
                        && old[i..i + 3] != new[i..i + 3]
                    {
                        *v = true;
                    }
                }
            }
            for (left, right) in Self::spans(&cols) {
                out.push(Rect {
                    left,
                    top,
                    right,
                    bottom,
                });
                if out.len() > 32 {
                    return vec![b];
                }
            }
        }
        out
    }
}

impl Encoder {
    pub fn seq(&self) -> u64 {
        self.seq
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
        base: Option<u64>,
        codecs: &[String],
        video: &mut dyn FnMut(&str, bool) -> Option<String>,
    ) -> Result<Value, &'static str> {
        if !(1..=2560).contains(&width) || !(1..=1600).contains(&height) {
            return Err("unsupported_window_size");
        }
        let pixels = width * height;
        if rgb.len() != pixels * 3 {
            return Err("expected_rgb");
        }
        let seq = self.seq.checked_add(1).ok_or("sequence_overflow")?;
        let size = [width, height];
        let now = Instant::now();
        let continuous = base == Some(self.seq) && size == self.size;
        let restoring = self.codec.is_some();
        let mut motion = false;
        let mut next_codec = None;
        let mut kind = "full";
        let mut blocks = Vec::new();
        let mut packet = None;
        let full = Rect {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        if continuous && self.previous == rgb {
            if !restoring {
                kind = "same";
            }
        } else if continuous && !restoring && codecs.is_empty() && pixels >= 1_000_000 {
            let boxes = Changes::desktop_boxes(&self.previous, rgb, width, height);
            if boxes.iter().map(|r| r.area()).sum::<usize>() < pixels {
                kind = "patch";
                for r in boxes {
                    blocks.push(json!([r.left, r.top, r.png(rgb, width)?]));
                }
            }
        } else if continuous {
            let diff = Changes::scan(&self.previous, rgb, width, height);
            motion = width.is_multiple_of(2)
                && height.is_multiple_of(2)
                && diff.wide(pixels)
                && codecs.iter().any(|v| matches!(v.as_str(), "h264" | "hevc"))
                && self.retry_after.is_none_or(|until| now >= until);
            let recent = self
                .sampled
                .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(600));
            let attempt = motion && self.motion && recent;
            if attempt {
                let preference = if diff.count * 100 >= pixels * 55 {
                    ["hevc", "h264"]
                } else {
                    ["h264", "hevc"]
                };
                for codec in preference {
                    if self.codec.is_some_and(|old| old != codec)
                        || !codecs.iter().any(|v| v == codec)
                    {
                        continue;
                    }
                    let key = !restoring;
                    if let Some(payload) = video(codec, key).filter(|v| !v.is_empty()) {
                        next_codec = Some(codec);
                        packet = Some(
                            json!({"seq":seq,"base":self.seq,"size":size,"kind":codec,"key":key,"data":payload}),
                        );
                        break;
                    }
                }
                if packet.is_none() {
                    self.retry_after = Some(now + Duration::from_secs(2));
                    motion = false;
                }
            } else if !restoring {
                let boxes = diff.boxes(&self.previous, rgb, width);
                let area: usize = boxes.iter().map(|r| r.area()).sum();
                if area < pixels {
                    kind = "patch";
                    // Encoding the entire screen again to compare byte sizes stalls
                    // pointer updates. The patch set is already disjoint and bounded.
                    for r in boxes {
                        blocks.push(json!([r.left, r.top, r.png(rgb, width)?]));
                    }
                }
            }
        }
        let result = if let Some(packet) = packet {
            packet
        } else {
            if restoring {
                motion = false;
            }
            if kind == "full" && blocks.is_empty() {
                blocks.push(json!([0, 0, full.png(rgb, width)?]));
            }
            if kind != "same" {
                self.digest = format!("{:x}", Sha256::digest(rgb));
            }
            let reference = (kind != "full").then_some(self.seq);
            json!({"seq":seq,"base":reference,"size":size,"kind":kind,"sha256":self.digest,"blocks":blocks})
        };
        if kind != "same" {
            self.previous.clear();
            self.previous.extend_from_slice(rgb);
        }
        self.seq = seq;
        self.size = size;
        self.sampled = Some(now);
        self.codec = next_codec;
        self.motion = motion;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(enc: &mut Encoder, rgb: &[u8], width: usize, height: usize) -> Value {
        enc.encode(
            rgb,
            width,
            height,
            Some(enc.seq()),
            &["hevc".into(), "h264".into()],
            &mut |_, _| Some("AQID".into()),
        )
        .unwrap()
    }

    #[test]
    fn desktop_tiles_cover_odd_edges_without_overlap() {
        let (w, h) = (1921, 1081);
        let old = vec![0; w * h * 3];
        let mut new = old.clone();
        for (x, y) in [
            (0, 0),
            (w - 1, h - 1),
            (95, 1),
            (32, 0),
            (0, 33),
            (31, 65),
            (63, 65),
        ] {
            new[(y * w + x) * 3 + 2] = 1;
        }
        let boxes = Changes::desktop_boxes(&old, &new, w, h);
        assert!((2..=32).contains(&boxes.len()));
        let mut restored = old;
        for r in boxes {
            for y in r.top..r.bottom {
                let range = (y * w + r.left) * 3..(y * w + r.right) * 3;
                restored[range.clone()].copy_from_slice(&new[range]);
            }
        }
        assert!(restored == new);
    }

    #[test]
    fn sparse_and_resync() {
        let mut e = Encoder::default();
        let mut rgb = vec![255; 620 * 440 * 3];
        let init = push(&mut e, &rgb, 620, 440);
        assert!(init["base"].is_null());
        assert_eq!(init["kind"], "full");
        assert_eq!(init["seq"], 1);
        assert_eq!(push(&mut e, &rgb, 620, 440)["kind"], "same");
        for offset in [2, 3 * (439 * 620 + 10) + 1, 3 * (440 * 620 - 1)] {
            rgb[offset] = 254;
        }
        let packet = push(&mut e, &rgb, 620, 440);
        assert_eq!(packet["kind"], "patch");
        assert_eq!(packet["sha256"], format!("{:x}", Sha256::digest(&rgb)));
        assert_eq!(packet["blocks"].as_array().unwrap().len(), 3);
        let recovered = e
            .encode(&rgb, 620, 440, Some(1), &[], &mut |_, _| panic!())
            .unwrap();
        assert_eq!(recovered["kind"], "full");
        assert_eq!(recovered["seq"], 4);
        assert_eq!(push(&mut e, &rgb, 440, 620)["kind"], "full");
    }

    #[test]
    fn motion_and_lossless_restoration() {
        let mut e = Encoder::default();
        let mut rgb = vec![0; 128 * 128 * 3];
        push(&mut e, &rgb, 128, 128);
        for n in 1..=3 {
            // 25% changes spread across all tiles.
            for i in (0..rgb.len()).step_by(12) {
                rgb[i] = n;
            }
            let packet = push(&mut e, &rgb, 128, 128);
            if n > 1 {
                assert_eq!(packet["kind"], "h264");
                assert_eq!(packet["key"], n == 2);
                assert_eq!(packet["base"], n);
            }
        }
        rgb[1] = 18;
        assert_eq!(push(&mut e, &rgb, 128, 128)["kind"], "full");
        assert_eq!(push(&mut e, &rgb, 128, 128)["kind"], "same");
        rgb.fill(20);
        push(&mut e, &rgb, 128, 128);
        rgb.fill(50);
        let packet = push(&mut e, &rgb, 128, 128);
        assert_eq!(packet["kind"], "hevc");
        assert_eq!(packet["key"], true);
        assert_eq!(push(&mut e, &rgb, 128, 128)["kind"], "full");
    }

    #[test]
    fn video_failure_forces_full() {
        let mut e = Encoder::default();
        let mut rgb = vec![0; 64 * 64 * 3];
        for i in 0..3 {
            rgb.fill(i);
            push(&mut e, &rgb, 64, 64);
        }
        rgb.fill(40);
        let mut called = false;
        let packet = e
            .encode(&rgb, 64, 64, Some(3), &["hevc".into()], &mut |name, key| {
                assert_eq!(name, "hevc");
                assert!(!key);
                called = true;
                None
            })
            .unwrap();
        assert!(called);
        assert_eq!(packet["kind"], "full");
        assert!(packet["base"].is_null());
        assert_eq!(push(&mut e, &rgb, 64, 64)["kind"], "same");
    }

    #[test]
    fn reject_malformed_input_and_skip_odd_video() {
        let mut e = Encoder::default();
        assert!(e.encode(&[], 0, 0, None, &[], &mut |_, _| None).is_err());
        assert!(e.encode(&[0], 1, 1, None, &[], &mut |_, _| None).is_err());
        assert_eq!(e.seq(), 0);
        for n in 0..4 {
            assert_eq!(push(&mut e, &vec![n; 65 * 65 * 3], 65, 65)["kind"], "full");
        }
    }
}
