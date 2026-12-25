//! Provider-independent task loop. Only the executor sees frame tokens and native IDs.
pub mod assistant;
pub mod cli;
pub mod memory;
pub mod model;
pub mod skill;
mod visual;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, &'static str>;
#[derive(Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Window,
    Web([u8; 32]),
    Application([u8; 32]),
    Desktop,
    Invite,
    Socket,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Web(_) => "web",
            Self::Application(_) => "application",
            Self::Desktop => "desktop",
            Self::Invite => "invite",
            Self::Socket => "socket",
        }
    }
}
fn public_scope<S: serde::Serializer>(
    scope: &Scope,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(scope.label())
}

#[derive(Serialize, Clone, Copy)]
pub struct Capabilities {
    #[serde(serialize_with = "public_scope")]
    pub scope: Scope,
    pub writable: bool,
    pub images: bool,
}

#[derive(Deserialize, Serialize, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Grant {
    pub set_text: Vec<String>,
    pub invoke: Vec<String>,
    pub click_rect: Option<[u32; 4]>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Receipt {
    Control { name: String, role: Option<String> },
    Pixel { x: u32, y: u32, rgb: [u8; 3] },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub goal: String,
    pub allow: Grant,
    pub expect: Receipt,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SetText { name: String, value: String },
    Invoke { name: String },
    Click { x: u32, y: u32 },
    Listen,
    Stop,
}

impl Action {
    fn kind(&self) -> &'static str {
        match self {
            Self::SetText { .. } => "set_text",
            Self::Invoke { .. } => "invoke",
            Self::Click { .. } => "click",
            Self::Listen => "listen",
            Self::Stop => "stop",
        }
    }
}

#[derive(Serialize, Default, Clone, PartialEq)]
pub struct Control {
    pub name: String,
    pub role: String,
    pub enabled: bool,
    pub actions: Vec<String>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
pub struct VisualRegion {
    pub box_1000: [u16; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matches_expected: Option<bool>,
}

#[derive(Serialize, Default)]
pub struct Observation {
    pub turn: u32,
    pub controls: Vec<Control>,
    /// Control index -> window-relative [left, top, right, bottom] in thousandths.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub regions: std::collections::BTreeMap<usize, VisualRegion>,
    pub width: u32,
    pub height: u32,
    #[serde(skip)]
    pub png: Option<String>,
}

pub struct Decision {
    pub turn: u32,
    pub action: Action,
}
pub trait ModelProvider {
    /// Fast path and review requests actually issued for this task.
    fn route_stats(&self) -> Option<(usize, usize)> {
        None
    }
    /// Number of model requests and streamed field proposals, when available.
    fn form_stats(&self) -> Option<(usize, usize)> {
        None
    }
    fn follows_changes(&self) -> bool {
        false
    }
    /// Only an explicitly authorized sequence may continue after a button.
    fn next_button(&self, _completed: usize) -> Option<&str> {
        None
    }

    /// Only while polling for a staged transition. A changed binding must be
    /// observed again before any further dispatch.
    fn transition(
        &mut self,
        _obs: &Observation,
        _history: &[Action],
        _seen: &[String],
    ) -> Result<bool> {
        Ok(false)
    }

    fn transition_live(
        &mut self,
        obs: &Observation,
        history: &[Action],
        seen: &[String],
        check: &dyn Fn() -> Result<()>,
    ) -> Result<bool> {
        check()?;
        self.transition(obs, history, seen)
    }
    /// Also runs on receipt polls, which bypass decide().
    fn validate_state(
        &self,
        _state: &Observation,
        _completed: usize,
        _verified: bool,
    ) -> Result<()> {
        Ok(())
    }
    fn supports_images(&self) -> bool;
    fn requires_bindings(&self) -> bool {
        false
    }
    fn binding_changed(&mut self) -> Result<()> {
        Ok(())
    }
    fn finish_task(&mut self) {}
    /// A continuous provider needs fresh observations while its event is pending.
    fn continuous(&self) -> bool {
        false
    }
    fn discard_proposal(&mut self, _completed: usize) {}
    fn live_vision(&self) -> bool {
        false
    }
    fn adaptive(&self) -> bool {
        false
    }
    fn decide_live(
        &mut self,
        goal: &str,
        state: &Observation,
        allow: &Grant,
        history: &[Action],
        _poll: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Decision> {
        self.decide(goal, state, allow, history)
    }
    fn decide(
        &mut self,
        goal: &str,
        state: &Observation,
        allow: &Grant,
        history: &[Action],
    ) -> Result<Decision>;
}

pub trait Executor {
    /// Sampling start, including transport time. A reused frame never gets a new clock.
    fn lease_started(&self) -> Option<Instant> {
        None
    }
    /// Move only the latest unconsumed poll lease to the next planning turn.
    /// Hosts still validate the original frame and its original expiry.
    fn carry_poll(&mut self, _turn: u32) -> bool {
        false
    }
    /// Recovery requires a pinned local window and an explicit read-only comparison.
    fn recovery_window(&self) -> Result<blake3::Hash> {
        Err("recovery_unsupported")
    }
    fn verify_text_checked(
        &mut self,
        _turn: u32,
        _action: &Action,
        _check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        Err("recovery_unsupported")
    }
    fn capabilities(&self) -> Capabilities;
    fn observe(&mut self, turn: u32) -> Result<Observation>;
    /// Called only for a control receipt after the last write. No model input follows.
    fn observe_receipt(&mut self, turn: u32) -> Result<Observation> {
        self.observe(turn)
    }
    fn dispatch(&mut self, turn: u32, action: &Action) -> Result<()>;
    fn observe_checked(
        &mut self,
        turn: u32,
        receipt: bool,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Observation> {
        check()?;
        if receipt {
            self.observe_receipt(turn)
        } else {
            self.observe(turn)
        }
    }
    /// Host-private, never included in model input.
    fn binding(&self) -> Option<blake3::Hash> {
        None
    }
    fn dispatch_checked(
        &mut self,
        turn: u32,
        action: &Action,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        check()?;
        self.dispatch(turn, action)
    }
    fn handoff(&mut self);
}

fn valid(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 256 && !s.chars().any(char::is_control)
}

impl Task {
    fn validate(&self, caps: Capabilities) -> Result<()> {
        if self.goal.trim().is_empty() || self.goal.len() > 4096 {
            return Err("invalid_goal");
        }
        let a = &self.allow;
        if a.invoke.iter().chain(&a.set_text).any(|s| !valid(s)) {
            return Err("invalid_grant");
        }
        match (&self.expect, caps.scope == Scope::Desktop) {
            (Receipt::Control { name, role }, false)
                if valid(name)
                    && role.as_ref().is_none_or(|r| valid(r))
                    && a.click_rect.is_none() =>
            {
                Ok(())
            }
            (Receipt::Pixel { .. }, true)
                if a.invoke.is_empty()
                    && a.set_text.is_empty()
                    && caps.images
                    && a.click_rect.is_some_and(|[_, _, w, h]| w > 0 && h > 0) =>
            {
                Ok(())
            }
            _ => Err("capability_mismatch"),
        }
    }

    // Resolve by name and requested capability, never by control order.
    fn check(&self, obs: &Observation, action: &Action, history: &[Action]) -> Result<()> {
        let (name, approved) = match action {
            Action::Listen => return Err("unexpected_listen"),
            Action::Stop => return Err("model_stopped"),
            Action::Click { x, y } => {
                if *x >= obs.width || *y >= obs.height {
                    return Err("out_of_bounds");
                }
                let Some([l, t, w, h]) = self.allow.click_rect else {
                    return Err("outside_scope");
                };
                if *x < l || *y < t || x - l >= w || y - t >= h {
                    return Err("outside_scope");
                }
                return Ok(());
            }
            Action::Invoke { name } => (name, &self.allow.invoke),
            Action::SetText { name, value } => {
                if !valid(value)
                    || !(self.goal.contains(value)
                        || obs
                            .controls
                            .iter()
                            .any(|c| c.role == "label" && c.name == *value))
                {
                    return Err("ungrounded_text");
                }
                if history
                    .iter()
                    .any(|a| matches!(a,Action::SetText{name:n,..} if n==name))
                {
                    return Err("duplicate_action");
                }
                (name, &self.allow.set_text)
            }
        };
        if !approved.contains(name) {
            return Err("outside_scope");
        }
        let c = control(obs, name, action.kind())?;
        if !c.enabled {
            return Err("action_unavailable");
        }
        Ok(())
    }

    fn verified(&self, obs: &Observation) -> Result<bool> {
        match &self.expect {
            Receipt::Control { name, role } => {
                let mut matches = obs
                    .controls
                    .iter()
                    .filter(|c| c.name == *name && role.as_ref().is_none_or(|r| r == &c.role));
                let found = matches.next().is_some();
                if matches.next().is_some() {
                    return Err("ambiguous_receipt");
                }
                Ok(found)
            }
            Receipt::Pixel { x, y, rgb } => pixel(obs, *x, *y).map(|v| v == *rgb),
        }
    }
}

fn pixel(obs: &Observation, x: u32, y: u32) -> Result<[u8; 3]> {
    if x >= obs.width || y >= obs.height {
        return Err("invalid_receipt");
    }
    Ok(image(obs)?.rgb(x, y))
}

struct Frame {
    buf: Vec<u8>,
    stride: usize,
    channels: usize,
    width: u32,
    height: u32,
}
impl Frame {
    fn rgb(&self, x: u32, y: u32) -> [u8; 3] {
        let i = y as usize * self.stride + x as usize * self.channels;
        [self.buf[i], self.buf[i + 1], self.buf[i + 2]]
    }
}

fn image(obs: &Observation) -> Result<Frame> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let bytes = STANDARD
        .decode(obs.png.as_ref().ok_or("missing_image")?)
        .map_err(|_| "invalid_png")?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| "invalid_png")?;
    if reader.info().size() != (obs.width, obs.height) || obs.width > 3840 || obs.height > 2160 {
        return Err("invalid_png");
    }
    let mut buf = vec![0; reader.output_buffer_size().ok_or("invalid_png")?];
    let info = reader.next_frame(&mut buf).map_err(|_| "invalid_png")?;
    if !matches!(info.color_type, png::ColorType::Rgb | png::ColorType::Rgba)
        || info.width != obs.width
        || info.height != obs.height
    {
        return Err("invalid_png");
    }
    Ok(Frame {
        buf,
        stride: info.line_size,
        channels: info.color_type.samples(),
        width: info.width,
        height: info.height,
    })
}

#[derive(Default, Serialize)]
pub struct Step {
    turn: u32,
    observe_ms: u128,
    model_ms: u128,
    poll_ms: u128,
    polls: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    carried_poll: bool,
    dispatch_ms: u128,
    action: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slot: Option<usize>,
    acknowledged: bool,
}
#[derive(Serialize)]
pub struct Outcome {
    pub write_started: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<&'static str>,
    pub ok: bool,
    pub error: Option<&'static str>,
    pub elapsed_ms: u128,
    pub capabilities: Capabilities,
    pub steps: Vec<Step>,
}

pub fn run(
    task: &Task,
    model: &mut dyn ModelProvider,
    executor: &mut dyn Executor,
    cancelled: &dyn Fn() -> bool,
) -> Outcome {
    run_from(task, model, executor, cancelled, None)
}

// Routing can reuse its first observation. The original lease and its
// timestamp stay paired, so matching time counts against frame expiry.
fn run_from(
    task: &Task,
    model: &mut dyn ModelProvider,
    executor: &mut dyn Executor,
    cancelled: &dyn Fn() -> bool,
    mut initial: Option<(Instant, Observation)>,
) -> Outcome {
    let start = initial.as_ref().map_or_else(Instant::now, |p| p.0);
    let caps = executor.capabilities();
    let mut steps = vec![];
    let mut history = vec![];
    let mut write_started = false;
    let mut cause = None;
    let mut pending = None;
    let mut prior_buttons = Vec::<String>::new();
    let mut unstable = 0;
    let mut changes = 0;
    let mut pixel_rejections = 0;
    let mut waiting_for_pixels = None;
    let mut last_binding = None;
    let mut interval = Duration::from_millis(4);
    let check = || {
        if cancelled() {
            Err("cancelled")
        } else if start.elapsed() > Duration::from_secs(60) {
            Err("timeout")
        } else {
            Ok(())
        }
    };
    let result = (|| {
        task.validate(caps)?;
        if caps.images && !model.supports_images() {
            return Err("images_unsupported");
        }
        for turn in 1..=64 {
            check()?;
            let carried = initial.is_some();
            let observed = initial.as_ref().map_or_else(Instant::now, |p| p.0);
            steps.push(Step {
                turn,
                ..Step::default()
            });
            let step = steps.last_mut().unwrap();
            let obs = if let Some((_, obs)) = initial.take() {
                Ok(obs)
            } else if pending.is_some()
                && !model.follows_changes()
                && model.next_button(history.len()).is_none()
                && matches!(task.expect, Receipt::Control { .. })
            {
                executor.observe_checked(turn, true, &check)
            } else {
                executor.observe_checked(turn, false, &check)
            };
            // A carried frame already contributed to the previous poll_ms.
            if turn == 1 || !carried {
                step.observe_ms = observed.elapsed().as_millis();
            }
            // A receipt can appear between a host's before/after samples.
            // Retry reads only, preserving any pending write and its deadline.
            if matches!(obs, Err("unstable_window")) && unstable < 3 {
                unstable += 1;
                std::thread::sleep(Duration::from_millis(4 << (unstable - 1)));
                continue;
            }
            unstable = 0;
            let mut obs = obs.map_err(|error| {
                if matches!(caps.scope, Scope::Web(_) | Scope::Application(_))
                    && history.iter().any(|a| matches!(a, Action::Invoke { .. }))
                {
                    cause = Some(error);
                    "outcome_unknown"
                } else {
                    error
                }
            })?;
            check()?;
            if obs.turn != turn {
                return Err("stale_observation");
            }
            let verified = task.verified(&obs)?;
            if verified
                && history.is_empty()
                && matches!(caps.scope, Scope::Web(_) | Scope::Application(_))
            {
                return Err("already_satisfied");
            }
            if verified && (model.adaptive() || model.live_vision()) {
                match history.last() {
                    None => return Err("already_satisfied"),
                    Some(Action::Invoke { .. } | Action::Click { .. }) => (),
                    _ => return Err("unexpected_form_receipt"),
                }
            }
            model.validate_state(&obs, history.len(), verified)?;
            if verified {
                return Ok(());
            }
            if pending.is_some()
                && model.follows_changes()
                && matches!(history.last(), Some(Action::Invoke { .. }))
            {
                let Some(Action::Invoke { name: previous }) = history.last() else {
                    return Err("invalid_transition");
                };
                let has_button = |c: &Control| c.actions.iter().any(|a| a == "invoke");
                if !obs
                    .controls
                    .iter()
                    .any(|c| c.name == *previous && has_button(c))
                    && obs.controls.iter().any(|c| {
                        has_button(c)
                            && c.enabled
                            && task.allow.invoke.contains(&c.name)
                            && !prior_buttons.contains(&c.name)
                    })
                {
                    pending = None;
                }
            }
            if let Some(deadline) = pending
                && model.next_button(history.len()).is_some()
                && model.transition_live(&obs, &history, &prior_buttons, &check)?
            {
                if Instant::now() >= deadline {
                    return Err("receipt_timeout");
                }
                continue;
            }
            // Only release the wait after a unique, newly visible button replaces
            // the old one. A timeout never posts the previous action again.
            if pending.is_some()
                && let Some(next) = model.next_button(history.len())
            {
                let Some(Action::Invoke { name: previous }) = history.last() else {
                    return Err("invalid_transition");
                };
                if !task.allow.invoke.iter().any(|n| n == next)
                    || previous == next
                    || history
                        .iter()
                        .any(|a| matches!(a,Action::Invoke{name} if name==next))
                {
                    return Err("invalid_transition");
                }
                let visible = |name: &str| {
                    obs.controls
                        .iter()
                        .any(|c| c.name == name && c.actions.iter().any(|op| op == "invoke"))
                };
                if !visible(previous) && visible(next) && control(&obs, next, "invoke")?.enabled {
                    pending = None;
                }
            }
            // Final actions always poll only.
            if let Some(deadline) = pending {
                if Instant::now() >= deadline {
                    return Err("receipt_timeout");
                }
                // Count observation time towards the poll interval. A slow host
                // already paces the loop. Back off on cheap, unchanged reads.
                let pause = interval.saturating_sub(observed.elapsed());
                std::thread::sleep(pause.min(deadline.saturating_duration_since(Instant::now())));
                interval = (interval * 2).min(Duration::from_millis(80));
                continue;
            }
            if !caps.writable {
                return Err("read_only");
            }
            if history.len() >= 8 {
                return Err("step_limit");
            }
            // A live listen waits for new visual evidence. Replaying the same
            // pixels would evict useful frames from the worker's short cache.
            if let Some((previous, deadline)) = waiting_for_pixels.take()
                && obs
                    .png
                    .as_ref()
                    .is_some_and(|png| blake3::hash(png.as_bytes()) == previous)
            {
                if Instant::now() >= deadline {
                    return Err("vision_wait_timeout");
                }
                waiting_for_pixels = Some((previous, deadline));
                std::thread::sleep(Duration::from_millis(45));
                continue;
            }
            let compact = model.adaptive() || model.form_stats().is_some();
            if compact {
                let binding = executor.binding();
                if binding != last_binding {
                    model.binding_changed()?;
                }
                last_binding = binding;
            }
            let sanitize = |obs: &mut Observation| {
                // The flat model view has no parent links. An empty grouping
                // node cannot be a grant, a valid receipt or a named anchor.
                if compact {
                    obs.regions.clear(); // compaction changes indices
                    obs.controls.retain(|c| {
                        c.role != "group" || !c.name.is_empty() || !c.actions.is_empty()
                    });
                }
                if !caps.images {
                    obs.png = None;
                }
                for c in &mut obs.controls {
                    c.actions.retain(|op| {
                        c.enabled
                            && match op.as_str() {
                                "set_text" => task.allow.set_text.contains(&c.name),
                                "invoke" => task.allow.invoke.contains(&c.name),
                                _ => false,
                            }
                    });
                }
                obs.regions.retain(|&i, _| {
                    caps.images && obs.controls.get(i).is_some_and(|c| !c.actions.is_empty())
                });
            };
            sanitize(&mut obs);
            let t = Instant::now();
            let mut last = t;
            let mut sampled = observed;
            let mut poll_failure = None;
            let mut changed_frame = None;
            let mut elapsed = Duration::ZERO;
            let live = model.live_vision();
            let force = std::cell::Cell::new(false);
            let mut poll = || {
                check()?;
                if let Some(e) = poll_failure {
                    return Err(e);
                }
                if !force.get()
                    && last.elapsed() < Duration::from_millis(if live { 60 } else { 150 })
                {
                    return Ok(());
                }
                let before = Instant::now();
                sampled = before;
                let binding = executor.binding();
                let res = (|| {
                    let mut fresh = executor.observe_checked(turn, false, &check);
                    step.polls += 1;
                    for ms in [4, 8, 16] {
                        if !matches!(fresh, Err("unstable_window")) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(ms));
                        step.polls += 1;
                        fresh = executor.observe_checked(turn, false, &check);
                    }
                    if matches!(fresh, Err("unstable_window")) {
                        return Err("observation_changed");
                    }
                    let mut fresh = fresh?;
                    check()?;
                    if fresh.turn != turn {
                        return Err("stale_observation");
                    }
                    // Preserve raw actions for next turn's validation. Keep the
                    // (possibly large) image in place, without copying pixels.
                    let raw =
                        (live || compact).then(|| (fresh.controls.clone(), fresh.regions.clone()));
                    sanitize(&mut fresh);
                    if (fresh.width, fresh.height) != (obs.width, obs.height)
                        || fresh.controls != obs.controls
                        || fresh.regions != obs.regions
                        || fresh.png != obs.png
                        || binding != executor.binding()
                    {
                        if let Some((controls, regions)) = raw {
                            fresh.controls = controls;
                            fresh.regions = regions;
                            changed_frame = Some((before, fresh));
                        }
                        return Err("observation_changed");
                    }
                    Ok(())
                })();
                last = Instant::now();
                elapsed += before.elapsed();
                poll_failure = res.err();
                res
            };
            let decision = model.decide_live(&task.goal, &obs, &task.allow, &history, &mut poll);
            let listening =
                model.continuous() && matches!(&decision, Ok(d) if d.action==Action::Listen);
            if live && decision.is_ok() && !listening {
                // Even a fast answer must be checked against a fresh lease.
                force.set(true);
                poll().ok();
            }
            step.poll_ms = elapsed.as_millis();
            step.model_ms = t.elapsed().saturating_sub(elapsed).as_millis();
            check()?;
            // The executor may already hold a newer lease. A provider cannot
            // authorize the old proposal by ignoring a failed refresh.
            if let Some(err) = poll_failure {
                if err != "observation_changed" {
                    return Err(err);
                }
                model.discard_proposal(history.len());
                changes += 1;
                if changes >= if live { 6 } else { 3 } {
                    return Err("screen_unstable");
                }
                if let Some((at, mut frame)) = changed_frame
                    && at.elapsed() < Duration::from_secs(15)
                    && executor.carry_poll(turn)
                {
                    frame.turn = turn + 1;
                    initial = Some((at, frame));
                    step.carried_poll = true;
                }
                continue;
            }
            changes = 0;
            let Decision {
                turn: source,
                action,
            } = decision?;
            let lease_age = executor.lease_started().unwrap_or(sampled).elapsed();
            if source != turn
                || lease_age >= Duration::from_secs(15)
                || t.elapsed() >= Duration::from_secs(30)
            {
                return Err("expired_frame");
            }
            step.action = Some(action.kind());
            if action == Action::Listen {
                if live && !listening {
                    let png = obs.png.as_ref().ok_or("images_required")?;
                    waiting_for_pixels = Some((
                        blake3::hash(png.as_bytes()),
                        Instant::now() + Duration::from_secs(2),
                    ));
                }
                // No lease survives into the next observation.
                continue;
            }
            task.check(&obs, &action, &history)?;
            check()?;
            let t = Instant::now();
            if let Action::Invoke { name } = &action
                && let Some(next) = model.next_button(history.len() + 1)
                && (name == next
                    || obs
                        .controls
                        .iter()
                        .any(|c| c.name == next && c.actions.iter().any(|op| op == "invoke")))
            {
                return Err("invalid_transition");
            }
            if (model.follows_changes() || model.next_button(history.len() + 1).is_some())
                && let Action::Invoke { name } = &action
                && prior_buttons.contains(name)
            {
                return Err("invalid_transition");
            }
            write_started = true;
            let sent = executor.dispatch_checked(turn, &action, &check);
            step.dispatch_ms = t.elapsed().as_millis();
            // The local macOS window host returns stale_image BEFORE target.act.
            // A blinking caret can race the final grab. Drop the entire proposal
            // and re-observe. Never retry a lost reply, pointer or remote action.
            if cfg!(target_os = "macos")
                && model.continuous()
                && caps.scope == Scope::Window
                && caps.images
                && sent == Err("stale_image")
                && pixel_rejections < 2
                && matches!(action, Action::SetText { .. } | Action::Invoke { .. })
            {
                model.discard_proposal(history.len());
                pixel_rejections += 1;
                continue;
            }
            sent?;
            pixel_rejections = 0;
            if matches!(action, Action::Invoke { .. })
                && (model.follows_changes() || model.next_button(history.len() + 1).is_some())
            {
                prior_buttons.extend(
                    obs.controls
                        .iter()
                        .filter(|c| c.actions.iter().any(|a| a == "invoke"))
                        .map(|c| c.name.clone()),
                );
            }
            step.acknowledged = true;
            step.slot = memory::slot(&task.allow, &action);
            if matches!(action, Action::Invoke { .. } | Action::Click { .. }) {
                pending = Some(Instant::now() + Duration::from_secs(3));
            }
            history.push(action);
        }
        Err("step_limit")
    })();
    model.finish_task();
    if cancelled() {
        executor.handoff();
    }
    Outcome {
        write_started,
        cause,
        ok: result.is_ok(),
        error: result.err(),
        elapsed_ms: start.elapsed().as_millis(),
        capabilities: caps,
        steps,
    }
}

// A search field and its submit button can share an accessibility name.
// Keep disabled candidates in the ambiguity check.
fn unique_target<T>(named: impl Iterator<Item = T>, supports: impl Fn(&T) -> bool) -> Result<T> {
    let mut found = None;
    let mut error = "missing_control";
    for row in named {
        error = "action_unavailable";
        if supports(&row) && found.replace(row).is_some() {
            return Err("ambiguous_control");
        }
    }
    found.ok_or(error)
}

fn control<'a>(obs: &'a Observation, name: &str, kind: &str) -> Result<&'a Control> {
    unique_target(obs.controls.iter().filter(|c| c.name == name), |c| {
        c.actions.iter().any(|a| a == kind)
    })
}
