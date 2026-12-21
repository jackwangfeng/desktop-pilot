//! Same-scale, translation-only matching on lossless RGB frames.
//! Two contrast anchors reject most positions before the exhaustive check.
use super::{Agent, Region, Value, io, json};

struct Template {
    w: usize,
    h: usize,
    pixels: Vec<(usize, usize, [u8; 3])>,
}

impl Template {
    fn crop(rgb: &[u8], stride: usize, r: Region) -> Result<Self, &'static str> {
        if !(8..=128).contains(&r.w) || !(8..=128).contains(&r.h) {
            return Err("invalid_template");
        }
        let mut pixels = Vec::with_capacity(r.w * r.h);
        for y in 0..r.h {
            for x in 0..r.w {
                let i = ((y + r.y) * stride + x + r.x) * 3;
                pixels.push((x, y, [rgb[i], rgb[i + 1], rgb[i + 2]]));
            }
        }
        // A lone bright pixel on a blank tile cannot establish identity.
        pixels.sort_unstable_by_key(|p| {
            let [r, g, b] = p.2;
            (u16::from(r) * 3 + u16::from(g) * 6 + u16::from(b)) / 10
        });
        let margin = pixels.len() / 10;
        let high = pixels.len() - 1 - margin;
        if distance(pixels[margin].2, pixels[high].2) < 48 {
            return Err("low_contrast");
        }
        pixels.swap(0, margin);
        pixels.swap(1, high);
        Ok(Self {
            w: r.w,
            h: r.h,
            pixels,
        })
    }

    fn find(
        &self,
        rgb: &[u8],
        stride: usize,
        r: Region,
        mut budget: usize,
    ) -> Result<([usize; 4], u8), &'static str> {
        if self.w > r.w || self.h > r.h {
            return Err("invalid_region");
        }
        let mut found = None;
        for y in r.y..=r.y + r.h - self.h {
            'candidate: for x in r.x..=r.x + r.w - self.w {
                let mut worst = 0;
                for &(dx, dy, color) in &self.pixels {
                    budget = budget.checked_sub(1).ok_or("search_budget")?;
                    let i = ((y + dy) * stride + x + dx) * 3;
                    worst = worst.max(distance(color, [rgb[i], rgb[i + 1], rgb[i + 2]]));
                    if worst > 16 {
                        continue 'candidate;
                    }
                }
                // Even a weaker runner-up prevents a confident choice.
                if found.is_some() {
                    return Err("ambiguous_image");
                }
                found = Some(([x, y, self.w, self.h], worst));
            }
        }
        found.filter(|&(_, err)| err <= 8).ok_or("low_confidence")
    }
}

fn distance(a: [u8; 3], b: [u8; 3]) -> u8 {
    a[0].abs_diff(b[0])
        .max(a[1].abs_diff(b[1]))
        .max(a[2].abs_diff(b[2]))
}

impl Agent {
    /// Locate a crop from the last observation in a fresh frame. No input
    /// operation accepts the returned rectangle as an action credential.
    pub fn locate(&mut self, args: &Value) -> io::Result<Value> {
        self.token = None;
        let base = self.decoder.seq;
        if base == 0 || args["base"].as_u64() != Some(base) {
            return Ok(json!({"ok":false,"error":"stale_base"}));
        }
        if !args["template"].is_array()
            || args
                .as_object()
                .unwrap()
                .keys()
                .any(|k| !matches!(k.as_str(), "base" | "template" | "region"))
        {
            return Ok(json!({"ok":false,"error":"invalid_query"}));
        }
        let (w, h) = (self.decoder.width, self.decoder.height);
        let Some(crop) = Region::parse(args.get("template"), w, h) else {
            return Ok(json!({"ok":false,"error":"invalid_template"}));
        };
        let Some(area) = Region::parse(args.get("region"), w, h) else {
            return Ok(json!({"ok":false,"error":"invalid_region"}));
        };
        let template = match Template::crop(&self.decoder.rgb, w, crop) {
            Ok(t) => t,
            Err(e) => return Ok(json!({"ok":false,"error":e})),
        };
        let window = self.decoder.window["xid"].clone();
        self.observe()?;
        self.token = None;
        if self.decoder.window["xid"] != window
            || (self.decoder.width, self.decoder.height) != (w, h)
        {
            return Ok(json!({"ok":false,"error":"window_changed"}));
        }
        Ok(
            match template.find(&self.decoder.rgb, w, area, 32_000_000) {
                Ok((rect, error)) => {
                    json!({"ok":true,"base":base,"seq":self.decoder.seq,"rect":rect,"max_channel_error":error})
                }
                Err(e) => json!({"ok":false,"error":e}),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moved_tile_requires_unique_near_exact_pixels() {
        let tile = Region {
            x: 0,
            y: 0,
            w: 8,
            h: 8,
        };
        let area = Region { w: 24, ..tile };
        let mut rgb = vec![0; 24 * 8 * 3];
        assert!(matches!(
            Template::crop(&rgb, 24, tile),
            Err("low_contrast")
        ));
        let paint = |rgb: &mut [u8], x: usize, offset: u8| {
            for y in 0..8 {
                for dx in 0..8 {
                    let first = 3 * (y * 24 + x + dx);
                    rgb[first..first + 3].fill((dx * 20 + y * 7) as u8 + offset);
                }
            }
        };
        paint(&mut rgb, 0, 0);
        let t = Template::crop(&rgb, 24, tile).unwrap();
        rgb.fill(0);
        paint(&mut rgb, 15, 8);
        assert_eq!(t.find(&rgb, 24, area, 10000), Ok(([15, 0, 8, 8], 8)));
        assert_eq!(t.find(&rgb, 24, area, 1), Err("search_budget"));
        paint(&mut rgb, 15, 9);
        assert_eq!(t.find(&rgb, 24, area, 10000), Err("low_confidence"));
        paint(&mut rgb, 0, 0);
        assert_eq!(t.find(&rgb, 24, area, 10000), Err("ambiguous_image"));
        assert_eq!(t.find(&rgb, 24, tile, 10000), Ok(([0, 0, 8, 8], 0)));
    }
}
