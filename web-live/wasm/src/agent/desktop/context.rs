//! Derived hints only. Neither a group nor a past layout carries an input grant.
use super::*;
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub(super) struct Context {
    // Only retain fingerprints of public labels and geometry, never values or aliases.
    previous: Vec<u64>,
    layouts: VecDeque<(Vec<u64>, u64)>,
    serial: u64,
}

fn fingerprint(parts: &[&Value]) -> u64 {
    let mut h = DefaultHasher::new();
    for part in parts {
        part.hash(&mut h);
    }
    h.finish()
}

impl Context {
    pub(super) fn annotate(&mut self, shot: &mut Value) {
        let Some(rows) = shot["controls"].as_array().filter(|r| !r.is_empty()) else {
            self.previous.clear();
            return;
        };
        let groups = groups(rows);
        let mut layout = vec![];
        let mut seen = HashMap::new();
        for k in &self.previous {
            *seen.entry(*k).or_insert(0usize) += 1;
        }
        let mut fresh = vec![];
        let mut now = vec![];
        for row in rows {
            let k = fingerprint(&[
                &row["role"],
                &row["name"],
                &row["enabled"],
                &row["checked"],
                &row["actions"],
            ]);
            now.push(k);
            layout.push(fingerprint(&[&row["role"], &row["name"], &row["rect"]]));
            match seen.get_mut(&k) {
                Some(n) if *n > 0 => *n -= 1,
                _ => fresh.push(row["id"].clone()),
            }
        }
        let mut info = json!({"groups":groups});
        let partial = shot["controls_partial"] == true;
        if !partial && !self.previous.is_empty() {
            info["delta"] =
                json!({"new_or_changed_ids":fresh,"no_longer_seen":seen.values().sum::<usize>()});
        }
        if partial {
            self.previous.clear();
        } else {
            self.previous = now;
            layout.sort_unstable();
            let id = if let Some(i) = self.layouts.iter().position(|(l, _)| *l == layout) {
                let (_, id) = self.layouts.remove(i).unwrap();
                if i > 0 {
                    info["revisited"] = json!(true);
                }
                id
            } else {
                self.serial += 1;
                self.serial
            };
            self.layouts.push_front((layout, id));
            self.layouts.truncate(8);
            info["layout"] = json!(id);
        }
        shot["context"] = info;
    }
}

#[derive(Clone, Copy)]
struct Box2 {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}
impl Box2 {
    fn parse(r: &Value) -> Option<Self> {
        let [x, y, w, h]: [i32; 4] = serde_json::from_value(r.clone()).ok()?;
        (w > 0 && h > 0).then_some(Self {
            x: x.into(),
            y: y.into(),
            w: w.into(),
            h: h.into(),
        })
    }
    fn contains(self, b: Self) -> bool {
        self.x <= b.x
            && self.y <= b.y
            && self.x + self.w >= b.x + b.w
            && self.y + self.h >= b.y + b.h
            && self.w * self.h > b.w * b.h
    }
}

// Use one coordinate space per observation. Prefer the smallest enclosing card.
// Remaining peers are only grouped into lines when adjacent and vertically aligned.
fn groups(rows: &[Value]) -> Vec<Value> {
    let mut rects: Vec<_> = rows
        .iter()
        .filter_map(|r| Some((Box2::parse(&r["rect"])?, r["id"].as_str()?)))
        .collect();
    rects.sort_by_key(|(b, _)| (b.y, b.x));
    let mut members = vec![vec![]; rects.len()];
    let mut peers = vec![];
    for (i, (b, id)) in rects.iter().enumerate() {
        if let Some((p, _)) = rects
            .iter()
            .enumerate()
            .filter(|(_, (a, _))| a.contains(*b))
            .min_by_key(|(_, (a, _))| a.w * a.h)
        {
            members[p].push(*id);
        } else {
            peers.push(i)
        }
    }
    let mut out = vec![];
    for (i, ids) in members.iter().enumerate() {
        if !ids.is_empty() {
            out.push(json!({"container":rects[i].1,"ids":ids}));
        }
    }
    // A vertical stack of aligned labels and an action is common in grids.
    // Never infer a single target from a stack. Preserve reading order.
    let mut stacks: Vec<Vec<usize>> = vec![];
    for &i in &peers {
        let b = rects[i].0;
        if let Some(stack) = stacks.iter_mut().find(|stack| {
            let a = rects[*stack.last().unwrap()].0;
            let left = rects[stack[0]].0.x;
            (left - b.x).abs() <= 8
                && b.y >= a.y + a.h
                && b.y - a.y - a.h <= a.h.max(b.h).clamp(16, 64)
        }) {
            stack.push(i)
        } else {
            stacks.push(vec![i])
        }
    }
    for stack in stacks.iter().filter(|s| s.len() >= 3) {
        let ids: Vec<_> = stack.iter().map(|&i| rects[i].1).collect();
        out.push(json!({"column":ids}));
    }
    peers.sort_by_key(|&i| rects[i].0.x);
    let mut lines: Vec<Vec<usize>> = vec![];
    for i in peers {
        let b = rects[i].0;
        if let Some(line) = lines.iter_mut().find(|line| {
            let a = rects[*line.last().unwrap()].0;
            b.x >= a.x + a.w
                && b.x - a.x - a.w <= a.h.max(b.h).clamp(16, 96)
                && (2 * a.y + a.h - 2 * b.y - b.h).abs() <= a.h.min(b.h)
        }) {
            line.push(i)
        } else {
            lines.push(vec![i]);
        }
    }
    for line in lines.into_iter().filter(|l| l.len() > 1) {
        let ids: Vec<_> = line.iter().map(|&i| rects[i].1).collect();
        out.push(json!({"row":ids}));
    }
    out
}

// Look for four long, contrasting strokes around a visible label. A small
// corner badge, underline or mere text colour does not qualify. This is
// visual evidence only. Never change checked, enabled, actions or IDs.
pub(super) fn outlines(shot: &mut Value, d: &crate::Decoder) {
    let Some(rows) = shot["controls"].as_array() else {
        return;
    };
    if d.width.checked_mul(d.height).and_then(|n| n.checked_mul(3)) != Some(d.rgb.len()) {
        return;
    }
    let mut marked = Vec::new();
    for row in rows
        .iter()
        .filter(|r| r["role"] == "label" && r["web"] == true)
        .take(256)
    {
        let Ok(rect) = serde_json::from_value::<[usize; 4]>(row["frame_rect"].clone()) else {
            continue;
        };
        if outlined(&d.rgb, d.width, d.height, rect) {
            marked.push(json!({"id":row["id"],"name":row["name"]}));
        }
    }
    if !marked.is_empty() {
        shot["context"]["visual_emphasis"] = json!({"outlined_labels":marked,
            "meaning":"The text and all four surrounding edges share a contrasting colour. Compare peer options in the image. A badge alone is not selection. This hint cannot verify a selection."});
    }
}

fn outlined(rgb: &[u8], width: usize, height: usize, [x, y, w, h]: [usize; 4]) -> bool {
    if !(8..=1024).contains(&w)
        || !(8..=96).contains(&h)
        || x < 2
        || y < 2
        || x.checked_add(w)
            .is_none_or(|r| r >= width.saturating_sub(1))
        || y.checked_add(h)
            .is_none_or(|b| b >= height.saturating_sub(1))
    {
        return false;
    }
    let pixel = |x: usize, y: usize| -> &[u8] {
        let i = (y * width + x) * 3;
        &rgb[i..i + 3]
    };
    let distance = |a: &[u8], b: &[u8]| {
        a.iter()
            .zip(b)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0)
    };
    let margin = h.min(40);
    for top in (y.saturating_sub(margin).max(1)..=y).rev() {
        let ink = pixel(x + w / 2, top);
        let stroke = |x, y, dx, dy| {
            distance(ink, pixel(x, y)) <= 20 && distance(ink, pixel(x + dx, y + dy)) >= 60
        };
        let horizontal = |v| {
            (0..9)
                .filter(|i| stroke(x + (i + 1) * w / 10, v, 0, 1))
                .count()
                >= 8
        };
        if !horizontal(top) || !(y + h..=(y + h + margin).min(height - 2)).any(horizontal) {
            continue;
        }
        let vertical = |u| {
            (0..7)
                .filter(|i| stroke(u, y + (i + 1) * h / 8, 1, 0))
                .count()
                >= 6
        };
        if !(x.saturating_sub(margin)..x).any(vertical)
            || !(x + w..=(x + w + margin).min(width - 2)).any(vertical)
        {
            continue;
        }
        let mut ink_count = 0;
        for v in y + 1..y + h - 1 {
            for u in x + 1..x + w - 1 {
                if distance(pixel(u, v), ink) <= 36 {
                    ink_count += 1
                }
            }
        }
        if ink_count >= 4 && ink_count < w * h / 2 {
            return true;
        }
    }
    false
}

pub(super) fn crop(
    shot: &mut Value,
    region: &Value,
    d: &super::super::Decoder,
) -> Result<(), &'static str> {
    let [x, y, w, h]: [usize; 4] =
        serde_json::from_value(region.clone()).map_err(|_| "invalid_region")?;
    if w == 0
        || h == 0
        || x.checked_add(w).is_none_or(|r| r > d.width)
        || y.checked_add(h).is_none_or(|b| b > d.height)
        || d.width.checked_mul(d.height).and_then(|n| n.checked_mul(3)) != Some(d.rgb.len())
    {
        return Err("invalid_region");
    }
    shot["png_base64"] = json!(streams::encode(&d.rgb, d.width, [x, y, w, h])?);
    shot["image_region"] = region.clone();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_requires_all_edges_and_matching_ink() {
        for ink in [[12, 90, 230], [130, 15, 75], [20, 20, 20]] {
            let mut rgb = vec![245u8; 100 * 50 * 3];
            let draw = |rgb: &mut [u8], x: usize, y: usize| {
                let i = (100 * y + x) * 3;
                rgb[i..i + 3].copy_from_slice(&ink)
            };
            let matches = |rgb: &[u8]| outlined(rgb, 100, 50, [20, 14, 56, 18]);
            for x in 65..90 {
                for y in 2..10 {
                    draw(&mut rgb, x, y)
                }
            }
            assert!(!matches(&rgb));
            for x in 12..84 {
                draw(&mut rgb, x, 10);
                draw(&mut rgb, x, 38)
            }
            for y in 10..39 {
                draw(&mut rgb, 12, y);
                draw(&mut rgb, 84, y)
            }
            assert!(!matches(&rgb));
            for y in 17..27 {
                draw(&mut rgb, 45, y)
            }
            assert!(matches(&rgb));
            for y in 10..39 {
                rgb[(y * 100 + 12) * 3..(y * 100 + 13) * 3].fill(245)
            }
            assert!(!matches(&rgb));
        }
    }

    #[test]
    fn nested_cards_aligned_rows_and_columns_are_separate() {
        let rows = json!([
            {"id":"a","rect":[0,0,150,140]}, {"id":"b","rect":[10,10,120,90]},
            {"id":"c","rect":[15,15,30,20]}, {"id":"d","rect":[500,0,30,18]},
            {"id":"e","rect":[545,0,30,18]}, {"id":"f","rect":[500,28,50,22]},
            {"id":"g","rect":[500,64,60,26]}, {"id":"bad","rect":[0,0,0,22]}
        ]);
        let groups = groups(rows.as_array().unwrap());
        for expected in [
            json!({"container":"a","ids":["b"]}),
            json!({"container":"b","ids":["c"]}),
            json!({"row":["d","e"]}),
            json!({"column":["d","f","g"]}),
        ] {
            assert!(groups.contains(&expected), "{groups:?}");
        }
        assert_eq!(groups.len(), 4);
    }

    #[test]
    fn observations_do_not_reuse_ids_or_export_old_text() {
        let mut history = Context::default();
        let mut observe = |id: &str, name: &str, partial: bool| {
            let mut shot = json!({"controls":[{"id":id,"name":name,"value":"private","rect":[10,20,30,40]}],"controls_partial":partial});
            history.annotate(&mut shot);
            shot["context"].take()
        };
        let first = observe("c9", "before", false);
        let second = observe("c9", "after", false);
        assert_eq!(second["delta"]["new_or_changed_ids"], json!(["c9"]));
        let back = observe("c1", "before", false);
        assert_eq!(back["layout"], first["layout"]);
        assert_eq!(back["revisited"], true);
        for bad in ["private", "before", "after", "c9"] {
            assert!(!back.to_string().contains(bad));
        }
        assert!(observe("c1", "before", true)["delta"].is_null());
        assert!(observe("c1", "before", false)["delta"].is_null());
    }

    #[test]
    fn region_preserves_original_pixels_and_rejects_overflow() {
        let decoder = crate::Decoder {
            width: 2,
            height: 2,
            rgb: (0..12).collect(),
            ..Default::default()
        };
        let mut out = json!({"width":2,"height":2});
        crop(&mut out, &json!([1, 0, 1, 2]), &decoder).unwrap();
        let raw = STANDARD
            .decode(out["png_base64"].as_str().unwrap())
            .unwrap();
        let mut reader = png::Decoder::new(io::Cursor::new(raw)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        assert_eq!(pixels, [3, 4, 5, 9, 10, 11]);
        assert_eq!(out["width"], 2);
        for bad in [
            json!([0, 0, 0, 1]),
            json!([1, 1, 2, 1]),
            json!([usize::MAX, 0, 1, 1]),
            json!([-1, 0, 1, 1]),
        ] {
            assert_eq!(crop(&mut out, &bad, &decoder), Err("invalid_region"));
        }
    }
}
