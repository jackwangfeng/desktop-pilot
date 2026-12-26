//! Explicitly scoped automatic discovery. UI text never becomes an event.
use super::super::{HOTKEYS, KEYS};
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) const AUTO: usize = usize::MAX;
pub(super) const INSPECT: &str = "Inspect the authorized image for a visual target";

#[derive(Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Hybrid {
    apps: Vec<String>,
    anchor: Option<String>,
    controls: bool,
    keys: Vec<String>,
    hotkeys: Vec<String>,
    type_text: bool,
    scroll: bool,
    pub(super) region: Option<[u32; 4]>,
    pub(super) browser: bool,
    pub(super) target_text: Option<String>,
    #[serde(skip)]
    bound_browser: Option<[u32; 4]>,
    #[serde(skip)]
    bound_fill: bool,
    live_port: Option<u16>,
}
impl Hybrid {
    pub(super) fn live(&self) -> bool {
        self.live_port.is_some()
    }
    pub(super) fn validate(&self) -> bool {
        (!self.apps.is_empty() || self.anchor.is_some() || self.browser)
            && (!self.browser || self.apps.is_empty())
            && self
                .target_text
                .as_deref()
                .is_none_or(|t| self.browser && valid_target(t))
            && self.apps.iter().all(|a| known(a))
            && self.anchor.as_deref().is_none_or(valid)
            && self.keys.iter().all(|k| KEYS.contains(&k.as_str()))
            && self.hotkeys.iter().all(|k| HOTKEYS.contains(&k.as_str()))
            && self
                .live_port
                .is_none_or(|p| p != 0 && (self.browser || self.region.is_some()))
            && (!self.scroll || self.browser || self.region.is_some())
            && self.region.is_none_or(|[x, y, w, h]| {
                w > 0 && h > 0 && x.checked_add(w).is_some() && y.checked_add(h).is_some()
            })
    }
    pub(super) fn bind_browser(&mut self, s: &Value) -> Result<()> {
        if !self.browser {
            return Ok(());
        }
        self.check_scope(s)?;
        if s["browser_region"].is_null() && self.region.is_some() {
            return Ok(());
        }
        let [x, y, w, h]: [u32; 4] = serde_json::from_value(s["browser_region"].clone())
            .map_err(|_| "browser_region_unavailable")?;
        let right = x.checked_add(w).ok_or("invalid_click_region")?;
        let bottom = y.checked_add(h).ok_or("invalid_click_region")?;
        if w == 0
            || h == 0
            || u64::from(right) > s["width"].as_u64().unwrap_or(0)
            || u64::from(bottom) > s["height"].as_u64().unwrap_or(0)
        {
            return Err("invalid_click_region");
        }
        self.bound_browser = Some([x, y, w, h]);
        self.bound_fill = s["browser_fill"] == true;
        self.region = if let Some([a, b, c, d]) = self.region {
            let (l, t, r, u) = (x.max(a), y.max(b), right.min(a + c), bottom.min(b + d));
            if l >= r || t >= u {
                return Err("outside_scope");
            }
            Some([l, t, r - l, u - t])
        } else {
            self.bound_browser
        };
        Ok(())
    }
    pub(super) fn check_scope(&self, s: &Value) -> Result<()> {
        if self.browser && !matches!(s["foreground_app"].as_str(), Some("browser" | "safari")) {
            return Err("browser_not_foreground");
        }
        if self.bound_fill && s["browser_fill"] != true {
            return Err("browser_fill_unavailable");
        }
        if let Some(rect) = self.bound_browser
            && s["browser_region"] != json!(rect)
        {
            return Err("browser_region_changed");
        }
        if let Some(anchor) = &self.anchor
            && self.apps.is_empty()
        {
            match labels(s).filter(|l| *l == anchor).count() {
                0 => return Err("anchor_missing"),
                1 => (),
                _ => return Err("anchor_ambiguous"),
            }
        }
        Ok(())
    }
    pub(super) fn matches(&self, s: &Value) -> bool {
        if self.check_scope(s).is_err() {
            return false;
        }
        (self.apps.is_empty() || self.apps.iter().any(|app| s["foreground_app"] == *app))
            && self.anchor.as_deref().is_none_or(|a| has(s, a))
    }
    pub(super) fn offer(&self, plan: &mut Plan, s: &Value, done: &[String]) -> Result<bool> {
        let scoped = self.matches(s);
        // A requested application may be activated without sending the previous
        // application's text or pixels to the model.
        for app in &self.apps {
            if s["foreground_app"] != *app
                && s["apps"]
                    .as_array()
                    .is_some_and(|a| a.contains(&json!(app)))
            {
                let name = format!("Open {app}");
                if !done.contains(&name) {
                    plan.add(name, json!({"action":"open_app","app":app}))?
                }
            }
        }
        if !scoped {
            return Ok(false);
        }
        if self.controls {
            let all = rows(s);
            for c in all {
                if c["enabled"] != true || c["secure"] == true || c["protected"] == true {
                    continue;
                }
                let Some(actions) = c["actions"].as_array() else {
                    continue;
                };
                let op = if actions.contains(&json!("set_text")) {
                    "set_text"
                } else if actions.contains(&json!("invoke")) {
                    "invoke"
                } else {
                    continue;
                };
                // Web controls are window-relative. Never offer one outside
                // full-browser scope or in a narrower pixel region.
                if c["web"] == true {
                    if !self.browser
                        || (op == "set_text" && !self.type_text)
                        || self.bound_browser.is_none()
                        || self.region != self.bound_browser
                    {
                        continue;
                    }
                } else if self.bound_fill && op == "set_text" {
                    continue;
                }
                let Some(raw) = c["name"].as_str() else {
                    continue;
                };
                if c["web"] == true && super::goal::web_target(s, raw, op).is_err() {
                    continue;
                }
                let mut name = raw.to_owned();
                let duplicate = all
                    .iter()
                    .filter(|r| {
                        r["name"] == raw
                            && r["enabled"] == true
                            && r["actions"]
                                .as_array()
                                .is_some_and(|a| a.contains(&json!(op)))
                    })
                    .count()
                    > 1;
                if name.is_empty() || duplicate {
                    if name.is_empty() && op != "set_text" {
                        continue;
                    }
                    // Disambiguate a row only when it has a single unique text label.
                    let mut row = all
                        .iter()
                        .filter(|r| r["role"] == "label" && same_row(c, r))
                        .filter_map(|r| r["name"].as_str())
                        .filter(|n| valid(n));
                    let Some(label) = row.clone().find(|n| n.parse::<u32>().is_err()) else {
                        continue;
                    };
                    if row.clone().filter(|n| n.parse::<u32>().is_err()).count() != 1
                        || !has(s, label)
                    {
                        continue;
                    }
                    name = format!(
                        "{} {raw}",
                        label.split_whitespace().collect::<Vec<_>>().join(" ")
                    )
                    .trim()
                    .to_owned();
                    if let Some(count) = row.find(|n| n.parse::<u32>().is_ok()) {
                        name.push_str(&format!(" 当前数量{count}"));
                    }
                }
                if !valid(&name) || done.contains(&name) {
                    continue;
                }
                if c["role"] == "check-box" {
                    name.push_str(if c["checked"] == true {
                        " (checked)"
                    } else {
                        " (unchecked)"
                    });
                }
                let Some(id) = c["id"].as_str() else { continue };
                plan.add(name, json!({"action":op,"id":id}))?;
            }
        }
        for (op, keys) in [("key", &self.keys), ("hotkey", &self.hotkeys)] {
            for key in keys {
                plan.add(format!("{op} {key}"), json!({"action":op,"key":key}))?
            }
        }
        if self.type_text
            && s["focus_tracking"] == true
            && !matches!(s["foreground_app"].as_str(), Some("browser" | "safari"))
        {
            plan.add(
                "Type into focused field".into(),
                json!({"action":"type_text"}),
            )?
        }
        if let Some([x, y, w, h]) = self.region {
            if x + w > plan.obs.width || y + h > plan.obs.height {
                return Err("invalid_click_region");
            }
            if self.scroll {
                for (label, dy) in [("Scroll down", -360), ("Scroll up", 360)] {
                    plan.add(
                        label.into(),
                        json!({"action":"scroll","x":x+w/2,"y":y+h/2,"dy":dy}),
                    )?
                }
            }
            if !Crop::new(s, [x, y, w, h])?.has_detail {
                return Ok(true);
            }
            plan.visual = Some(AUTO);
            plan.grant.click_rect = self.region;
            if !plan.choices.is_empty() {
                plan.add(INSPECT.into(), json!({"action":"inspect"}))?
            }
        }
        Ok(true)
    }
}
impl Plan {
    pub(super) fn add(&mut self, name: String, event: Value) -> Result<()> {
        if self.choices.len() >= 128 {
            return Err("too_many_controls");
        }
        if self.choices.iter().any(|(n, _, _)| n == &name) {
            return Err("ambiguous_action");
        }
        let field = matches!(
            event["action"].as_str(),
            Some("type_text" | "set_text" | "fill_field")
        );
        let (list, role, op) = if field {
            (&mut self.grant.set_text, "text", "set_text")
        } else {
            (&mut self.grant.invoke, "push-button", "invoke")
        };
        list.push(name.clone());
        self.obs.controls.push(Control {
            name: name.clone(),
            role: role.into(),
            enabled: true,
            actions: vec![op.into()],
        });
        self.choices.push((name, AUTO, event));
        Ok(())
    }
}

// Find compact flat-colour surfaces, including buttons with text holes.
// These are location hints only. Never dispatch a point on their own.
fn surfaces(rgb: &[u8], width: u32, height: u32) -> Vec<[u32; 5]> {
    let stride = width as usize;
    let w = stride / 4;
    let h = height as usize / 4;
    let mut seen = vec![false; w * h];
    let color = |i: usize| {
        let pos = ((i / w * 4 + 2) * stride + i % w * 4 + 2) * 3;
        [rgb[pos], rgb[pos + 1], rgb[pos + 2]]
    };
    let mut hits = vec![];
    let mut stack = vec![];
    for seed in 0..w * h {
        if seen[seed] {
            continue;
        }
        let c = color(seed);
        seen[seed] = true;
        if c.iter().max().unwrap() - c.iter().min().unwrap() < 36 {
            continue;
        }
        let (mut x1, mut y1, mut x2, mut y2) = (w, h, 0, 0);
        let mut count = 0;
        stack.push(seed);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            x1 = x1.min(x);
            y1 = y1.min(y);
            x2 = x2.max(x);
            y2 = y2.max(y);
            count += 1;
            for j in [i.wrapping_sub(1), i + 1, i.wrapping_sub(w), i + w] {
                if j >= w * h || seen[j] || (j % w).abs_diff(x) > 1 {
                    continue;
                }
                if color(j).iter().zip(c).all(|(a, b)| a.abs_diff(b) <= 18) {
                    seen[j] = true;
                    stack.push(j)
                }
            }
        }
        let area = (x2 - x1 + 1) * (y2 - y1 + 1);
        if count >= 24
            && count * 10 >= area * 7
            && area * 4 < w * h * 3
            && x2 > x1 + 2
            && y2 > y1 + 2
        {
            hits.push((
                area,
                [
                    (2 * (x1 + x2 + 1)) as u32,
                    (2 * (y1 + y2 + 1)) as u32,
                    c[0] as u32,
                    c[1] as u32,
                    c[2] as u32,
                ],
            ));
        }
    }
    hits.sort_unstable_by_key(|v| std::cmp::Reverse(v.0));
    hits.into_iter().take(12).map(|v| v.1).collect()
}

struct Crop {
    has_detail: bool,
    hints: Vec<[u32; 5]>,
    png: String,
    width: u32,
    height: u32,
    rect: [u32; 4],
}
impl Crop {
    fn new(s: &Value, rect: [u32; 4]) -> Result<Self> {
        Self::render(s, rect, false)
    }
    fn render(s: &Value, rect: [u32; 4], ocr: bool) -> Result<Self> {
        Self::render_variant(s, rect, ocr, false)
    }
    fn light(s: &Value, rect: [u32; 4]) -> Result<Self> {
        Self::render_variant(s, rect, true, true)
    }
    fn ocr_size(w: u32, h: u32) -> (u32, u32) {
        let scale = (w as f64 / 2048.).max(h as f64 / 1440.).max(1.);
        (
            ((w as f64 / scale).floor() as u32).max(1),
            ((h as f64 / scale).floor() as u32).max(1),
        )
    }
    fn render_variant(s: &Value, rect: [u32; 4], ocr: bool, light: bool) -> Result<Self> {
        let [x, y, w, h] = rect;
        let raw = STANDARD
            .decode(s["png_base64"].as_str().ok_or("missing_image")?)
            .map_err(|_| "invalid_png")?;
        let mut reader = png::Decoder::new(io::Cursor::new(raw))
            .read_info()
            .map_err(|_| "invalid_png")?;
        let mut buf = vec![
            0;
            reader
                .output_buffer_size()
                .filter(|n| *n <= 128 << 20)
                .ok_or("frame_too_large")?
        ];
        let info = reader.next_frame(&mut buf).map_err(|_| "invalid_png")?;
        if info.color_type != png::ColorType::Rgba
            || info.bit_depth != png::BitDepth::Eight
            || s["width"] != info.width
            || s["height"] != info.height
            || w == 0
            || h == 0
            || x.checked_add(w).is_none_or(|v| v > info.width)
            || y.checked_add(h).is_none_or(|v| v > info.height)
        {
            return Err("invalid_click_region");
        }
        let scale = (w as f64 / 1024.)
            .max(h as f64 / 768.)
            .max(1.)
            .max((w as f64 * h as f64 / 500000.).sqrt());
        let (width, height) = if ocr {
            Self::ocr_size(w, h)
        } else {
            (
                ((w as f64 / scale).floor() as u32).max(1),
                ((h as f64 / scale).floor() as u32).max(1),
            )
        };
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for j in 0..height {
            for i in 0..width {
                let ix = (x + center(i, w, width)) as usize;
                let iy = (y + center(j, h, height)) as usize;
                let pos = (iy * info.width as usize + ix) * 4;
                rgb.extend_from_slice(&buf[pos..pos + 3]);
            }
        }
        let mut bytes = vec![];
        if light {
            for pixel in rgb.chunks_exact_mut(3) {
                let level = if pixel.iter().all(|&x| x >= 247) {
                    255
                } else {
                    0
                };
                pixel.fill(level);
            }
        }
        let mut enc = png::Encoder::new(&mut bytes, width, height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.write_header()
            .and_then(|mut writer| {
                writer.write_image_data(&rgb)?;
                writer.finish()
            })
            .map_err(|_| "encode_failed")?;
        Ok(Self {
            has_detail: rgb.chunks_exact(3).any(|pixel| {
                pixel
                    .iter()
                    .zip(&rgb[..3])
                    .any(|(a, b)| a.abs_diff(*b) > 12)
            }),
            png: STANDARD.encode(bytes),
            hints: if ocr {
                vec![]
            } else {
                surfaces(&rgb, width, height)
            },
            width,
            height,
            rect,
        })
    }
    fn map(&self, a: Action) -> Result<Action> {
        let [l, t, w, h] = self.rect;
        match a {
            Action::Click { x, y } if x < self.width && y < self.height => Ok(Action::Click {
                x: l + center(x, w, self.width),
                y: t + center(y, h, self.height),
            }),
            Action::Listen | Action::Stop => Ok(a),
            _ => Err("outside_scope"),
        }
    }
}
pub(super) mod ocr;
pub(super) fn check_target(old: &Value, fresh: &Value, h: &Hybrid) -> Result<bool> {
    check(fresh)?;
    if !same_context(old, fresh) || !h.matches(fresh) {
        return Err("focus_changed");
    }
    let rect = h.region.ok_or("missing_region")?;
    Ok(old["controls"] == fresh["controls"]
        && (old["png_base64"] == fresh["png_base64"]
            || Crop::render(old, rect, true)?.png == Crop::render(fresh, rect, true)?.png))
}
fn center(i: u32, extent: u32, samples: u32) -> u32 {
    ((2 * i as u64 + 1) * extent as u64 / (2 * samples as u64)) as u32
}

#[derive(Default)]
pub(super) struct Vision {
    live: Option<Provider>,
    // Reset the worker whenever its application or frame of reference changes.
    context: Option<(String, [u32; 4])>,
}
fn same_context(old: &Value, new: &Value) -> bool {
    [
        "foreground_app",
        "browser_region",
        "focus_revision",
        "width",
        "height",
        "platform",
    ]
    .iter()
    .all(|k| old[*k] == new[*k])
}
impl Vision {
    pub(super) fn invalidate(&mut self) {
        if let Some(Provider::LiveVision { latest_only, .. }) = &mut self.live {
            *latest_only = true;
        }
    }
    pub(super) fn reset(&mut self) {
        self.live = None;
        self.context = None
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn decide(
        &mut self,
        p: &Profile,
        plan: &mut Plan,
        shot: &mut Value,
        desktop: &mut Desktop,

        history: &[Action],
        log: &mut Log,
        start: Instant,
    ) -> Result<Action> {
        let h = p.hybrid.as_ref().ok_or("missing_scope")?;
        if !h.matches(shot) || shot["focus_tracking"] != true {
            return Err("focus_unavailable");
        }
        let rect = h.region.ok_or("outside_scope")?;
        let context = (
            shot["foreground_app"].as_str().unwrap_or("").to_owned(),
            rect,
        );
        if self.context.as_ref() != Some(&context) {
            self.reset();
            self.context = Some(context)
        }
        let crop = Crop::new(shot, rect)?;
        let mut obs = Observation {
            turn: plan.obs.turn,
            width: crop.width,
            height: crop.height,
            png: Some(crop.png.clone()),
            ..Default::default()
        };
        let allow = Grant {
            click_rect: Some([0, 0, crop.width, crop.height]),
            ..Default::default()
        };
        let [left, top, w, height] = rect;
        let history = history
            .iter()
            .filter_map(|a| match *a {
                Action::Click { x, y }
                    if (left..left + w).contains(&x) && (top..top + height).contains(&y) =>
                {
                    Some(Action::Click {
                        x: ((x - left) as u64 * crop.width as u64 / w as u64) as u32,
                        y: ((y - top) as u64 * crop.height as u64 / height as u64) as u32,
                    })
                }
                Action::Click { .. } => None,
                _ => Some(a.clone()),
            })
            .collect::<Vec<_>>();
        let mut last = Instant::now();
        let mut changed = false;
        let mut sample = |force: bool| -> Result<()> {
            if start.elapsed() > Duration::from_secs(120) {
                return Err("task_timeout");
            }
            if changed {
                return Err("observation_changed");
            }
            if !force && last.elapsed() < Duration::from_millis(220) {
                return Ok(());
            }
            let fresh = desktop.command(json!({"op":"look"}));
            log.samples += 1;
            check(&fresh)?;
            if !same_context(shot, &fresh) || !h.matches(&fresh) {
                return Err("focus_changed");
            }
            changed = shot["controls"] != fresh["controls"]
                || (shot["png_base64"] != fresh["png_base64"]
                    && Crop::new(&fresh, rect)?.png != crop.png);
            *shot = fresh;
            last = Instant::now();
            if changed {
                Err("observation_changed")
            } else {
                Ok(())
            }
        };
        let mut goal = format!(
            "{}\nOnly the authorized region is shown ({} by {} pixels). Select the next visual target, in these image pixels. Wait if not ready.",
            p.goal, crop.width, crop.height
        );
        if !crop.hints.is_empty() {
            goal.push_str(&format!(" Current solid region centers [x,y,R,G,B]={}. Use the exact center of the matching target in this LAST frame. Ignore old locations.",json!(crop.hints)));
        }
        let result = if let Some(port) = h.live_port {
            if self.live.is_none() {
                self.live = Some(
                    serde_json::from_value(json!({"provider":"live_vision","port":port}))
                        .map_err(|_| "invalid_provider")?,
                );
            }
            log.live_requests += 1;
            let live = self.live.as_mut().unwrap();
            let mut result = live.decide_live(&goal, &obs, &allow, &history, &mut || sample(false));
            if let Provider::LiveVision { latest_only, .. } = live {
                *latest_only = false;
            }
            if result.as_ref().is_ok_and(|d| {
                matches!(d.action, Action::Click { .. }) && history.contains(&d.action)
            }) && log.requests < 15
            {
                // A previously chosen point is not evidence for the current frame.
                // Reset only the model context. No action has been dispatched.
                sample(true)?;
                log.live_requests += 1;
                log.screenshots += 1;
                let past = history
                    .iter()
                    .filter(|a| !matches!(a, Action::Click { .. }))
                    .cloned()
                    .collect::<Vec<_>>();
                goal.push_str(&format!(
                    " {} previous pointer steps completed. Re-evaluate this image alone.",
                    history.len() - past.len()
                ));
                if let Provider::LiveVision { latest_only, .. } = live {
                    *latest_only = true
                }
                result = live.decide_live(&goal, &obs, &allow, &past, &mut || sample(false));
                if let Provider::LiveVision { latest_only, .. } = live {
                    *latest_only = false
                }
            }
            if let Provider::LiveVision { session, .. } = live {
                log.live_stats = json!(session.stats);
            }
            result
        } else {
            log.screenshots += 1;
            log.single_requests += 1;
            let mut single: Provider =
                serde_json::from_value(json!({"provider":"openai","port":p.port,"model":p.model}))
                    .map_err(|_| "invalid_provider")?;
            single.decide(&goal, &obs, &allow, &history)
        };
        let decision = result?;
        if decision.turn != obs.turn {
            return Err("stale_vision_reply");
        }
        sample(true)?;
        plan.obs.png = obs.png.take();
        crop.map(decision.action)
    }
}
pub(super) fn wait_change(
    p: &Profile,
    shot: &mut Value,
    desktop: &mut Desktop,
    log: &mut Log,
) -> Result<()> {
    let h = p.hybrid.as_ref().ok_or("missing_scope")?;
    let region = h.region.filter(|_| h.matches(shot));
    let prior = region.map(|r| Crop::new(shot, r)).transpose()?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(110));
        let next = desktop.command(json!({"op":"look"}));
        log.samples += 1;
        check(&next)?;
        if !same_context(shot, &next) {
            return Err("focus_changed");
        }
        let changed = next["controls"] != shot["controls"]
            || match &prior {
                Some(c) if shot["png_base64"] != next["png_base64"] => {
                    Crop::new(&next, c.rect)?.png != c.png
                }
                _ => false,
            };
        *shot = next;
        if changed {
            return Ok(());
        }
    }
    Err("wait_timeout")
}

pub(super) fn unchanged(p: &Profile, a: &Value, b: &Value) -> Result<bool> {
    if !same_context(a, b) || a["controls"] != b["controls"] {
        return Ok(false);
    }
    let Some(rect) = p.hybrid.as_ref().and_then(|h| h.region) else {
        return Ok(false);
    };
    Ok(Crop::new(a, rect)?.png == Crop::new(b, rect)?.png)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn screen(w: u32, h: u32) -> Value {
        let mut bytes = vec![];
        let mut encoder = png::Encoder::new(&mut bytes, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut pixels = vec![255; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize / 2 {
                pixels[(y * w as usize + x) * 4] = 0
            }
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        json!({"width":w,"height":h,"png_base64":STANDARD.encode(bytes),"foreground_app":"calculator","focus_tracking":true,"focus_revision":1,"controls":[{"role":"label","name":"Workspace"}]})
    }
    fn task(h: Value) -> Profile {
        serde_json::from_value(json!({"model":"test","port":1,"goal":"label Paris","request_id":"sample-001","hybrid":h,"expect":{"label_prefix":"done"}})).unwrap()
    }
    #[test]
    fn browser_auto_never_offers_blind_keyboard_entry() {
        let mut p =
            task(json!({"browser":true,"region":[0,0,64,64],"type_text":true,"controls":true}));
        let mut s = screen(64, 64);
        s["foreground_app"] = json!("browser");
        s["browser_region"] = json!([0, 0, 64, 64]);
        s["browser_fill"] = json!(true);
        s["controls"] =
            json!([{"enabled":true,"id":"c1","role":"text","name":"label","actions":["set_text"]}]);
        p.hybrid.as_mut().unwrap().bind_browser(&s).unwrap();
        let plan = Plan::new(&p, &s, &[], 1).unwrap();
        assert!(
            !plan
                .choices
                .iter()
                .any(|(_, _, e)| matches!(e["action"].as_str(), Some("type_text" | "set_text")))
        );
        s["browser_fill"] = json!(false);
        assert_eq!(
            p.hybrid.as_ref().unwrap().check_scope(&s),
            Err("browser_fill_unavailable")
        );
    }
    #[test]
    fn native_web_actions_respect_browser_bounds_and_text_permission() {
        let mut s = screen(64, 64);
        s["foreground_app"] = json!("safari");
        s["browser_region"] = json!([0, 0, 64, 64]);
        s["controls"] = json!([{"web":true,"enabled":true,"id":"c1","role":"text","name":"Email","actions":["set_text"]},
            {"web":true,"enabled":true,"id":"c2","name":"Save","role":"push-button","actions":["invoke"]}]);
        for (width, write) in [(64, true), (64, false), (48, true)] {
            let mut p = task(
                json!({"browser":true,"region":[0,0,width,64],"controls":true,"type_text":write}),
            );
            p.hybrid.as_mut().unwrap().bind_browser(&s).unwrap();
            let plan = Plan::new(&p, &s, &[], 1).unwrap();
            assert_eq!(
                plan.choices.iter().any(|(_, _, e)| e["id"] == "c1"),
                width == 64 && write
            );
            assert_eq!(
                plan.choices.iter().any(|(_, _, e)| e["id"] == "c2"),
                width == 64
            );
        }
    }
    #[test]
    fn browser_only_allows_recognized_foreground_and_region() {
        let p = task(json!({"browser":true,"region":[0,0,64,64]}));
        p.validate().unwrap();
        let mut s = screen(64, 64);
        s["foreground_app"] = json!("other");
        let h = p.hybrid.as_ref().unwrap();
        assert_eq!(h.check_scope(&s), Err("browser_not_foreground"));
        assert!(Plan::new(&p, &s, &[], 1).is_err());
        s["foreground_app"] = json!("browser");
        assert_eq!(Plan::new(&p, &s, &[], 1).unwrap().visual, Some(AUTO));
        let strict = task(json!({"browser":true,"region":[0,0,64,64],"anchor":"tab name"}));
        assert_eq!(
            strict.hybrid.as_ref().unwrap().check_scope(&s),
            Err("anchor_missing")
        );
        let mut auto = task(json!({"browser":true}));
        auto.validate().unwrap();
        let h = auto.hybrid.as_mut().unwrap();
        assert_eq!(h.bind_browser(&s), Err("browser_region_unavailable"));
        s["browser_region"] = json!([5, 8, 50, 42]);
        s["width"] = json!(64);
        s["height"] = json!(64);
        h.bind_browser(&s).unwrap();
        assert_eq!(h.region, Some([5, 8, 50, 42]));
        s["browser_region"] = json!([4, 8, 50, 42]);
        assert_eq!(h.check_scope(&s), Err("browser_region_changed"));
        let mut limited = task(json!({"browser":true,"region":[0,0,20,20]}));
        let h = limited.hybrid.as_mut().unwrap();
        h.bind_browser(&s).unwrap();
        assert_eq!(h.region, Some([4, 8, 16, 12]));
        assert!(
            task(json!({"browser":true,"apps":["powershell"],"region":[0,0,64,64]}))
                .validate()
                .is_err()
        );
    }

    #[test]
    fn crop_is_bounded_and_projects_inside() {
        let s = screen(1920, 1080);
        let a = Crop::new(&s, [110, 70, 1700, 950]).unwrap();
        assert!(
            a.has_detail && a.width <= 1024 && a.height <= 768 && a.png.len() < 2 * 1024 * 1024
        );
        let point = a
            .map(Action::Click {
                x: a.width - 1,
                y: a.height - 1,
            })
            .unwrap();
        assert!(matches!(
            point,
            Action::Click {
                x: 110..1810,
                y: 70..1020
            }
        ));
        assert_eq!(
            a.map(Action::Click { x: a.width, y: 0 }),
            Err("outside_scope")
        );
        assert!(Crop::new(&s, [1900, 0, 21, 1]).is_err());
        assert!(Crop::new(&s, [u32::MAX, 0, 2, 1]).is_err());
        assert!(!Crop::new(&s, [0, 0, 80, 80]).unwrap().has_detail)
    }
    #[test]
    fn a_blank_region_cannot_be_clicked() {
        let p = task(json!({"apps":["calculator"],"region":[0,0,24,24],"keys":["right"]}));
        p.validate().unwrap();
        let plan = Plan::new(&p, &screen(64, 64), &[], 1).unwrap();
        assert!(plan.visual.is_none() && plan.obs.png.is_none());
        assert_eq!(plan.grant.invoke, vec!["key right"]);
        assert!(plan.event(&Action::Click { x: 12, y: 12 }, "").is_err());
    }
    #[test]
    fn restrict_scope_and_key_names() {
        for h in [
            json!({"controls":true}),
            json!({"apps":["other"]}),
            json!({"apps":["notepad"],"keys":["execute"]}),
            json!({"anchor":"ok","live_port":39157}),
            json!({"apps":["notepad"],"scroll":true}),
        ] {
            assert!(task(h).validate().is_err())
        }
        let p = task(
            json!({"anchor":"Workspace","keys":["right"],"type_text":true,"region":[0,0,64,64],"live_port":39157}),
        );
        p.validate().unwrap();
        let mut s = screen(64, 64);
        let mut plan = Plan::new(&p, &s, &[], 1).unwrap();
        assert_eq!(plan.visual, Some(AUTO));
        assert!(plan.obs.png.is_none());
        let action = Action::SetText {
            name: "Type into focused field".into(),
            value: "Paris".into(),
        };
        assert_eq!(
            plan.event(&action, &p.goal).unwrap().1,
            json!({"action":"type_text","text":"Paris"})
        );
        assert!(plan.event(&action, "wrong").is_err());
        plan.obs.png = Some("confirmed".into());
        assert!(plan.event(&Action::Click { x: 64, y: 0 }, "").is_err());
        let old = s.clone();
        s["focus_revision"] = json!(2);
        assert!(!same_context(&old, &s));
        s["controls"] = json!([]);
        assert!(Plan::new(&p, &s, &[], 1).is_err());
    }
    #[test]
    fn ocr_recheck_requires_same_screen_and_focus() {
        let p = task(json!({"anchor":"Workspace","region":[0,0,64,64]}));
        let h = p.hybrid.as_ref().unwrap();
        let mut shot = screen(64, 64);
        shot["ok"] = json!(true);
        shot["writable"] = json!(true);
        assert_eq!(check_target(&shot, &shot, h), Ok(true));
        let mut fresh = shot.clone();
        fresh["focus_revision"] = json!(3);
        assert_eq!(check_target(&shot, &fresh, h), Err("focus_changed"));
        fresh = shot.clone();
        fresh["controls"]
            .as_array_mut()
            .unwrap()
            .push(json!({"role":"label","name":"Dialog"}));
        assert_eq!(check_target(&shot, &fresh, h), Ok(false));
        fresh["writable"] = json!(false);
        assert_eq!(check_target(&shot, &fresh, h), Err("read_only"));
    }
    #[test]
    fn controls_are_scoped_and_do_not_grant_vision() {
        let p = task(json!({"anchor":"Workspace","controls":true}));
        let mut s = screen(64, 64);
        s["controls"].as_array_mut().unwrap().extend([
            json!({"id":"c2","enabled":true,"name":"Save","actions":["invoke"]}),
            json!({"id":"c3","enabled":true,"secure":true,"name":"Hidden","actions":["set_text"]}),
        ]);
        let plan = Plan::new(&p, &s, &[], 1).unwrap();
        assert_eq!(plan.grant.invoke, vec!["Save"]);
        assert!(plan.grant.set_text.is_empty());
        assert!(plan.obs.png.is_none() && plan.visual.is_none());
        assert!(Plan::new(&p, &s, &["Save".into()], 2).is_err());
    }
}
