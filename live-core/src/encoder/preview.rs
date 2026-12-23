//! Independent JPEG strips for consecutive expensive, non-translating frames.
//! A preview is never a lossless reference. After a brief settling interval refresh
//! every pixel. Use the original dimensions for pointer and monitor mapping.
use base64::{Engine, engine::general_purpose::STANDARD};
use rayon::prelude::*;
use serde_json::{Value, json};

pub(super) fn encode(
    rgb: &[u8],
    w: usize,
    h: usize,
    compact: bool,
) -> Option<(String, Vec<Value>)> {
    let step = if w * h > 2_000_000 { 2 } else { 1 };
    let width = w.div_ceil(step);
    let height = h.div_ceil(step);
    let n = height.div_ceil(128);
    let strips: Vec<Vec<u8>> = (0..n)
        .into_par_iter()
        .map(|i| {
            let first = i * 128;
            let rows = 128.min(height - first);
            let mut jpeg = Vec::new();
            let mut scaled = Vec::new();
            let pixels = if step == 1 {
                &rgb[first * w * 3..(first + rows) * w * 3]
            } else {
                scaled.reserve(width * rows * 3);
                for y in first..first + rows {
                    let top = y * 2;
                    let bottom = (top + 1).min(h - 1);
                    for x in (0..w).step_by(2) {
                        let a = (top * w + x) * 3;
                        let b = (bottom * w + x) * 3;
                        let d = if x + 1 < w { 3 } else { 0 };
                        for k in 0..3 {
                            let sum = rgb[a + k] as u16
                                + rgb[a + d + k] as u16
                                + rgb[b + k] as u16
                                + rgb[b + d + k] as u16;
                            scaled.push(((sum + 2) / 4) as u8);
                        }
                    }
                }
                &scaled[..]
            };
            jpeg_encoder::Encoder::new(&mut jpeg, if compact { 56 } else { 78 })
                .encode(
                    pixels,
                    width as u16,
                    rows as u16,
                    jpeg_encoder::ColorType::Rgb,
                )
                .ok()?;
            Some(jpeg)
        })
        .collect::<Option<_>>()?;
    let mut hash = blake3::Hasher::new();
    let blocks = strips
        .into_iter()
        .map(|bytes| {
            hash.update(&(bytes.len() as u32).to_le_bytes());
            hash.update(&bytes);
            json!(STANDARD.encode(bytes))
        })
        .collect();
    Some((hash.finalize().to_hex().to_string(), blocks))
}
