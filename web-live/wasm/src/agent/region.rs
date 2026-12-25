mod template;
use super::{Agent, Duration, Instant, Value, io, json, thread};

/// Half-open pixel region within the decoded image.
#[derive(Clone, Copy)]
pub(super) struct Region {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}
impl Region {
    pub(super) fn valid_minimum(self, n: u64) -> bool {
        (1..=(self.w * self.h) as u64).contains(&n)
    }
    pub(super) fn parse(v: Option<&Value>, width: usize, height: usize) -> Option<Self> {
        let [x, y, w, h] = match v {
            None => [0, 0, width, height],
            Some(v) if v.is_string() => match v.as_str()? {
                "left" => [0, 0, width / 2, height],
                "right" => [width / 2, 0, width - width / 2, height],
                "top" => [0, 0, width, height / 2],
                "bottom" => [0, height / 2, width, height - height / 2],
                _ => return None,
            },
            Some(v) => serde_json::from_value::<[usize; 4]>(v.clone()).ok()?,
        };
        (w != 0 && h != 0 && x.checked_add(w)? <= width && y.checked_add(h)? <= height)
            .then_some(Self { x, y, w, h })
    }
    pub(super) fn contains(&self, control: &Value, window: &Value) -> bool {
        let Ok([x, y, w, h]) = serde_json::from_value::<[i64; 4]>(control["rect"].clone()) else {
            return false;
        };
        let Ok([wx, wy, _, _]) = serde_json::from_value::<[i64; 4]>(window["rect"].clone()) else {
            return false;
        };
        let cx = i128::from(x) - i128::from(wx) + i128::from(w / 2);
        let cy = i128::from(y) - i128::from(wy) + i128::from(h / 2);
        w > 0
            && h > 0
            && (self.x as i128..(self.x + self.w) as i128).contains(&cx)
            && (self.y as i128..(self.y + self.h) as i128).contains(&cy)
    }
    pub(super) fn changes(&self, a: &[u8], b: &[u8], width: usize) -> (usize, Option<[usize; 4]>) {
        let (mut count, mut left, mut top, mut right, mut bottom) =
            (0, usize::MAX, usize::MAX, 0, 0);
        for y in self.y..self.y + self.h {
            let first = (y * width + self.x) * 3;
            let range = first..first + self.w * 3;
            let (old, new) = (&a[range.clone()], &b[range]);
            if old == new {
                continue;
            }
            for (i, (p, q)) in old.chunks_exact(3).zip(new.chunks_exact(3)).enumerate() {
                if p != q {
                    let x = self.x + i;
                    count += 1;
                    left = left.min(x);
                    top = top.min(y);
                    right = right.max(x);
                    bottom = bottom.max(y);
                }
            }
        }
        (
            count,
            (count > 0).then(|| [left, top, right - left + 1, bottom - top + 1]),
        )
    }
}
impl Agent {
    /// Compare against the last verified image, including a pre-action observation.
    /// Pixel changes alone never create a usable action lease.
    pub fn wait_change(&mut self, args: &Value) -> io::Result<Value> {
        self.token = None;
        if self.decoder.seq == 0 {
            return Ok(json!({"ok":false,"error":"observe_first"}));
        }
        let (width, height) = (self.decoder.width, self.decoder.height);
        let Some(rect) = Region::parse(args.get("region"), width, height) else {
            return Ok(json!({"ok":false,"error":"invalid_region"}));
        };
        let timeout = args.get("timeout_ms").map_or(Some(2000), Value::as_u64);
        let minimum = args.get("min_pixels").map_or(Some(1), Value::as_u64);
        let (Some(ms @ 1..=5000), Some(min)) = (timeout, minimum) else {
            return Ok(json!({"ok":false,"error":"invalid_query"}));
        };
        if !rect.valid_minimum(min)
            || args.as_object().is_none_or(|map| {
                map.keys()
                    .any(|k| !matches!(k.as_str(), "timeout_ms" | "region" | "min_pixels"))
            })
        {
            return Ok(json!({"ok":false,"error":"invalid_query"}));
        }
        let baseline = self.decoder.rgb.clone();
        let xid = self.decoder.window["xid"].clone();
        let seq = self.decoder.seq;
        let start = Instant::now();
        let budget = Duration::from_millis(ms);
        let mut polls = 0;
        while start.elapsed() < budget {
            let obs = self.observe()?;
            self.token = None;
            polls += 1;
            if self.decoder.window["xid"] != xid
                || (self.decoder.width, self.decoder.height) != (width, height)
            {
                return Ok(json!({"ok":false,"error":"window_changed"}));
            }
            let (changed, bounds) = rect.changes(&baseline, &self.decoder.rgb, width);
            if start.elapsed() > budget {
                break;
            }
            if changed as u64 >= min {
                return Ok(
                    json!({"ok":true,"base":seq,"seq":obs.image.seq,"polls":polls,"changed_pixels":changed,"changed_rect":bounds,"ms":start.elapsed().as_millis()}),
                );
            }
            thread::sleep(Duration::from_millis(80).min(budget.saturating_sub(start.elapsed())));
        }
        Ok(json!({"ok":false,"error":"wait_timeout","polls":polls}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn region_bounds_and_nonzero_origin() {
        let r = Region::parse(Some(&json!("right")), 3, 1).unwrap();
        assert!(r.contains(&json!({"rect":[-19,8,1,1]}), &json!({"rect":[-20,8,3,1]})));
        assert!(!r.contains(&json!({"rect":[-20,8,1,1]}), &json!({"rect":[-20,8,3,1]})));
        assert_eq!(
            r.changes(&[0; 9], &[1, 1, 1, 1, 0, 0, 0, 0, 0], 3),
            (1, Some([1, 0, 1, 1]))
        );
        for bad in [
            json!("none"),
            json!([0, 0, 0, 1]),
            json!([u64::MAX, 0, 1, 1]),
            json!([0, 0, 4, 1]),
        ] {
            assert!(Region::parse(Some(&bad), 3, 1).is_none());
        }
    }
}
