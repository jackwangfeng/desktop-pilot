// A returned output buffer is normally two captures behind. Repair it from
// the clean RGB surface using every intervening DXGI damage bound, including
// the old local cursor. An incomplete history always forces a full copy.
type Area = [i32; 4];

#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) bytes: Vec<u8>,
    pub(super) cursor: Option<Area>,
    revision: u64,
}

#[derive(Default)]
pub(super) struct History {
    recent: [(u64, Option<Area>); 2],
}

impl History {
    pub(super) fn record(&mut self, revision: u64, damage: Option<Area>) {
        if self.recent[0].0 != revision {
            self.recent[1] = self.recent[0];
            self.recent[0] = (revision, damage);
        }
    }

    pub(super) fn refresh(&self, out: &mut Snapshot, clean: &[u8], width: usize) {
        let revision = self.recent[0].0;
        let mut fallback = out.revision == 0
            || out.bytes.len() != clean.len()
            || revision.wrapping_sub(out.revision) > 2;
        if !fallback {
            // Consecutive positions of a moving window overlap heavily.
            // Read their union just once from the newest clean surface.
            let mut union: Option<Area> = None;
            let mut next = revision;
            for (id, area) in self.recent {
                if next == out.revision {
                    break;
                }
                let Some([l, t, r, b]) =
                    area.filter(|a| id == next && valid(*a, width, clean.len()))
                else {
                    fallback = true;
                    break;
                };
                union = Some(match union {
                    None => [l, t, r, b],
                    Some([x, y, z, w]) => [x.min(l), y.min(t), z.max(r), w.max(b)],
                });
                next = next.wrapping_sub(1);
            }
            if !fallback {
                if let Some(rect) = union {
                    copy_rect(clean, &mut out.bytes, width, rect);
                }
                if let Some(rect) = out.cursor {
                    if valid(rect, width, clean.len()) {
                        copy_rect(clean, &mut out.bytes, width, rect);
                    } else {
                        fallback = true;
                    }
                }
            }
        }
        if fallback {
            out.bytes.clear();
            out.bytes.extend_from_slice(clean);
        }
        out.cursor = None;
        out.revision = revision;
    }
}

fn valid([l, t, r, b]: Area, width: usize, len: usize) -> bool {
    l >= 0 && t >= 0 && r > l && b > t && r as usize <= width && b as usize <= len / (width * 3)
}

fn copy_rect(src: &[u8], dst: &mut [u8], width: usize, [l, t, r, b]: Area) {
    for y in t as usize..b as usize {
        let a = (y * width + l as usize) * 3;
        let z = (y * width + r as usize) * 3;
        dst[a..z].copy_from_slice(&src[a..z]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternating_buffers_match_full_copies_with_hidden_cursor_and_skips() {
        let mut clean = vec![0; 113 * 73 * 3];
        let mut history = History::default();
        let mut buffers = [Snapshot::default(), Snapshot::default()];
        for rev in 1..170 {
            let x = (rev * 47 % 100) as usize;
            let y = (rev * 23 % 70) as usize;
            for r in y..y + 3 {
                clean[(r * 113 + x) * 3..(r * 113 + x + 13) * 3].fill(rev as u8);
            }
            let rect = [x as i32, y as i32, x as i32 + 13, y as i32 + 3];
            history.record(
                rev,
                match rev % 15 {
                    0 => None,
                    1 => Some([-1, 0, 4, 1]),
                    _ => Some(rect),
                },
            );
            // A timeout must not erase dirty bounds for a buffer two revisions behind.
            history.record(rev, None);
            if rev % 11 == 0 {
                continue;
            }
            let out = &mut buffers[rev as usize % 2];
            history.refresh(out, &clean, 113);
            assert!(out.bytes == clean, "revision {rev}");
            if rev % 3 != 0 {
                out.bytes[0..30].fill(254);
                out.cursor = Some([0, 0, 10, 1]);
            }
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "synthetic 1440p CPU capture buffer comparison"]
fn benchmark_recycled_snapshot() {
    use std::{hint::black_box, time::Instant};
    let width = 2560;
    let mut clean = vec![17; width * 1440 * 3];
    let mut history = History::default();
    let mut buffers = [Snapshot::default(), Snapshot::default()];
    let mut baseline = vec![0; clean.len()];
    for (w, h) in [(128, 128), (1050, 730), (2560, 1440)] {
        let mut times = [vec![], vec![]];
        for i in 0..36 {
            let left = (i * 13) % (width - w + 1);
            for y in 0..h {
                let start = (y * width + left) * 3;
                clean[start..start + w * 3].fill(i as u8);
            }
            history.record(
                i as u64 + 1,
                if w == width {
                    None
                } else {
                    Some([left as i32, 0, (left + w) as i32, h as i32])
                },
            );
            let out = &mut buffers[i % 2];
            for pass in 0..2 {
                let side = (pass + i) % 2;
                let start = Instant::now();
                if side == 0 {
                    baseline.copy_from_slice(black_box(&clean));
                    black_box(&baseline);
                } else {
                    history.refresh(out, black_box(&clean), width);
                    black_box(&out.bytes);
                }
                if i >= 5 {
                    times[side].push(start.elapsed().as_micros());
                }
            }
            assert!(out.bytes == baseline);
        }
        for v in &mut times {
            v.sort_unstable();
        }
        println!(
            "snapshot,{w},{h},{},{},{},{}",
            times[0][15], times[1][15], times[0][29], times[1][29]
        );
    }
}
