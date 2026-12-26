//! Passive observations. No event grants input, verifies a goal or extends a session.
use super::*;
use std::collections::VecDeque;

const TILE: usize = 24;
const HISTORY: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Tile {
    signature: u64,
    heat: u8,
}

#[derive(Default)]
pub(super) struct Monitor {
    size: (usize, usize),
    tiles: Vec<Tile>,
    burst: u8,
    controls: Option<u64>,
    events: VecDeque<(Instant, Value)>,
    next: u64,
    #[cfg(target_os = "linux")]
    job: Option<(u64, thread::JoinHandle<&'static str>)>,
    #[cfg(target_os = "linux")]
    last_ocr: Option<Instant>,
}

impl Monitor {
    pub fn controls(&mut self, seq: u64, rows: &Value) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        rows.hash(&mut h);
        let digest = h.finish();
        if self
            .controls
            .replace(digest)
            .is_some_and(|last| last != digest)
        {
            self.record(seq, "controls_changed", None);
            self.burst = self.burst.max(2);
        }
    }

    pub fn interval(&self, heartbeat: Duration) -> Duration {
        let ms = match self.burst {
            3.. => 180,
            2 => 350,
            1 => 650,
            _ => 1500,
        };
        heartbeat.min(Duration::from_millis(ms))
    }

    fn record(&mut self, seq: u64, kind: &str, rect: Option<[usize; 4]>) {
        if self.events.len() >= 8 {
            // Keep a fleeting warning visible through unrelated background motion.
            let oldest = self
                .events
                .iter()
                .position(|(_, e)| {
                    !matches!(
                        e["signal"].as_str(),
                        Some("possible_error" | "human_verification" | "pending")
                    )
                })
                .unwrap_or(0);
            self.events.remove(oldest);
        }
        self.next += 1;
        self.events.push_back((
            Instant::now(),
            json!({"id":self.next,"seq":seq,"kind":kind,"region":rect}),
        ));
    }

    fn collect(&mut self) {
        #[cfg(target_os = "linux")]
        if self.job.as_ref().is_some_and(|(_, j)| j.is_finished()) {
            let (id, j) = self.job.take().unwrap();
            let signal = j.join().unwrap_or("unavailable");
            if let Some((_, e)) = self.events.iter_mut().find(|(_, e)| e["id"] == id) {
                e["signal"] = json!(signal);
            }
        }
        self.events.retain(|(t, _)| t.elapsed() < HISTORY);
    }
    pub fn checking_since(&self, since: Instant) -> bool {
        self.events
            .iter()
            .any(|(t, e)| *t >= since && e["signal"] == "pending")
    }
    pub fn interrupted(&mut self) -> bool {
        self.collect();
        self.events.iter().any(|(_, e)| {
            matches!(
                e["signal"].as_str(),
                Some("human_verification" | "possible_error")
            )
        })
    }
    pub fn report(&mut self, shot: &mut Value) {
        self.collect();
        if !self.events.is_empty() {
            shot["recent_events"] = Value::Array(
                self.events
                    .iter()
                    .map(|(t, e)| {
                        let mut event = e.clone();
                        event["age_ms"] = json!(t.elapsed().as_millis());
                        event
                    })
                    .collect(),
            );
        }
    }

    pub fn frame(&mut self, seq: u64, size: (usize, usize), rgb: &[u8], action: bool) {
        self.collect();
        let (w, h) = size;
        if w == 0 || h == 0 || w.checked_mul(h).and_then(|v| v.checked_mul(3)) != Some(rgb.len()) {
            return;
        }
        let cols = w.div_ceil(TILE);
        let rows = h.div_ceil(TILE);
        let first = self.size != size;
        if first {
            if self.size != (0, 0) {
                self.record(seq, "display_changed", None);
            }
            self.size = size;
            self.tiles = (0..cols * rows).map(|_| Tile::default()).collect();
        }
        self.burst = if action {
            4
        } else {
            self.burst.saturating_sub(1)
        };
        // Compare samples with the preceding observation, never with the action baseline.
        let mut changed = vec![false; self.tiles.len()];
        let mut count = 0;
        for (i, t) in self.tiles.iter_mut().enumerate() {
            let x = i % cols * TILE;
            let y = i / cols * TILE;
            let mut hash = 0u64;
            for yy in (y..(y + TILE).min(h)).step_by(4) {
                for xx in (x..(x + TILE).min(w)).step_by(4) {
                    let pos = (yy * w + xx) * 3;
                    let sample = u32::from_le_bytes([rgb[pos], rgb[pos + 1], rgb[pos + 2], 0]);
                    hash = hash.wrapping_mul(16777619) ^ sample as u64;
                }
            }
            if !first && hash != t.signature {
                changed[i] = t.heat < 4;
                count += usize::from(changed[i]);
                t.heat = (t.heat + 2).min(8);
            } else {
                t.heat = t.heat.saturating_sub(1);
            }
            t.signature = hash;
        }
        if count == 0 {
            return;
        }
        if count * 3 > changed.len() {
            self.record(seq, "large_redraw", None);
            self.burst = self.burst.max(2);
            return;
        }
        // Separate simultaneous changes, so a distant clock cannot enlarge a crop.
        let mut regions = Vec::new();
        for i in 0..changed.len() {
            if !std::mem::take(&mut changed[i]) {
                continue;
            }
            let mut stack = vec![i];
            let (mut l, mut t, mut r, mut b, mut area) = (cols, rows, 0, 0, 0);
            while let Some(index) = stack.pop() {
                area += 1;
                let (x, y) = (index % cols, index / cols);
                l = l.min(x);
                t = t.min(y);
                r = r.max(x);
                b = b.max(y);
                for yy in y.saturating_sub(1)..=(y + 1).min(rows - 1) {
                    for xx in x.saturating_sub(1)..=(x + 1).min(cols - 1) {
                        let n = yy * cols + xx;
                        if std::mem::take(&mut changed[n]) {
                            stack.push(n);
                        }
                    }
                }
            }
            if area < 3 || l == r {
                continue;
            }
            let left = (l * TILE).saturating_sub(12);
            let top = (t * TILE).saturating_sub(12);
            regions.push((
                area,
                [
                    left,
                    top,
                    ((r + 1) * TILE + 12).min(w) - left,
                    ((b + 1) * TILE + 12).min(h) - top,
                ],
            ));
        }
        regions.sort_unstable_by_key(|r| std::cmp::Reverse(r.0));
        for (_, rect) in regions.into_iter().take(2) {
            self.burst = self.burst.max(2);
            self.record(seq, "local_change", Some(rect));
            #[cfg(target_os = "linux")]
            self.recognize(rgb, w, rect);
        }
    }

    #[cfg(target_os = "linux")]
    fn recognize(&mut self, rgb: &[u8], stride: usize, [x, y, w, h]: [usize; 4]) {
        if self.job.is_some()
            || w * h > 240_000
            || self
                .last_ocr
                .is_some_and(|t| t.elapsed() < Duration::from_millis(600))
        {
            return;
        }
        let mut pixels = Vec::with_capacity(w * h * 4);
        for yy in y..y + h {
            let start = (yy * stride + x) * 3;
            for p in rgb[start..start + w * 3].chunks_exact(3) {
                pixels.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
        // One bounded in-memory crop per session. No transcript or image leaves this worker.
        if let Ok(job) = thread::Builder::new()
            .name("desktop-event".into())
            .spawn(move || {
                task::goal::event_signal(w as u32, h as u32, &pixels).unwrap_or("unavailable")
            })
        {
            self.events.back_mut().unwrap().1["signal"] = json!("pending");
            self.job = Some((self.next, job));
            self.last_ocr = Some(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_and_repeating_tiles_back_off_without_masking_a_new_region() {
        let mut m = Monitor::default();
        #[cfg(target_os = "linux")]
        {
            m.last_ocr = Some(Instant::now());
        }
        let mut rgb = vec![0; 480 * 240 * 3];
        let idle = m.interval(HEARTBEAT);
        m.frame(1, (480, 240), &rgb, false);
        m.frame(2, (480, 240), &rgb, true);
        assert!(m.interval(HEARTBEAT) < idle);
        assert!(m.events.is_empty());
        for i in 3..14 {
            rgb[..480 * 24 * 3].fill(if i % 2 == 0 { 0 } else { 255 });
            m.frame(i, (480, 240), &rgb, false);
        }
        assert_eq!(m.interval(HEARTBEAT), idle);
        assert_eq!(m.events.len(), 2);
        for row in 120..144 {
            rgb[row * 480 * 3..(row * 480 + 96) * 3].fill(255);
        }
        m.frame(14, (480, 240), &rgb, false);
        assert_eq!(
            m.events.back().unwrap().1["region"],
            json!([0, 108, 108, 48])
        );
        m.frame(15, (480, 240), &rgb, false);
        assert_eq!(m.events.len(), 3);
    }

    #[test]
    fn reports_are_bounded_and_never_copy_control_labels() {
        let mut m = Monitor::default();
        for i in 1..20 {
            let rows = json!([{"name":"private","enabled":i%2==0}]);
            m.controls(i, &rows);
            m.controls(i, &rows);
        }
        let mut shot = json!({});
        m.report(&mut shot);
        assert!(!shot.to_string().contains("private"));
        assert_eq!(shot["recent_events"].as_array().unwrap().len(), 8);
        assert_eq!(shot["recent_events"][7]["id"], 18);
        for (at, _) in &mut m.events {
            *at -= HISTORY;
        }
        let mut empty = json!({});
        m.report(&mut empty);
        assert_eq!(empty, json!({}));
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires Tesseract and Pillow"]
    fn error_survives_disappearing_notification() {
        let out = std::process::Command::new("python3")
            .args([
                "-c",
                r#"
import sys
from PIL import Image,ImageDraw,ImageFont
im=Image.new('RGB',(800,480),'white')
g=ImageDraw.Draw(im)
g.rectangle((180,180,620,260),fill='#282828')
g.text((216,195),'Upload failed',fill='white',font=ImageFont.truetype('DejaVuSans.ttf',36))
sys.stdout.buffer.write(im.tobytes())
"#,
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        let base = vec![255; 800 * 480 * 3];
        let mut m = Monitor::default();
        m.frame(1, (800, 480), &base, false);
        m.frame(2, (800, 480), &out.stdout, true);
        m.frame(3, (800, 480), &base, false);
        let until = Instant::now() + Duration::from_secs(8);
        while m.job.is_some() && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
            m.collect();
        }
        let mut shot = json!({});
        m.report(&mut shot);
        assert_eq!(
            shot["recent_events"][0]["signal"], "possible_error",
            "{shot}"
        );
        assert!(!shot.to_string().contains("Upload"));
        for i in 4..32 {
            m.record(i, "large_redraw", None);
        }
        m.report(&mut shot);
        assert_eq!(shot["recent_events"][0]["signal"], "possible_error");
    }
}
