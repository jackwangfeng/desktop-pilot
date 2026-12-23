//! One bounded translation per frame. The prediction is only a compression
//! hint: the encoder diffs against it and sends all residuals losslessly.
use super::Rect;

fn match_score(old: &[u8], new: &[u8], width: usize, b: Rect, dx: isize, dy: isize) -> bool {
    let mut hits = 0;
    let mut misses = 0;
    for y in (b.top..b.bottom).step_by(23) {
        for x in (b.left..b.right - 7).step_by(31) {
            let src = ((y.wrapping_add_signed(-dy)) * width + x.wrapping_add_signed(-dx)) * 3;
            let dst = (y * width + x) * 3;
            let want = &new[dst..dst + 24];
            if want == &old[src..src + 24] {
                if want != &old[dst..dst + 24] {
                    hits += 1;
                }
            } else {
                misses += 1;
            }
        }
    }
    hits >= 8 && hits > misses * 2
}

// Search a few textured anchors near the middle of the largest dirty
// rectangle. Bound the work even for noisy images and repetitive text.
pub(super) fn predict(
    old: &mut [u8],
    new: &[u8],
    width: usize,
    boxes: &[Rect],
) -> Option<[usize; 6]> {
    let b = *boxes.iter().max_by_key(|r| r.area())?;
    let (w, h) = (b.right - b.left, b.bottom - b.top);
    if b.area() < 90_000 || w < 128 || h < 96 {
        return None;
    }
    let mut anchors = 0;
    let mut tried = Vec::new();
    for part in [2, 1, 3] {
        let x = b.left + w * part / 4;
        let lo = b.left.max(x.saturating_sub(192));
        let hi = b.right.min(x + 192 + 72);
        for k in 0..64 {
            let y = b.top + (h / 3 + k * 7) % h;
            let off = (y * width + x) * 3;
            let key = &new[off..off + 72];
            if key == &old[off..off + 72] || key.chunks_exact(3).all(|p| p == &key[..3]) {
                continue;
            }
            anchors += 1;
            if anchors > 5 {
                return None;
            }
            let finder = memchr::memmem::Finder::new(key);
            for n in 0..=384isize {
                let delta = if n % 2 == 0 { n / 2 } else { -(n + 1) / 2 };
                let sy = y.wrapping_add_signed(delta);
                if !(b.top..b.bottom).contains(&sy) {
                    continue;
                }
                let line = &old[(sy * width + lo) * 3..(sy * width + hi) * 3];
                for i in finder.find_iter(line).take(3) {
                    if i % 3 != 0 {
                        continue;
                    }
                    let dx = x as isize - (lo + i / 3) as isize;
                    let dy = -delta;
                    if tried.contains(&(dx, dy)) {
                        continue;
                    }
                    if tried.len() >= 12 {
                        return None;
                    }
                    tried.push((dx, dy));
                    let dst = Rect {
                        left: b.left + dx.max(0) as usize,
                        top: b.top + dy.max(0) as usize,
                        right: b.right - (-dx).max(0) as usize,
                        bottom: b.bottom - (-dy).max(0) as usize,
                    };
                    if dst.right < dst.left + 64
                        || dst.bottom < dst.top + 48
                        || !match_score(old, new, width, dst, dx, dy)
                    {
                        continue;
                    }
                    let (sx, sy) = (
                        dst.left.wrapping_add_signed(-dx),
                        dst.top.wrapping_add_signed(-dy),
                    );
                    let (w, h) = (dst.right - dst.left, dst.bottom - dst.top);
                    for i in 0..h {
                        let row = if dy > 0 { h - i - 1 } else { i };
                        let src = ((sy + row) * width + sx) * 3;
                        let to = ((dst.top + row) * width + dst.left) * 3;
                        old.copy_within(src..src + w * 3, to);
                    }
                    return Some([sx, sy, dst.left, dst.top, w, h]);
                }
            }
        }
    }
    None
}

// Source minus destination is at most two non-overlapping strips. Reuse
// the lossless keyframe only if every exposed pixel still matches.
pub(super) fn restore(
    anchor: &[u8],
    old: &mut [u8],
    new: &[u8],
    width: usize,
    [sx, sy, x, y, w, h]: [usize; 6],
) -> Vec<[usize; 6]> {
    let dx = sx.abs_diff(x).min(w);
    let dy = sy.abs_diff(y).min(h);
    let mut out = vec![];
    for (l, t, r, b) in [
        (if sx < x { sx } else { sx + w - dx }, sy, dx, h),
        (
            sx + if sx < x { dx } else { 0 },
            if sy < y { sy } else { sy + h - dy },
            w - dx,
            dy,
        ),
    ] {
        if r == 0 || b == 0 {
            continue;
        }
        let row = |j| {
            let p = (j * width + l) * 3;
            p..p + r * 3
        };
        if (t..t + b).all(|j| anchor[row(j)] == new[row(j)]) {
            for j in t..t + b {
                old[row(j)].copy_from_slice(&anchor[row(j)]);
            }
            out.push([l, t, l, t, r, b]);
        }
    }
    out
}
