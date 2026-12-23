//! Ordered RGB stream. The only reference for a lossless patch is a lossless frame.
#[cfg(any(windows, target_os = "macos"))]
mod motion;
#[cfg(any(windows, target_os = "macos"))]
mod preview;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
#[cfg(any(test, not(any(windows, target_os = "macos"))))]
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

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

#[derive(Default)]
pub struct Encoder {
    seq: u64,
    size: [usize; 2],
    previous: Vec<u8>,
    digest: String,
    fast: bool,
    preview: bool,
    #[cfg(any(windows, target_os = "macos"))]
    large_at: Option<Instant>,
    #[cfg(any(windows, target_os = "macos"))]
    anchor: Vec<u8>,
    // HD6 keeps one exact reference only while lossy frames are on screen.
    #[cfg(any(windows, target_os = "macos"))]
    repair_base: Vec<u8>,
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) compact_preview: bool,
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
        // Compare independent 32-row bands, then merge in raster order so
        // scheduling cannot change strip layout or the protocol's 32-box cap.
        const COLUMNS: usize = 3840 / TILE;
        let row = w * 3;
        let scan = |(a, b): (&[u8], &[u8])| {
            let mut dirty = [false; COLUMNS];
            if a != b {
                for (x, y) in a.chunks_exact(row).zip(b.chunks_exact(row)) {
                    if x != y {
                        for (slot, (u, v)) in dirty
                            .iter_mut()
                            .zip(x.chunks(TILE * 3).zip(y.chunks(TILE * 3)))
                        {
                            *slot = *slot || u != v;
                        }
                    }
                }
            }
            dirty
        };
        #[cfg(not(windows))]
        let rows: Vec<[bool; COLUMNS]> = Vec::new();
        #[cfg(windows)]
        let mut rows = Vec::new();
        #[cfg(windows)]
        if old.len() >= 3_000_000 {
            use rayon::prelude::*;
            old.par_chunks(row * TILE)
                .zip(new.par_chunks(row * TILE))
                .with_min_len(6)
                .map(scan)
                .collect_into_vec(&mut rows);
        }
        // If fragmented changes exceed the protocol limit, bound each
        // horizontal band separately instead of transmitting the whole screen.
        let mut bands = [None::<Rect>; 32];
        let band_rows = h.div_ceil(TILE).div_ceil(32) * TILE;
        for top in (0..h).step_by(TILE) {
            let bottom = (top + TILE).min(h);
            let local;
            let flags = if let Some(flags) = rows.get(top / TILE) {
                flags
            } else {
                let range = top * row..bottom * row;
                local = scan((&old[range.clone()], &new[range]));
                &local
            };
            let dirty = &flags[..w.div_ceil(TILE)];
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
                let band = bands[top / band_rows].get_or_insert(Rect {
                    left,
                    top,
                    right,
                    bottom,
                });
                band.left = band.left.min(left);
                band.right = band.right.max(right);
                band.bottom = bottom;
                if out.len() > 32 {
                    continue;
                }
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
                }
            }
        }
        if out.len() > 32 {
            out = bands.into_iter().flatten().collect();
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

    #[cfg(any(windows, target_os = "macos"))]
    fn begin_preview(&mut self, rgb: &[u8], repair: bool, checksum: &str) {
        if repair && !self.preview {
            self.repair_base = std::mem::take(&mut self.previous);
        }
        self.previous.resize(rgb.len(), 0);
        self.previous.copy_from_slice(rgb);
        self.preview = true;
        self.digest = checksum.to_owned();
    }

    // HD2 uses a PNG keyframe, then independently bounded RGB strips.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn encode_fast(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
        base: Option<u64>,
    ) -> Result<Value, &'static str> {
        self.encode_motion(
            rgb, width, height, base, false, false, false, false, None, None,
        )
    }
    #[cfg(any(windows, target_os = "macos"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_motion(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
        base: Option<u64>,
        motion: bool,
        adaptive: bool,
        cache: bool,
        repair: bool,
        damage: Option<[usize; 4]>,
        video: Option<&mut crate::Video<'_>>,
    ) -> Result<Value, &'static str> {
        use rayon::prelude::*;
        let mut copy = None;
        let mut restored = Vec::new();
        if !(1..=3840).contains(&width) || !(1..=2160).contains(&height) {
            return Err("unsupported_window_size");
        }
        if rgb.len() != width * height * 3 {
            return Err("expected_rgb");
        }
        let seq = self.seq.checked_add(1).ok_or("sequence_overflow")?;
        let size = [width, height];
        let continuous = self.fast && base == Some(self.seq) && size == self.size;
        let mut kind = "full";
        let mut blocks = vec![];
        if !continuous || !repair {
            self.repair_base = Vec::new();
        }
        let mut repairing = false;
        if continuous && !self.preview && self.previous == rgb {
            kind = "same";
        } else {
            let hash = || {
                blake3::Hasher::new()
                    .update_rayon(rgb)
                    .finalize()
                    .to_hex()
                    .to_string()
            };
            if continuous {
                kind = "patch";
                // DXGI's exact bounds avoid tile padding around moving windows.
                // Hints never determine which pixels are actually transmitted.
                let hint =
                    damage.filter(|&[l, t, r, b]| l < r && t < b && r <= width && b <= height);
                let motion = motion && !self.preview;
                let mut find_changes = || {
                    if motion && let Some([left, top, right, bottom]) = hint {
                        copy = motion::predict(
                            &mut self.previous,
                            rgb,
                            width,
                            &[Rect {
                                left,
                                top,
                                right,
                                bottom,
                            }],
                        );
                    }
                    let mut boxes = if motion && hint.is_none() {
                        let candidates = Changes::desktop_boxes(&self.previous, rgb, width, height);
                        copy = motion::predict(&mut self.previous, rgb, width, &candidates);
                        Some(candidates)
                    } else {
                        None
                    };
                    if let Some(rect) = copy {
                        if cache && self.anchor.len() == rgb.len() {
                            restored =
                                motion::restore(&self.anchor, &mut self.previous, rgb, width, rect);
                        }
                        boxes = None;
                    }
                    boxes.unwrap_or_else(|| {
                        Changes::desktop_boxes(&self.previous, rgb, width, height)
                    })
                };
                // Windows DXGI supplies damage on moving desktops. Overlap the
                // full-frame checksum with prediction and residual scans. Only
                // previous is mutated, and hints never restrict verification.
                // Avoid speculative hashing for broad preview candidates.
                let parallel = cfg!(windows)
                    && motion
                    && video.is_none()
                    && rgb.len() >= 3_000_000
                    && hint.is_some_and(|[l, t, r, b]| {
                        !adaptive || (r - l) * (b - t) * 3 < width * height
                    });
                let (early, mut boxes) = if parallel {
                    let (digest, boxes) = rayon::join(hash, find_changes);
                    (Some(digest), boxes)
                } else {
                    (None, find_changes())
                };
                let area = boxes.iter().map(|r| r.area()).sum::<usize>();
                // A duplicate sample between two refreshes is not a stop.
                // Only substantial motion renews this grace period. Otherwise
                // a blinking caret could keep the desktop lossy indefinitely.
                let settling = |last: Option<Instant>| {
                    self.preview && last.is_some_and(|t| t.elapsed() < Duration::from_millis(85))
                };
                let keep_avc = self.codec == Some("h264") && settling(self.sampled);
                let keep_jpeg = self.codec.is_none() && settling(self.large_at);
                // Reuse the verified preview without extending its deadline.
                if repair && (keep_jpeg || (keep_avc && video.is_some())) && self.previous == rgb {
                    self.seq = seq;
                    return Ok(
                        json!({"seq":seq,"base":base,"size":size,"kind":"same","hold":true,"blake3":self.digest,"blocks":[]}),
                    );
                }
                let broad = area >= width * height / 8 && rgb != self.previous;
                // Predictable translations stay lossless. Video is useful for
                // sustained broad changes where a rectangle copy did not work.
                if let Some(encode) = video
                    && copy.is_none()
                    && (broad || keep_avc)
                    && width % 2 == 0
                    && height % 2 == 0
                    && self.retry_after.is_none_or(|t| Instant::now() >= t)
                {
                    let recent = self
                        .sampled
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(350));
                    if broad {
                        self.sampled = Some(Instant::now());
                    }
                    if recent {
                        let first = self.codec != Some("h264");
                        if let Some(payload) = encode("h264", first)
                            && !payload.is_empty()
                            && payload.len() <= 8 * 1024 * 1024
                        {
                            let digest = blake3::hash(payload.as_bytes()).to_hex().to_string();
                            self.begin_preview(rgb, repair, &digest);
                            self.codec = Some("h264");
                            self.large_at = None;
                            self.seq = seq;
                            return Ok(
                                json!({"seq":seq,"base":base,"size":size,"kind":"h264","blake3":digest,"blocks":[payload]}),
                            );
                        }
                        self.retry_after = Some(Instant::now() + Duration::from_secs(5));
                    }
                } else {
                    self.sampled = None;
                }
                let wide = area >= 400_000 && area * 3 >= width * height;
                if adaptive
                    && copy.is_none()
                    && (keep_jpeg
                        || (wide
                            && self
                                .large_at
                                .is_some_and(|t| t.elapsed() < Duration::from_millis(900))))
                    && let Some((checksum, frames)) =
                        preview::encode(rgb, width, height, self.compact_preview)
                {
                    self.begin_preview(rgb, repair, &checksum);
                    self.codec = None;
                    if wide {
                        self.large_at = Some(Instant::now());
                    }
                    self.seq = seq;
                    return Ok(
                        json!({"seq":seq,"base":base,"size":size,"kind":"mjpeg","blake3":checksum,"blocks":frames}),
                    );
                }
                if self.preview {
                    copy = None;
                    repairing = repair && self.repair_base.len() == rgb.len();
                    if repairing {
                        self.previous = std::mem::take(&mut self.repair_base);
                        boxes = Changes::desktop_boxes(&self.previous, rgb, width, height);
                        if boxes.is_empty() {
                            // A nonempty patch switches the viewer back to exact RGB.
                            boxes.push(Rect {
                                left: 0,
                                top: 0,
                                right: 1,
                                bottom: 1,
                            });
                        }
                    } else {
                        boxes = vec![Rect {
                            left: 0,
                            top: 0,
                            right: width,
                            bottom: height,
                        }];
                    }
                }
                let mut strips = Vec::new();
                for &r in &boxes {
                    let h = r.bottom - r.top;
                    let n = r.area().div_ceil(180_000).min(32 / boxes.len()).min(h);
                    for i in 0..n {
                        strips.push(Rect {
                            top: r.top + i * h / n,
                            bottom: r.top + (i + 1) * h / n,
                            ..r
                        });
                    }
                }
                let encode = || {
                    strips
                        .par_iter()
                        .map(|r| {
                            let mut raw = Vec::with_capacity(r.area() * 3);
                            for y in r.top..r.bottom {
                                raw.extend_from_slice(
                                    &rgb[(y * width + r.left) * 3..(y * width + r.right) * 3],
                                );
                            }
                            let data = STANDARD.encode(lz4_flex::block::compress(&raw));
                            json!([r.left, r.top, r.right - r.left, r.bottom - r.top, data])
                        })
                        .collect::<Vec<_>>()
                };
                (self.digest, blocks) = match early {
                    Some(digest) => (digest, encode()),
                    None => rayon::join(hash, encode),
                };
                // Avoid blocking the very first motion frame behind multiple
                // megabytes of raw strips. Never apply this to a repair frame.
                if adaptive
                    && !self.preview
                    && wide
                    && copy.is_none()
                    && blocks
                        .iter()
                        .filter_map(|b| b[4].as_str())
                        .map(str::len)
                        .sum::<usize>()
                        >= 1_500_000
                    && let Some((checksum, frames)) =
                        preview::encode(rgb, width, height, self.compact_preview)
                {
                    self.begin_preview(rgb, repair, &checksum);
                    self.codec = None;
                    self.large_at = Some(Instant::now());
                    self.seq = seq;
                    return Ok(
                        json!({"seq":seq,"base":base,"size":size,"kind":"mjpeg","blake3":checksum,"blocks":frames}),
                    );
                }
                for r in boxes {
                    for y in r.top..r.bottom {
                        let range = (y * width + r.left) * 3..(y * width + r.right) * 3;
                        self.previous[range.clone()].copy_from_slice(&rgb[range]);
                    }
                }
            } else {
                let full = Rect {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                };
                let (digest, png) = rayon::join(hash, || full.png(rgb, width));
                blocks.push(json!([0, 0, png?]));
                self.digest = digest;
                self.previous.clear();
                self.previous.extend_from_slice(rgb);
            }
        }
        let reference = continuous.then_some(self.seq);
        self.large_at = (adaptive
            && !self.preview
            && kind == "patch"
            && copy.is_none()
            && blocks
                .iter()
                .filter_map(|b| b[4].as_str())
                .map(str::len)
                .sum::<usize>()
                >= 750_000)
            .then(Instant::now);
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.repair_base = Vec::new();
        }
        self.preview = false;
        self.fast = true;
        self.codec = None;
        self.motion = false;
        self.seq = seq;
        self.size = size;
        let mut result = json!({"seq":seq,"base":reference,"size":size,"kind":kind,"blake3":self.digest,"blocks":blocks});
        if repairing {
            result["repair"] = json!(true);
        }
        if !continuous {
            if cache {
                self.anchor.clear();
                self.anchor.extend_from_slice(rgb);
                result["anchor"] = json!(true);
            } else {
                self.anchor = Vec::new();
            }
        }
        if !restored.is_empty() {
            result["restore"] = json!(restored);
        }
        if let Some(rect) = copy {
            result["copyRect"] = json!(rect);
        }
        Ok(result)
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
        if !(1..=3840).contains(&width) || !(1..=2160).contains(&height) {
            return Err("unsupported_window_size");
        }
        let pixels = width * height;
        if rgb.len() != pixels * 3 {
            return Err("expected_rgb");
        }
        let seq = self.seq.checked_add(1).ok_or("sequence_overflow")?;
        let size = [width, height];
        let now = Instant::now();
        let continuous = !self.fast && base == Some(self.seq) && size == self.size;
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
                self.digest = frame_digest(rgb);
            }
            let reference = (kind != "full").then_some(self.seq);
            json!({"seq":seq,"base":reference,"size":size,"kind":kind,"sha256":self.digest,"blocks":blocks})
        };
        if kind != "same" {
            self.previous.clear();
            self.previous.extend_from_slice(rgb);
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.repair_base = Vec::new();
        }
        self.preview = false;
        self.fast = false;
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

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn native_avc_is_negotiated_and_restores_lossless_pixels() {
        let mut encoder = Encoder::default();
        let mut keys = vec![];
        for (seq, pixel) in [10u8, 20, 30, 40, 40, 40, 40].into_iter().enumerate() {
            if seq == 5 {
                encoder.sampled = Some(Instant::now() - Duration::from_millis(100));
            }
            let packet = encoder
                .encode_motion(
                    &vec![pixel; 320 * 240 * 3],
                    320,
                    240,
                    Some(seq as u64),
                    true,
                    true,
                    true,
                    false,
                    None,
                    Some(&mut |codec, first| {
                        assert_eq!(codec, "h264");
                        keys.push(first);
                        Some("AQID".to_string())
                    }),
                )
                .unwrap();
            assert_eq!(
                packet["kind"],
                ["full", "patch", "h264", "h264", "h264", "patch", "same"][seq]
            );
            if seq == 5 {
                assert_eq!(
                    packet["blake3"],
                    blake3::hash(&vec![40; 320 * 240 * 3]).to_hex().to_string()
                );
                assert!(!packet["blocks"].as_array().unwrap().is_empty());
            }
        }
        assert_eq!(keys, vec![true, false, false]);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn expensive_motion_holds_preview_then_repairs_every_strip() {
        let (w, h) = (800, 600);
        let mut encoder = Encoder::default();
        let mut pixels = vec![0u8; w * h * 3];
        let encode = |e: &mut Encoder, p: &[u8]| {
            e.encode_motion(p, w, h, Some(e.seq), false, true, true, false, None, None)
                .unwrap()
        };
        assert_eq!(encode(&mut encoder, &pixels)["kind"], "full");
        let mut seed = 42u32;
        for b in &mut pixels {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *b = (seed >> 24) as u8;
        }
        assert_eq!(encode(&mut encoder, &pixels)["kind"], "mjpeg");
        let last = encoder.large_at;
        pixels[0] ^= 1;
        assert_eq!(encode(&mut encoder, &pixels)["kind"], "mjpeg");
        assert_eq!(encoder.large_at, last);
        encoder.large_at = Some(Instant::now() - Duration::from_millis(100));
        let repair = encode(&mut encoder, &pixels);
        assert_eq!(repair["kind"], "patch");
        let mut rows = 0;
        for strip in repair["blocks"].as_array().unwrap() {
            assert_eq!(strip[0], 0);
            assert_eq!(strip[1], rows);
            assert_eq!(strip[2], w);
            rows += strip[3].as_u64().unwrap();
        }
        assert_eq!(rows, h as u64);
        assert_eq!(repair["blake3"], blake3::hash(&pixels).to_hex().to_string());
        assert_eq!(encode(&mut encoder, &pixels)["kind"], "same");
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
    fn fragmented_damage_stays_local() {
        let (w, h) = (1921, 1081);
        let mut old = vec![0; w * h * 3];
        let mut new = old.clone();
        for y in (0..h).step_by(32) {
            for x in (0..256).step_by(64) {
                new[(y * w + x) * 3] = 1;
            }
        }
        let rects = Changes::desktop_boxes(&old, &new, w, h);
        assert!(rects.len() <= 32);
        for r in rects {
            assert!(r.right <= 256);
            for row in r.top..r.bottom {
                let range = (row * w + r.left) * 3..(row * w + r.right) * 3;
                old[range.clone()].copy_from_slice(&new[range]);
            }
        }
        assert_eq!(old, new);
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

#[cfg(all(test, any(windows, target_os = "macos")))]
mod repair_tests;
