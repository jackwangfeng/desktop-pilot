//! Bounded HD4 motion preview. Only the compressed strips are hashed here;
//! full and residual frames retain their exact RGB digest checks.
use super::*;
use rayon::prelude::*;

pub(super) fn decode(
    w: usize,
    h: usize,
    blocks: &[Value],
    digest: &str,
) -> Result<Vec<u8>, &'static str> {
    let step = if w * h > 2_000_000 { 2 } else { 1 };
    let width = w.div_ceil(step);
    let height = h.div_ceil(step);
    if blocks.len() != height.div_ceil(128) {
        return Err("invalid_blocks");
    }
    let mut hash = blake3::Hasher::new();
    let mut buffers = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        let rows = 128.min(height - i * 128);
        let text = block.as_str().ok_or("invalid_block")?;
        if text.len() > 8192 + width * rows * 8 {
            return Err("invalid_block");
        }
        let bytes = STANDARD.decode(text).map_err(|_| "invalid_block")?;
        hash.update(&(bytes.len() as u32).to_le_bytes());
        hash.update(&bytes);
        buffers.push(bytes);
    }
    if hash.finalize().to_hex().as_str() != digest {
        return Err("corrupt_frame");
    }
    let mut rgba = vec![255; w * h * 4];
    rgba.par_chunks_mut(w * 128 * step * 4)
        .zip(buffers.par_iter())
        .try_for_each(|(target, data)| {
            let rows = (target.len() / (w * 4)).div_ceil(step);
            let mut decoder = jpeg_decoder::Decoder::new(&data[..]);
            decoder.set_max_decoding_buffer_size(width * rows * 3);
            decoder.read_info().map_err(|_| "invalid_jpeg")?;
            let info = decoder.info().ok_or("invalid_jpeg")?;
            if info.width as usize != width
                || info.height as usize != rows
                || info.pixel_format != jpeg_decoder::PixelFormat::RGB24
                || info.coding_process != jpeg_decoder::CodingProcess::DctSequential
            {
                return Err("invalid_jpeg");
            }
            let raw = decoder.decode().map_err(|_| "invalid_jpeg")?;
            if raw.len() != width * rows * 3 {
                return Err("invalid_jpeg");
            }
            if step == 1 {
                expand_pixels(&raw, target);
            } else {
                for (y, row) in target.chunks_exact_mut(w * 4).enumerate() {
                    let start = (y / 2) * width * 3;
                    for (pair, pixel) in row
                        .chunks_mut(8)
                        .zip(raw[start..start + width * 3].chunks_exact(3))
                    {
                        pair[..3].copy_from_slice(pixel);
                        if pair.len() == 8 {
                            pair[4..7].copy_from_slice(pixel);
                        }
                    }
                }
            }
            Ok(())
        })?;
    Ok(rgba)
}
