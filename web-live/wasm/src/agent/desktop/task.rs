//! Linux controller. The launcher owns the target, grants, goal and verifier.
//! Neither the outer agent nor model output can extend this profile.
mod hybrid;
use super::{APPS, Desktop};
use pilot_agent::{Action, Control, Grant, ModelProvider, Observation, model::Provider};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    request_id: String,
    goal: String,
    port: u16,
    model: String,
    hybrid: Option<hybrid::Hybrid>,
    #[serde(default)]
    actions: Vec<Binding>,
    #[serde(default)]
    final_action: String,
    expect: Expect,
    vision_app: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    name: String,
    app: Option<String>,
    anchor: Option<String>,
    event: Value,
    target: Option<String>,
    region: Option<[u32; 4]>,
    row: Option<String>,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    repeat: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expect {
    app: Option<String>,
    label_prefix: Option<String>,
}

fn known(app: &str) -> bool {
    APPS.contains(&app)
}
fn valid(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
}
fn rows(s: &Value) -> &[Value] {
    s["controls"].as_array().map_or(&[], Vec::as_slice)
}
fn labels(s: &Value) -> impl Iterator<Item = &str> {
    rows(s)
        .iter()
        .filter(|r| r["role"] == "label")
        .filter_map(|r| r["name"].as_str())
}
fn has(s: &Value, name: &str) -> bool {
    labels(s).filter(|l| *l == name).count() == 1
}
fn same_row(a: &Value, b: &Value) -> bool {
    let center =
        |c: &Value| -> Option<i64> { Some(c["rect"][1].as_i64()? * 2 + c["rect"][3].as_i64()?) };
    matches!((center(a),center(b)),(Some(y),Some(z)) if y.abs_diff(z)<=24)
}
impl Binding {
    fn op(&self) -> &str {
        self.event["action"].as_str().unwrap_or_default()
    }
    fn valid(&self) -> bool {
        if !valid(&self.name)
            || self.app.as_deref().is_some_and(|a| !known(a))
            || self.anchor.as_deref().is_some_and(|a| !valid(a))
            || self.requires.iter().any(|l| !valid(l))
            || self.row.as_deref().is_some_and(|r| !valid(r))
        {
            return false;
        }
        let Some(obj) = self.event.as_object() else {
            return false;
        };
        if obj
            .keys()
            .any(|k| matches!(k.as_str(), "op" | "view" | "frame" | "id" | "value"))
        {
            return false;
        }
        if let Some([x, y, w, h]) = self.region
            && (self.op() != "click"
                || obj.len() != 1
                || self.app.is_none()
                || w == 0
                || h == 0
                || x.checked_add(w).is_none()
                || y.checked_add(h).is_none())
        {
            return false;
        }
        let control = matches!(self.op(), "invoke" | "set_text");
        if control != self.target.is_some() || (!control && self.row.is_some()) {
            return false;
        }
        if self.repeat && !(self.op() == "invoke" && self.row.is_some()) {
            return false;
        }
        if matches!(self.op(), "open_app" | "focus_window") {
            return obj.len() == 2 && self.event["app"].as_str().is_some_and(known);
        }
        if self.anchor.is_none() && self.app.is_none() {
            return false;
        }
        if control {
            return obj.len() == 1;
        }
        // Fixed native events only. No model-supplied key sequences or shell commands.
        if self.region.is_some() {
            return true;
        }
        let mut native = self.event.clone();
        native.as_object_mut().unwrap().remove("action");
        native["op"] = json!(self.op());
        native["frame"] = json!("validation");
        super::events(native, u32::MAX.into(), u32::MAX.into()).is_ok()
            && matches!(
                self.op(),
                "key"
                    | "hotkey"
                    | "scroll"
                    | "click"
                    | "double_click"
                    | "right_click"
                    | "drag"
                    | "type_text"
                    | "type_and_enter"
            )
    }
    fn scope(&self, s: &Value) -> bool {
        self.app.as_ref().is_none_or(|a| s["foreground_app"] == *a)
            && self.anchor.as_ref().is_none_or(|a| has(s, a))
            && self.requires.iter().all(|l| has(s, l))
    }
    fn resolve(&self, s: &Value) -> Result<Option<(String, Value)>> {
        if !self.scope(s) {
            return Ok(None);
        }
        let mut event = self.event.clone();
        let mut name = self.name.clone();
        if let Some(target) = &self.target {
            let row = if let Some(key) = &self.row {
                if !has(s, key) {
                    return Ok(None);
                }
                rows(s)
                    .iter()
                    .find(|r| r["role"] == "label" && r["name"] == *key)
            } else {
                None
            };
            let mut matches = rows(s).iter().filter(|r| {
                r["name"] == *target
                    && r["enabled"] == true
                    && r["actions"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == self.op()))
                    && row.is_none_or(|l| same_row(l, r))
            });
            let Some(r) = matches.next() else {
                return Ok(None);
            };
            if matches.next().is_some() {
                return Err("ambiguous_control");
            }
            event["id"] = json!(r["id"].as_str().ok_or("invalid_control")?);
            if self.repeat {
                let mut nums = rows(s)
                    .iter()
                    .filter(|l| l["role"] == "label" && same_row(l, r))
                    .filter_map(|l| l["name"].as_str()?.parse::<u32>().ok());
                let count = nums.next().ok_or("missing_counter")?;
                if nums.next().is_some() {
                    return Err("ambiguous_counter");
                }
                name.push_str(&format!(" 当前数量{count}"));
            }
            if r["role"] == "check-box" {
                name.push_str(if r["checked"] == true {
                    " (checked)"
                } else {
                    " (unchecked)"
                })
            }
        }
        Ok(Some((name, event)))
    }
}
impl Profile {
    fn validate(&self) -> Result<()> {
        if !(8..=128).contains(&self.request_id.len())
            || !self
                .request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || !valid(&self.goal)
            || !valid(&self.model)
            || self.port == 0
            || self.actions.len() > 64
            || (self.hybrid.is_none() && self.actions.is_empty())
            || self.hybrid.as_ref().is_some_and(|h| {
                !h.validate()
                    || self.vision_app.is_some()
                    || self.actions.iter().any(|a| a.region.is_some())
            })
            || self.vision_app.as_deref().is_some_and(|a| !known(a))
            || self.expect.app.as_deref().is_some_and(|a| !known(a))
            || self
                .expect
                .label_prefix
                .as_deref()
                .is_some_and(|l| !valid(l))
            || (self.expect.app.is_none() && self.expect.label_prefix.is_none())
            || (self.hybrid.is_none()
                && !self
                    .actions
                    .iter()
                    .any(|b| b.name == self.final_action && !b.repeat))
            || self.actions.iter().enumerate().any(|(i, b)| {
                !b.valid()
                    || (b.region.is_some() && b.app != self.vision_app)
                    || self.actions[..i].iter().any(|x| x.name == b.name)
            })
        {
            return Err("invalid_desktop_profile");
        }
        Ok(())
    }
    fn receipt(&self, s: &Value) -> Result<Option<String>> {
        if self
            .expect
            .app
            .as_ref()
            .is_some_and(|app| s["foreground_app"] != *app)
        {
            return Ok(None);
        }
        if let Some(prefix) = &self.expect.label_prefix {
            if self.hybrid.as_ref().is_some_and(|h| !h.matches(s)) {
                return Ok(None);
            }
            let mut found = labels(s).filter(|l| l.starts_with(prefix));
            let first = found.next();
            if found.next().is_some() {
                return Err("ambiguous_receipt");
            }
            Ok(first.map(str::to_owned))
        } else {
            Ok(self.expect.app.clone())
        }
    }
}
fn private(path: &Path) -> io::Result<Vec<u8>> {
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    if !path.is_absolute()
        || !m.is_file()
        || m.nlink() != 1
        || m.mode() & 0o077 != 0
        || m.uid() != unsafe { libc::geteuid() }
    {
        return Err(io::Error::other("expected absolute owned private file"));
    }
    let mut data = vec![];
    Read::by_ref(&mut f).take(65537).read_to_end(&mut data)?;
    if data.len() > 65536 {
        return Err(io::Error::other("file too large"));
    }
    Ok(data)
}
pub struct Task {
    profile: Profile,
    desktop: Desktop,
    marker: PathBuf,
}
impl Task {
    pub fn open(profile: &Path, login: &Path, via: Option<&str>) -> io::Result<Self> {
        let profile: Profile = serde_json::from_slice(&private(profile)?)
            .map_err(|_| io::Error::other("invalid_desktop_profile"))?;
        profile.validate().map_err(io::Error::other)?;
        let home = std::env::var_os("HOME").ok_or_else(|| io::Error::other("missing_home"))?;
        let dir = PathBuf::from(home).join(".local/state/desktop-pilot/desktop-tasks");
        std::fs::create_dir_all(&dir)?;
        let marker = dir.join(&profile.request_id);
        let data = private(login)?;
        let mut input = data.as_slice();
        let desktop = Desktop::login_via(&mut input, true, via)?;
        if !input.is_empty() {
            return Err(io::Error::other("expected one login line"));
        }
        Ok(Self {
            profile,
            desktop,
            marker,
        })
    }
    pub fn tools(&self) -> Value {
        json!({"tools":[{"name":"desktop_run_task","description":"Delegate the authorized whole-desktop goal once to DesktopPilot. Pass the original goal unchanged. Do not retry on errors. Only verified=true proves the configured receipt.","inputSchema":{"type":"object","properties":{"goal":{"type":"string","const":self.profile.goal}},"required":["goal"],"additionalProperties":false}}]})
    }
    pub fn run(&mut self, args: &Value) -> Value {
        if args["goal"] != self.profile.goal || args.as_object().is_none_or(|o| o.len() != 1) {
            return json!({"ok":false,"error":"goal_mismatch"});
        }
        let start = Instant::now();
        let mut log = Log::default();
        let result = self.execute(&mut log, start);
        self.desktop.command(json!({"op":"handoff"}));
        let mut report = json!({
            "ok":result.is_ok(), "verified":result.is_ok(), "actions":log.actions,
            "repairs":log.repairs, "requests":log.requests, "refreshes":log.refreshes,
            "total_ms":start.elapsed().as_millis(), "routes":log.routes,
            "live":log.live_stats, "live_requests":log.live_requests,"sampled":log.samples,
            "screenshots":log.screenshots,"discarded":log.discarded
        });
        match result {
            Ok(label) => report["receipt"] = json!(label),
            Err(e) => {
                report["error"] = json!(e);
                if let Some(reason) = log.rejection {
                    report["reason"] = json!(reason)
                }
                report["next"] = json!(
                    "Stop. Check the current desktop before any further action. Never resend this request."
                )
            }
        }
        report
    }
    fn execute(&mut self, log: &mut Log, start: Instant) -> Result<String> {
        let p = &self.profile;
        let mut marker = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.marker)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    "duplicate_request"
                } else {
                    "request_store_error"
                }
            })?;
        // Persist the directory entry before any remote write, even across a crash.
        marker
            .sync_all()
            .and_then(|_| std::fs::File::open(self.marker.parent().unwrap())?.sync_all())
            .map_err(|_| "request_store_error")?;
        let mut model: Provider =
            serde_json::from_value(json!({"provider":"adaptive","port":p.port,"model":p.model}))
                .map_err(|_| "invalid_provider")?;
        let mut history = vec![];

        let mut prompt = format!(
            "{}\nReturn just the next action as one JSON object on a single line. Copy name exactly from allow including current count. No markdown or reasoning.",
            p.goal
        );
        let mut shot = self.desktop.command(json!({"op":"look"}));
        let mut step_refreshes = 0;
        let mut final_sent = false;
        let mut waits = 0;
        let mut vision = hybrid::Vision::default();
        if p.hybrid.is_some() {
            prompt.push_str("\nPrefer matching named controls. When the required target lacks a matching control choose Inspect the authorized image for a visual target if available. Never guess coordinates.");
        }
        for turn in 1..=32 {
            check(&shot)?;
            if let Some(receipt) = p.receipt(&shot)? {
                if !final_sent && (!p.final_action.is_empty() || history.is_empty()) {
                    return Err("unexpected_receipt");
                }
                return Ok(receipt);
            }
            if start.elapsed() > Duration::from_secs(120) {
                return Err("task_timeout");
            }
            if final_sent {
                if waits >= 6 {
                    return Err("receipt_timeout");
                }
                waits += 1;
                std::thread::sleep(Duration::from_millis(250));
                shot = self.desktop.command(json!({"op":"look"}));
                continue;
            }
            if history.len() >= 16 {
                return Err("step_limit");
            }
            if log.requests >= 16 {
                return Err("request_limit");
            }
            let mut plan = match Plan::new(p, &shot, &log.actions, turn) {
                Err("no_authorized_action")
                    if p.hybrid.as_ref().is_some_and(|h| h.matches(&shot)) =>
                {
                    hybrid::wait_change(p, &mut shot, &mut self.desktop, log)?;
                    continue;
                }
                other => other?,
            };
            let can_see = plan.visual == Some(hybrid::AUTO);
            let mut grant = plan.grant.clone();
            if can_see {
                grant.click_rect = None
            }
            let mut decision = if can_see && plan.choices.is_empty() {
                Ok(Action::Invoke {
                    name: hybrid::INSPECT.into(),
                })
            } else {
                model
                    .decide_live(&prompt, &plan.obs, &grant, &history, &mut || {
                        if start.elapsed() > Duration::from_secs(120) {
                            Err("task_timeout")
                        } else {
                            Ok(())
                        }
                    })
                    .map(|d| d.action)
            };
            if can_see && matches!(&decision,Ok(Action::Invoke{name}) if name==hybrid::INSPECT) {
                decision = vision.decide(
                    p,
                    &mut plan,
                    &mut shot,
                    &mut self.desktop,
                    &history,
                    log,
                    start,
                );
            }
            if let Provider::Adaptive { ref planner, .. } = model {
                log.requests = planner.stats.requests + log.live_requests + log.single_requests;
            }
            if matches!(decision, Err("observation_changed")) && log.discarded < 6 {
                log.discarded += 1;
                vision.invalidate();
                model.binding_changed()?;
                continue;
            }
            if matches!(
                decision,
                Err("invalid_proposal" | "incomplete_response" | "trailing_action")
            ) && log.repairs < 2
            {
                // Parsing failed before dispatch. Drop any remaining output; never infer an action.
                log.repairs += 1;
                model.binding_changed()?;
                prompt.push_str("\nInvalid previous response. Send exactly one JSON line with op and name, plus value for set_text.");
                shot = self.desktop.command(json!({"op":"look"}));
                continue;
            }
            let action = decision?;
            if start.elapsed() > Duration::from_secs(120) {
                return Err("task_timeout");
            }
            if history.contains(&action) {
                return Err("duplicate_action");
            }
            if action == Action::Listen && p.hybrid.is_some() {
                hybrid::wait_change(p, &mut shot, &mut self.desktop, log)?;
                continue;
            }
            if action == Action::Listen {
                std::thread::sleep(Duration::from_millis(300));
                shot = self.desktop.command(json!({"op":"look"}));
                continue;
            }
            let (index, mut q) = plan.event(&action, &p.goal)?;
            let op = q["action"].as_str().ok_or("invalid_action")?.to_owned();
            let name = if index == hybrid::AUTO {
                match &action {
                    Action::Invoke { name } | Action::SetText { name, .. } => name.clone(),
                    Action::Click { .. } => "visual click".to_string(),
                    _ => return Err("invalid_action"),
                }
            } else {
                p.actions[index].name.clone()
            };
            let final_step = name == p.final_action;
            let route = match op.as_str() {
                "invoke" | "set_text" => "controls",
                "open_app" | "focus_window" => "app",
                "click" if index == hybrid::AUTO && p.hybrid.as_ref().is_some_and(|h| h.live()) => {
                    "live"
                }
                "click" if matches!(action, Action::Click { .. }) => "screenshot",
                "click" | "double_click" | "right_click" | "drag" | "scroll" => "pointer",
                _ => "keyboard",
            };
            // One durable intent per model decision. No replay after uncertain delivery.
            writeln!(marker, "intent {index}")
                .and_then(|_| marker.sync_data())
                .map_err(|_| "request_store_error")?;
            q["op"] = json!("act");
            q["view"] = shot["view"].clone();
            let next = self.desktop.command(q);
            if next["dispatched"] == true {
                log.actions.push(name);
                log.routes.push(route.to_owned());
                if route != "live" {
                    vision.reset();
                }
                history.push(action);
                final_sent = final_step;
                step_refreshes = 0;
            } else if refreshable(&next)
                && step_refreshes < 2
                && log.refreshes < 6
                && !final_step
                && matches!(op.as_str(), "invoke" | "set_text")
                && next["controls"] == shot["controls"]
                && next["foreground_app"] == shot["foreground_app"]
            {
                // No input reached the host. Replan from the refreshed view.
                step_refreshes += 1;
                log.refreshes += 1;
                model.binding_changed()?;
            } else {
                log.rejection = next["error"].as_str().map(str::to_owned);
                return Err(if next["dispatched"] == false {
                    "dispatch_rejected"
                } else {
                    "outcome_unknown"
                });
            }
            let await_effect = op == "click"
                && index == hybrid::AUTO
                && !final_sent
                && next["ok"] == true
                && next["dispatched"] == true
                && hybrid::unchanged(p, &shot, &next)?;
            shot = next;
            if await_effect {
                hybrid::wait_change(p, &mut shot, &mut self.desktop, log)?;
            }
            if refreshable(&shot) {
                let fresh = self.desktop.command(json!({"op":"look"}));
                if fresh["controls"] != shot["controls"]
                    || fresh["foreground_app"] != shot["foreground_app"]
                {
                    return Err("target_changed");
                }
                shot = fresh;
            }
        }
        Err("step_limit")
    }
}
fn refreshable(s: &Value) -> bool {
    s["dispatched"] == false
        && s["outcome_unknown"] != true
        && s["reconnected"] != true
        && matches!(s["error"].as_str(), Some("stale_image" | "unstable_window"))
}
fn check(s: &Value) -> Result<()> {
    if s["control_status"] == "handed_off" {
        return Err("handed_off");
    }
    if s["ok"] != true || s["reconnected"] == true {
        return Err("observation_lost");
    }
    if s["writable"] != true {
        return Err("read_only");
    }
    Ok(())
}
#[derive(Default)]
struct Log {
    actions: Vec<String>,
    requests: usize,
    refreshes: usize,
    repairs: usize,
    rejection: Option<String>,
    routes: Vec<String>,
    live_stats: Value,
    live_requests: usize,
    single_requests: usize,
    samples: usize,
    screenshots: usize,
    discarded: usize,
}
struct Plan {
    obs: Observation,
    grant: Grant,
    choices: Vec<(String, usize, Value)>,
    visual: Option<usize>,
}
impl Plan {
    fn new(p: &Profile, s: &Value, done: &[String], turn: u32) -> Result<Self> {
        let mut obs = Observation {
            turn,
            width: s["width"].as_u64().unwrap_or_default() as u32,
            height: s["height"].as_u64().unwrap_or_default() as u32,
            ..Default::default()
        };
        let mut grant = Grant::default();
        let mut choices = vec![];
        let mut visual = None;
        let mut scoped = false;
        for (i, b) in p.actions.iter().enumerate() {
            if done.contains(&b.name) && !b.repeat {
                continue;
            }
            if matches!(b.op(), "open_app" | "focus_window")
                && !s["apps"]
                    .as_array()
                    .is_some_and(|a| a.contains(&b.event["app"]))
            {
                continue;
            }
            let Some((name, event)) = b.resolve(s)? else {
                continue;
            };
            if choices.iter().any(|(other, _, _)| other == &name) {
                return Err("ambiguous_action");
            }
            scoped |= b.app.is_some() || b.anchor.is_some();
            if let Some([x, y, w, h]) = b.region {
                if visual.is_some() || x + w > obs.width || y + h > obs.height {
                    return Err("invalid_click_region");
                }
                visual = Some(i);
                grant.click_rect = b.region;
                continue;
            }
            let op = if b.op() == "set_text" {
                grant.set_text.push(name.clone());
                "set_text"
            } else {
                grant.invoke.push(name.clone());
                "invoke"
            };
            obs.controls.push(Control {
                name: name.clone(),
                role: if op == "invoke" {
                    "push-button"
                } else {
                    "text"
                }
                .into(),
                enabled: true,
                actions: vec![op.into()],
            });
            choices.push((name, i, event));
        }
        let mut plan = Self {
            obs,
            grant,
            choices,
            visual,
        };
        if let Some(h) = &p.hybrid {
            scoped |= h.offer(&mut plan, s, done)?;
        }
        let obs = &mut plan.obs;
        if plan.choices.is_empty() && plan.visual.is_none() {
            return Err("no_authorized_action");
        }
        if scoped {
            for name in labels(s).filter(|n| !n.is_empty()) {
                obs.controls.push(Control {
                    name: name.to_owned(),
                    role: "label".into(),
                    enabled: true,
                    actions: vec![],
                })
            }
            if p.vision_app
                .as_ref()
                .is_some_and(|a| s["foreground_app"] == *a)
            {
                obs.png = Some(s["png_base64"].as_str().ok_or("missing_image")?.to_owned());
            }
        }
        Ok(plan)
    }
    fn event(&self, a: &Action, goal: &str) -> Result<(usize, Value)> {
        let name = match a {
            Action::Invoke { name } if self.grant.invoke.contains(name) => name,
            Action::SetText { name, value }
                if self.grant.set_text.contains(name) && valid(value) && goal.contains(value) =>
            {
                name
            }
            Action::Click { x, y } => {
                let [l, t, w, h] = self.grant.click_rect.ok_or("outside_scope")?;
                if *x < l || *y < t || x - l >= w || y - t >= h || self.obs.png.is_none() {
                    return Err("outside_scope");
                }
                return Ok((
                    self.visual.ok_or("outside_scope")?,
                    json!({"action":"click","x":x,"y":y}),
                ));
            }
            Action::Stop => return Err("model_stopped"),
            _ => return Err("outside_scope"),
        };
        let (_, index, event) = self
            .choices
            .iter()
            .find(|(n, _, _)| n == name)
            .ok_or("outside_scope")?;
        let mut event = event.clone();
        if let Action::SetText { value, .. } = a {
            if event["action"] == "type_text" {
                event["text"] = json!(value)
            } else {
                event["value"] = json!(value)
            }
        }
        Ok((*index, event))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn profile(action: Value) -> Profile {
        serde_json::from_value(
            json!({"request_id":"order-111","goal":"Test Paris","model":"test","port":28103,
        "actions":[action],"final_action":"test","expect":{"label_prefix":"OK-"}}),
        )
        .unwrap()
    }
    #[test]
    fn scope_and_verifier() {
        let p = profile(
            json!({"name":"test","event":{"action":"invoke"},"target":"Send","anchor":"Form","requires":["Approved"]}),
        );
        p.validate().unwrap();
        let mut s = json!({"controls":[{"name":"Form","role":"label"},{"name":"Send","role":"push-button","enabled":true,"id":"c2","actions":["invoke"]}]});
        assert!(p.actions[0].resolve(&s).unwrap().is_none());
        let approved = json!({"role":"label","name":"Approved"});
        s["controls"].as_array_mut().unwrap().push(approved);
        assert_eq!(p.actions[0].resolve(&s).unwrap().unwrap().1["id"], "c2");
        let duplicate = s["controls"][1].clone();
        s["controls"].as_array_mut().unwrap().push(duplicate);
        assert_eq!(p.actions[0].resolve(&s), Err("ambiguous_control"));
        assert_eq!(p.receipt(&s), Ok(None));
        for _ in 0..2 {
            s["controls"]
                .as_array_mut()
                .unwrap()
                .push(json!({"role":"label","name":"OK-1"}));
        }
        assert_eq!(p.receipt(&s), Err("ambiguous_receipt"));
    }
    #[test]
    fn row_is_unique_and_current() {
        let b:Binding=serde_json::from_value(json!({"name":"X+","event":{"action":"invoke"},"target":"+","row":"X","repeat":true,"anchor":"X"})).unwrap();
        let s = json!({"controls":[{"role":"label","name":"X","rect":[0,50,40,10]},
        {"role":"label","name":"3","rect":[50,50,40,10]},
        {"name":"+","enabled":true,"actions":["invoke"],"id":"c1","rect":[90,2,40,10]},
        {"name":"+","enabled":true,"actions":["invoke"],"id":"c2","rect":[90,50,40,10]}]});
        let (name, event) = b.resolve(&s).unwrap().unwrap();
        assert!(name.ends_with('3'));
        assert_eq!(event["id"], "c2");
    }
    #[test]
    fn guard_vision_and_point() {
        let mut p = profile(
            json!({"name":"test","app":"calculator","event":{"action":"click"},"region":[5,10,10,15]}),
        );
        assert!(p.validate().is_err());
        p.vision_app = Some("calculator".into());
        p.validate().unwrap();
        let mut s =
            json!({"foreground_app":"finder","width":100,"height":100,"png_base64":"image"});
        assert!(Plan::new(&p, &s, &[], 1).is_err());
        s["foreground_app"] = json!("calculator");
        let plan = Plan::new(&p, &s, &[], 1).unwrap();
        assert!(plan.event(&Action::Click { x: 14, y: 24 }, "").is_ok());
        assert!(plan.event(&Action::Click { x: 15, y: 24 }, "").is_err());
        assert!(
            plan.event(
                &Action::Invoke {
                    name: "test".into()
                },
                ""
            )
            .is_err()
        );
    }
    #[test]
    fn reject_raw_and_ungrounded() {
        for event in [
            json!({"action":"open_app","app":"unknown"}),
            json!({"action":"key","key":"enter","frame":"bad"}),
            json!({"action":"bogus"}),
        ] {
            assert!(
                profile(json!({"name":"test","app":"notepad","event":event}))
                    .validate()
                    .is_err()
            );
        }
        let p = profile(
            json!({"name":"test","app":"notepad","event":{"action":"set_text"},"target":"City"}),
        );
        let s = json!({"foreground_app":"notepad","controls":[{"name":"City","enabled":true,"actions":["set_text"],"id":"c1"}]});
        let plan = Plan::new(&p, &s, &[], 1).unwrap();
        assert!(
            plan.event(
                &Action::SetText {
                    name: "test".into(),
                    value: "Rome".into()
                },
                &p.goal
            )
            .is_err()
        );
        assert!(Plan::new(&p, &s, &["test".into()], 2).is_err());
        assert!(plan.obs.png.is_none());
    }
    #[test]
    fn ambiguous_delivery_never_refreshes() {
        for reply in [
            json!({"error":"stale_image"}),
            json!({"error":"stale_image","dispatched":true}),
            json!({"error":"stale_image","dispatched":false,"outcome_unknown":true}),
            json!({"error":"focus_changed","dispatched":false}),
        ] {
            assert!(!refreshable(&reply));
        }
        assert!(refreshable(
            &json!({"error":"stale_image","dispatched":false})
        ));
    }
}
