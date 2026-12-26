//! One shared guided protocol for CLI, MCP and the interactive Skill.
use super::*;

pub const ACTIONS: &[&str] = &[
    "invoke",
    "set_text",
    "open_app",
    "focus_window",
    "win_r",
    "type_and_enter",
    "move",
    "click",
    "double_click",
    "right_click",
    "drag",
    "scroll",
    "type_text",
    "paste_text",
    "key",
    "hotkey",
    "physical",
    "switch_ime",
    "toggle_ime",
];

pub(super) fn control(q: &Value) -> bool {
    matches!(q["op"].as_str(), Some("invoke" | "set_text"))
}
pub(super) fn allowed(view: &Lease, q: &Value) -> bool {
    view.controls.as_array().is_some_and(|rows| {
        rows.iter().any(|r| {
            r["id"] == q["id"]
                && r["enabled"] == true
                && r["actions"]
                    .as_array()
                    .is_some_and(|ops| ops.contains(&q["op"]))
        })
    })
}

pub(super) fn rejected_control(view: &Lease, q: &Value) -> Value {
    json!({"ok":false,"error":"invalid_control","control_reason":failure::control_reason(&view.controls,&q["id"],&q["op"])})
}

pub(super) fn keyboard(q: &Value) -> bool {
    matches!(
        q["op"].as_str(),
        Some(
            "type_text"
                | "type_and_enter"
                | "key"
                | "hotkey"
                | "paste_text"
                | "physical"
                | "switch_ime"
                | "toggle_ime"
        )
    )
}

// Native web actions are bound to the current document and native target.
// Keep pixel checks around that target, independent of animation elsewhere.
fn web_region(view: &Lease, q: &Value, (w, h): (usize, usize)) -> Option<[usize; 4]> {
    if !control(q) || !allowed(view, q) || view.focus_epoch.is_none() {
        return None;
    }
    let [bx, by, bw, bh] = view.browser_rect?;
    let row = view
        .controls
        .as_array()?
        .iter()
        .find(|r| r["id"] == q["id"])?;
    if row["web"] != true
        || !row["revision"].is_u64()
        || (row["partial"] == true && !row["binding"].is_u64())
    {
        return None;
    }
    let [x, y, rw, rh]: [usize; 4] = serde_json::from_value(row["frame_rect"].clone()).ok()?;
    let (right, bottom) = (x.checked_add(rw)?, y.checked_add(rh)?);
    if rw == 0
        || rh == 0
        || x < bx
        || y < by
        || right > bx.checked_add(bw)?.min(w)
        || bottom > by.checked_add(bh)?.min(h)
    {
        return None;
    }
    let (l, t) = (x.saturating_sub(24), y.saturating_sub(24));
    Some([
        l,
        t,
        right.saturating_add(24).min(w) - l,
        bottom.saturating_add(24).min(h) - t,
    ])
}

// Only a single primary click in a known foreground browser qualifies.
// A fresh observation must match the entire padded target and focus below.
fn browser_click(view: &Lease, q: &Value) -> bool {
    if view.focus_epoch.is_none()
        || q["op"] != "click"
        || q.get("button").is_some_and(|v| v != "left")
        || q.get("count").is_some_and(|v| v != 1)
    {
        return false;
    }
    let Some([left, top, w, h]) = view.browser_rect else {
        return false;
    };
    let within = |k: &str, origin: usize, size: usize| {
        q[k].as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .and_then(|x| x.checked_sub(origin))
            .is_some_and(|x| x < size)
    };
    within("x", left, w) && within("y", top, h)
}

// A changing sibling cannot invalidate a freshly re-identified target.
// Older peers and unbound controls retain strict whole-table comparison.
fn same_web_target(view: &Lease, fresh: &Value, q: &Value, size: (usize, usize)) -> bool {
    if web_region(view, q, size).is_none() {
        return false;
    }
    let mut step = q.clone();
    step["action"] = q["op"].clone();
    flow::same_bound_target(&view.controls, fresh, &step)
}

// Heartbeats reject structural changes and large redraws. Only an explicit
// action can decide whether small differences intersect the intended target.
pub(super) fn check(
    view: &Lease,
    f: &Frame,
    b: &Baseline,
    rgb: &[u8],
    action: Option<&Value>,
) -> Result<(), &'static str> {
    if !f.control
        || view.mac_apps != f.mac_app.is_some()
        || view.windows_apps != f.windows_app.is_some()
        || view.paste != f.paste_text
        || view.ime != f.ime
        || view.win_ime != (f.ime && f.win_ime)
    {
        return Err("permissions_changed");
    }
    let (w, h) = b.size;
    if (f.width as usize, f.height as usize) != (w, h) || rgb.len() != b.rgb.len() {
        return Err("display_changed");
    }
    if view.focus_epoch != f.focus_epoch
        || view.focus_rect != f.focus_rect
        || view.browser_rect != f.browser_rect
    {
        return Err("focus_changed");
    }
    if let Some(q) = action.filter(|q| control(q))
        && f.controls != view.controls
        && !same_web_target(view, &f.controls, q, (w, h))
    {
        return Err("stale_controls");
    }
    // These operations address the OS directly, without using pixel coordinates.
    if action.is_some_and(|q| {
        matches!(
            q["op"].as_str(),
            Some("open_app" | "focus_window" | "win_r")
        )
    }) {
        return Ok(());
    }
    if rgb == b.rgb {
        return Ok(());
    }
    let point = action.and_then(|q| {
        let x = usize::try_from(q["x"].as_u64()?).ok()?;
        let y = usize::try_from(q["y"].as_u64()?).ok()?;
        let end_x = q["toX"].as_u64().map_or(x, |v| v as usize);
        let end_y = q["toY"].as_u64().map_or(y, |v| v as usize);
        Some((
            x.min(end_x).saturating_sub(96),
            y.min(end_y).saturating_sub(96),
            x.max(end_x).saturating_add(96),
            y.max(end_y).saturating_add(96),
        ))
    });
    // For keyboard input, compare the visible client area of the
    // same focused window or control. A clock or animation elsewhere cannot retarget it.
    let region = action
        .and_then(|a| web_region(view, a, (w, h)))
        .or_else(|| {
            view.focus_rect.filter(|_| {
                action.is_some_and(|a| keyboard(a) || control(a)) && view.focus_epoch.is_some()
            })
        });
    let [x0, y0, rw, rh] = region.unwrap_or([0, 0, w, h]);
    let budget = if action.is_some_and(|q| browser_click(view, q)) {
        // Large transitions still invalidate the view even outside the hit area.
        w * h / 4
    } else {
        (w * h / 500).min(4096)
    };
    let mut count = 0;
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for (y, (old, new)) in b
        .rgb
        .chunks_exact(w * 3)
        .zip(rgb.chunks_exact(w * 3))
        .enumerate()
        .skip(y0)
        .take(rh)
    {
        let old = &old[x0 * 3..(x0 + rw) * 3];
        let new = &new[x0 * 3..(x0 + rw) * 3];
        if old == new {
            continue;
        }
        for (x, (a, c)) in old.chunks_exact(3).zip(new.chunks_exact(3)).enumerate() {
            if a == c {
                continue;
            }
            let x = x + x0;
            count += 1;
            if count > budget {
                return Err("screen_changed");
            }
            if let Some((l, t, r, b)) = point
                && x >= l
                && x <= r
                && y >= t
                && y <= b
            {
                return Err("target_changed");
            }
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
    }
    if count > 0 && action.is_some() && point.is_none() {
        if action.is_some_and(|q| q["op"] == "invoke" && web_region(view, q, (w, h)).is_some()) {
            return Err("target_changed");
        }
        // A stable OS focus epoch allows a narrow caret blink. Without focus
        // metadata, wait for an exact match instead of guessing the recipient.
        let vertical = right - left < 4 && bottom - top < 48;
        let underline = region.is_some() && right - left < 24 && bottom - top < 5;
        if view.focus_epoch.is_none() || !(vertical || underline) {
            return Err("keyboard_context_changed");
        }
    }
    Ok(())
}

impl State {
    // A view is a reference to displayed pixels, never a native write grant.
    fn look(&mut self) -> Result<Value, &'static str> {
        self.look_from(0)
    }

    fn look_from(&mut self, start: usize) -> Result<Value, &'static str> {
        self.control_start = start;
        self.lease = None;
        let mut shot = self.observe(true)?;
        let mut view = self.lease.take().unwrap();
        shot.as_object_mut().unwrap().remove("frame");
        view.token.truncate(12);
        shot["view"] = json!(view.token);
        shot["guard"] = json!("target-v1");
        shot["focus_tracking"] = json!(view.focus_epoch.is_some());
        shot["focus_revision"] = json!(view.focus_epoch);
        let first = &view.controls[0];
        if start > 0 && first["control_start"] != start {
            self.control_start = 0;
            self.view = None;
            return Ok(
                json!({"ok":false,"error":"controls_changed","next":"Refresh with look. Use only the new view and IDs."}),
            );
        }
        shot["next"] = if view
            .controls
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r["partial"] == true))
        {
            shot["controls_partial"] = json!(true);
            if start > 0 {
                shot["control_start"] = json!(start);
            }
            if first["control_next"]
                .as_u64()
                .is_some_and(|n| n > start as u64 && n < 16384)
            {
                shot["controls_more"] = json!(true);
                json!(
                    "More controls available. If the target is missing, continue look with more=true until found or controls_more stops. Plain look and region restart at page one. Each page replaces the view and IDs."
                )
            } else {
                json!(
                    "Partial web controls. Check the screenshot before using a visible ID. Do not assume a name is unique or a missing control is absent."
                )
            }
        } else if !view.controls.is_null() {
            json!(
                "Plan from these controls. Send flow with view and steps for multiple known targets, or act for one. Rectangles are window-relative, never desktop click coordinates. Verify the returned controls. Inspect pixels for targets without usable controls."
            )
        } else if view.writable {
            json!("Inspect the image. Use act with this view and one action, or look to refresh.")
        } else {
            json!("Read only. Use look to refresh or handoff to disconnect.")
        };
        if self.monitor.is_none() {
            let d = &self.client.decoder;
            let mut m = perception::Monitor::default();
            m.frame(d.seq, (d.width, d.height), &d.rgb, false);
            self.monitor = Some(m);
        }
        if let Some(m) = self.monitor.as_mut() {
            m.controls(self.client.decoder.seq, &view.controls);
        }
        self.view = Some(view);
        Ok(shot)
    }

    // Resolve the point from the displayed label, never from caller coordinates.
    // The host focuses and verifies the same native edit before writing once.
    #[cfg(target_os = "linux")]
    fn fill_field(&mut self, q: &Value, view: Option<Lease>) -> Result<(), &'static str> {
        let prior = view.ok_or("observe_first")?;
        if !self.write || !prior.writable {
            return Err("read_only");
        }
        if q["view"] != prior.token {
            return Err("view_mismatch");
        }
        if let Some(reason) = prior.blocked {
            return Err(reason);
        }
        let [l, t, w, h] = prior
            .browser_rect
            .ok_or("browser_region_unavailable")?
            .map(|v| v as u32);
        let rect = if let Some(r) = q.get("region") {
            let [a, b, c, d]: [u32; 4] =
                serde_json::from_value(r.clone()).map_err(|_| "outside_scope")?;
            if a < l
                || b < t
                || c == 0
                || d == 0
                || a.checked_add(c).is_none_or(|v| v > l + w)
                || b.checked_add(d).is_none_or(|v| v > t + h)
            {
                return Err("outside_scope");
            }
            [a, b, c, d]
        } else {
            [l, t, w, h]
        };
        let label = q["label"]
            .as_str()
            .filter(|s| task::valid_target(s))
            .ok_or("invalid_target_text")?;
        let value = q["value"]
            .as_str()
            .filter(|v| {
                !v.trim().is_empty() && v.chars().count() <= 256 && !v.chars().any(char::is_control)
            })
            .ok_or("invalid_text")?;
        if q.as_object()
            .unwrap()
            .keys()
            .any(|k| !matches!(k.as_str(), "op" | "view" | "label" | "value" | "region"))
        {
            return Err("invalid_arguments");
        }
        // OCR exactly what the caller observed. A blinking caret can briefly
        // cover a nearby target. Only retry reads, with the original baseline.
        let (width, height) = self.baseline.as_ref().ok_or("observe_first")?.size;
        let png = prior
            .browser_png
            .as_ref()
            .ok_or("browser_fill_unavailable")?;
        let mut shot = json!({"width":width,"height":height});
        shot["png_base64"] = png.clone();
        let [x, y] = task::field_point(&shot, label, rect)?;
        let event = json!({"kind":"fillField","x":x,"y":y,"value":value});
        let start = Instant::now();
        for attempt in 0..=4 {
            let fresh = self.capture(None, false)?;
            if !fresh.browser_fill {
                return Err("browser_fill_unavailable");
            }
            match check(
                &prior,
                &fresh,
                self.baseline.as_ref().ok_or("observe_first")?,
                &self.client.decoder.rgb,
                Some(&event),
            ) {
                Ok(()) => break,
                Err("target_changed")
                    if attempt < 4 && start.elapsed() < Duration::from_millis(850) =>
                {
                    thread::sleep(Duration::from_millis(160))
                }
                Err(e) => return Err(e),
            }
        }
        let reply = self
            .capture(Some(vec![event]), false)
            .map_err(|_| "outcome_unknown")?;
        match reply.input_ok {
            Some(true) => Ok(()),
            Some(false) => Err(match reply.app_error.as_deref() {
                Some("field_not_editable") => "field_not_editable",
                Some("field_not_found") => "field_not_found",
                Some("field_not_empty") => "field_not_empty",
                Some("focus_denied") => "focus_denied",
                Some("focus_changed") => "focus_changed",
                Some("stale_controls") => "stale_controls",
                _ => "outcome_unknown",
            }),
            None => Err("outcome_unknown"),
        }
    }

    fn guided_input(&mut self, mut q: Value, view: Option<Lease>) -> Result<Value, &'static str> {
        let Some(mut prior) = view else {
            return Ok(fail(if self.reconnected {
                "connection_lost"
            } else if self.baseline.is_some() {
                "view_invalidated"
            } else {
                "observe_first"
            }));
        };
        if q["view"] != prior.token {
            return Ok(fail("view_mismatch"));
        }
        if !prior.writable {
            return Ok(fail("read_only"));
        }
        let fields = q.as_object_mut().unwrap();
        fields.remove("view");
        let action = fields.remove("action").unwrap_or_default();
        if !action.as_str().is_some_and(|s| ACTIONS.contains(&s)) || fields.contains_key("frame") {
            return Ok(fail("invalid_action"));
        }
        q["op"] = action;
        if control(&q) && !allowed(&prior, &q) {
            return Ok(rejected_control(&prior, &q));
        }
        // Acquire a fresh grant on the original connection. A read failure here
        // must never restart an action on a replacement connection.
        if let Some(reason) = prior.blocked
            && !(reason == "screen_changed"
                && (matches!(
                    q["op"].as_str(),
                    Some("open_app" | "focus_window" | "win_r")
                ) || browser_click(&prior, &q)
                    || ((keyboard(&q) || control(&q))
                        && prior.focus_rect.is_some()
                        && prior.focus_epoch.is_some())))
        {
            return Ok(fail(reason));
        }
        q["frame"] = json!(prior.token);
        let d = &self.client.decoder;
        if let Err(e) = events(q.clone(), d.width as u64, d.height as u64) {
            return Ok(fail(e));
        }
        // Retry reads only, never a write. Stop on any structural change.
        let start = Instant::now();
        for attempt in 0..=4 {
            let f = self.capture_with_controls(None, false, control(&q))?;
            let b = self.baseline.as_ref().ok_or("observe_first")?;
            match check(&prior, &f, b, &self.client.decoder.rgb, Some(&q)) {
                Ok(()) => {
                    // The refreshed grant starts at capture completion, not
                    // before a potentially slow native control enumeration.
                    prior.at = Instant::now();
                    break;
                }
                Err("keyboard_context_changed")
                    if attempt < 4 && start.elapsed() < Duration::from_millis(850) =>
                {
                    thread::sleep(Duration::from_millis(160));
                }
                Err(reason) => return Ok(fail(reason)),
            }
        }
        self.lease = Some(prior);
        self.run(q)
    }

    fn wait_window(&mut self, app: &str, timeout_ms: u64) -> Result<Value, &'static str> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut previous_mac_focus = None;
        loop {
            let mut shot = self.look()?;
            let matched = shot["foreground_app"] == app;
            // AppKit can activate an app before its first window finishes
            // animating. Require a second matching sample within the deadline.
            let focus = self.view.as_ref().map(|v| (v.focus_epoch, v.focus_rect));
            let settling = matched && shot["platform"] == "macos" && previous_mac_focus != focus;
            previous_mac_focus = if matched { focus } else { None };
            if (matched && !settling)
                || shot["foreground_app"].is_null()
                || shot["reconnected"] == true
                || Instant::now() >= deadline
            {
                shot["window_matched"] = json!(matched);
                if !matched {
                    shot["ok"] = json!(false);
                    shot["error"] = json!(if shot["foreground_app"].is_null() {
                        "window_tracking_unavailable"
                    } else {
                        "window_not_confirmed"
                    });
                    shot["next"] = json!(
                        "Inspect the latest image. Do not relaunch automatically. Use wait_window to check again."
                    );
                }
                return Ok(shot);
            }
            thread::sleep(
                Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }

    pub(super) fn act_with_receipt(&mut self, mut q: Value) -> Value {
        let Some(view) = self.view.as_ref() else {
            return fail("observe_first");
        };
        if let Err(reason) = flow::validate_expect(&q, view) {
            let mut out = self.command(json!({"op":"look"}));
            out["ok"] = json!(false);
            out["error"] = json!(reason);
            out["verified"] = json!(false);
            out["dispatched"] = json!(false);
            return out;
        }
        let expected = q.as_object_mut().unwrap().remove("expect").unwrap();
        let name = expected.as_str().unwrap();
        let mut out = self.execute_command(q);
        let sent = out["dispatched"] == true;
        if sent && out["ok"] == true {
            // A refreshed view may replace the first one. Preserve the fact
            // that input was sent even if a later observation fails.
            let deadline = Instant::now() + Duration::from_secs(4);
            for _ in 0..4 {
                if out["ok"] != true
                    || out["reconnected"] == true
                    || out["writable"] != true
                    || flow::named(&out["controls"], name) != 0
                    || Instant::now() >= deadline
                {
                    break;
                }
                thread::sleep(Duration::from_millis(200));
                out = self.command(json!({"op":"look"}));
                out["dispatched"] = json!(true);
            }
        }
        let verified = sent
            && out["ok"] == true
            && out["reconnected"] != true
            && out["writable"] == true
            && flow::complete_table(&out["controls"])
            && flow::named(&out["controls"], name) == 1;
        out["verified"] = json!(verified);
        if sent && !verified {
            if out["ok"] == true {
                out["ok"] = json!(false);
                out["error"] = json!("receipt_missing");
                out["receipt_evidence"] = json!(failure::receipt_evidence(&out, name));
            }
            out["next"] =
                json!("Action sent. Inspect the current state. Never repeat an unverified action.");
        }
        out
    }

    pub(super) fn dispatch(&mut self, q: Value) -> Result<Value, &'static str> {
        let view = self.view.take();
        if matches!(q["op"].as_str(), Some("observe" | "screenshot")) {
            self.monitor = None;
            self.subscription = None;
        }
        if self.stopped() {
            return Ok(fail("stopped"));
        }
        match q["op"].as_str() {
            Some("look") if q == json!({"op":"look"}) || q == json!({"op":"look","more":false}) => {
                self.look()
            }
            Some("look") if q.get("region").is_some() && q.as_object().unwrap().len() == 2 => {
                let mut shot = self.look()?;
                if let Err(reason) = context::crop(&mut shot, &q["region"], &self.client.decoder) {
                    shot["ok"] = json!(false);
                    shot["error"] = json!(reason);
                    shot["next"] = json!(
                        "Invalid region. The image is the full frame. Use desktop pixel bounds."
                    );
                }
                Ok(shot)
            }
            Some("look") if q == json!({"op":"look","more":true}) => {
                let next = view
                    .as_ref()
                    .and_then(|v| v.controls[0]["control_next"].as_u64());
                if let Some(n) = next.filter(|n| *n > self.control_start as u64 && *n < 16384) {
                    self.look_from(n as usize)
                } else {
                    self.view = view;
                    Ok(fail("no_more_controls"))
                }
            }
            Some("look") => {
                self.lease = None;
                Ok(fail("invalid_arguments"))
            }
            Some("wait_window") => {
                self.lease = None;
                let Some(app) = q["app"].as_str().filter(|a| APPS.contains(a)) else {
                    return Ok(fail("invalid_app"));
                };
                let ms = q.get("timeout_ms").map_or(Some(4000), Value::as_u64);
                if !matches!(ms, Some(1..=8000))
                    || q.as_object()
                        .unwrap()
                        .keys()
                        .any(|k| !matches!(k.as_str(), "op" | "app" | "timeout_ms"))
                {
                    return Ok(fail("invalid_arguments"));
                }
                self.wait_window(app, ms.unwrap())
            }
            #[cfg(target_os = "linux")]
            Some("fill_field") => {
                self.lease = None;
                let result = self.fill_field(&q, view);
                let mut shot = self.look().unwrap_or_else(fail);
                shot["verified"] = json!(result.is_ok());
                if result == Err("outcome_unknown") {
                    shot["outcome_unknown"] = json!(true);
                } else {
                    shot["dispatched"] = json!(result.is_ok());
                }
                if let Err(e) = result {
                    shot["ok"] = json!(false);
                    shot["error"] = json!(e);
                    shot["next"] = json!(
                        "Check the current field. Never replay, guess coordinates or fall back to typing."
                    );
                }
                Ok(shot)
            }
            Some("act") => {
                let target = if matches!(q["action"].as_str(), Some("open_app" | "focus_window")) {
                    q["app"].as_str().map(str::to_owned)
                } else {
                    None
                };
                self.lease = None;
                if !self.write {
                    return Ok(fail("read_only"));
                }
                let result = match self.guided_input(q, view) {
                    Err("connection_lost") if self.viewer.is_some() => {
                        self.disconnected();
                        fail("connection_lost")
                    }
                    other => other?,
                };
                let sent = result["dispatched"] == true;
                if sent {
                    thread::sleep(Duration::from_millis(250));
                }
                let observed = if let Some(app) = target.filter(|_| sent) {
                    self.wait_window(&app, 4000)
                } else {
                    self.look()
                };
                let mut shot = match observed {
                    Ok(shot) => shot,
                    Err(e) => {
                        if e == "connection_lost" && self.viewer.is_some() {
                            self.disconnected();
                        } else {
                            self.stop();
                        }
                        return Ok(json!({"ok":false,"error":e,"dispatched":sent,
                            "next":"Inspect the desktop again. Do not replay this action."}));
                    }
                };
                shot["dispatched"] = json!(sent);
                if !sent {
                    shot["ok"] = json!(false);
                    shot["error"] = result["error"].clone();
                    if let Some(reason) = result.get("control_reason") {
                        shot["control_reason"] = reason.clone();
                    }
                    shot["next"] = json!(match result["error"].as_str() {
                        Some("window_not_found" | "ambiguous_window" | "focus_denied") =>
                            "Could not focus a unique visible window. Inspect the screenshot and select manually.",
                        Some(
                            "stale_controls" | "invalid_control" | "unstable_window"
                            | "stale_image",
                        ) =>
                            "No action sent. Inspect the refreshed controls and choose the target again. Do not switch to a blind click.",
                        Some("unsupported_input") =>
                            "This host does not advertise this action. Use the visible desktop controls.",
                        Some("permissions_changed" | "read_only") =>
                            "No input sent. Check permission and viewer ownership. Do not force control.",
                        Some(
                            "focus_changed" | "focus_unavailable" | "keyboard_context_changed",
                        ) =>
                            "No input sent. Verify the focused field in the returned image before typing.",
                        Some("target_changed" | "display_changed" | "screen_changed") =>
                            "No input sent. Locate the target again in the returned image.",
                        Some("view_mismatch") =>
                            "No input sent. Inspect this image and use its new view.",
                        _ =>
                            "No input sent. Inspect the returned image and permissions before deciding again.",
                    });
                }
                Ok(shot)
            }
            _ => self.run(q),
        }
    }
}
