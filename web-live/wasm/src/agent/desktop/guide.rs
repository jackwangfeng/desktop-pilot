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
    if view.focus_epoch != f.focus_epoch || view.focus_rect != f.focus_rect {
        return Err("focus_changed");
    }
    if action.is_some_and(control) && f.controls != view.controls {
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
    // For keyboard input only, compare the visible client area of the
    // same focused window or control. A clock or animation elsewhere cannot retarget it.
    let region = view.focus_rect.filter(|_| {
        action.is_some_and(|a| keyboard(a) || control(a)) && view.focus_epoch.is_some()
    });
    let [x0, y0, rw, rh] = region.unwrap_or([0, 0, w, h]);
    let budget = (w * h / 500).min(4096);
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
        self.lease = None;
        let mut shot = self.observe(true)?;
        let mut view = self.lease.take().unwrap();
        shot.as_object_mut().unwrap().remove("frame");
        view.token.truncate(12);
        shot["view"] = json!(view.token);
        shot["guard"] = json!("target-v1");
        shot["focus_tracking"] = json!(view.focus_epoch.is_some());
        shot["focus_revision"] = json!(view.focus_epoch);
        shot["next"] = if !view.controls.is_null() {
            json!(
                "Prefer invoke or set_text by control id. Rectangles are window-relative, never desktop click coordinates. Verify the returned controls. Inspect pixels for targets without usable controls."
            )
        } else if view.writable {
            json!("Inspect the image. Use act with this view and one action, or look to refresh.")
        } else {
            json!("Read only. Use look to refresh or handoff to disconnect.")
        };
        self.view = Some(view);
        Ok(shot)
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
            return Ok(fail("invalid_control"));
        }
        // Acquire a fresh grant on the original connection. A read failure here
        // must never restart an action on a replacement connection.
        if let Some(reason) = prior.blocked
            && !(reason == "screen_changed"
                && (matches!(
                    q["op"].as_str(),
                    Some("open_app" | "focus_window" | "win_r")
                ) || ((keyboard(&q) || control(&q))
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
            prior.at = Instant::now();
            let f = self.capture_with_controls(None, false, control(&q))?;
            let b = self.baseline.as_ref().ok_or("observe_first")?;
            match check(&prior, &f, b, &self.client.decoder.rgb, Some(&q)) {
                Ok(()) => break,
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

    pub(super) fn dispatch(&mut self, q: Value) -> Result<Value, &'static str> {
        let view = self.view.take();
        if self.stopped() {
            return Ok(fail("stopped"));
        }
        match q["op"].as_str() {
            Some("look") if q == json!({"op":"look"}) => self.look(),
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
