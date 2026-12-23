//! Provider-independent task loop. Only the executor sees frame tokens and native IDs.
pub mod cli;
pub mod model;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, &'static str>;
#[derive(Debug, Copy, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Window,
    Desktop,
    Invite,
    Socket,
}

#[derive(Serialize, Clone, Copy)]
pub struct Capabilities {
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

#[derive(Deserialize)]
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

#[derive(Serialize, Default, Clone)]
pub struct Control {
    pub name: String,
    pub role: String,
    pub enabled: bool,
    pub actions: Vec<String>,
}

#[derive(Serialize, Default)]
pub struct Observation {
    pub turn: u32,
    pub controls: Vec<Control>,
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
    fn supports_images(&self) -> bool;
    fn decide(
        &mut self,
        goal: &str,
        state: &Observation,
        allow: &Grant,
        history: &[Action],
    ) -> Result<Decision>;
}

pub trait Executor {
    fn capabilities(&self) -> Capabilities;
    fn observe(&mut self, turn: u32) -> Result<Observation>;
    /// Called only for a control receipt after the last write. No model input follows.
    fn observe_receipt(&mut self, turn: u32) -> Result<Observation> {
        self.observe(turn)
    }
    fn dispatch(&mut self, turn: u32, action: &Action) -> Result<()>;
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

    // A name can stand in for an opaque control only when the match is unique.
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
        let mut rows = obs.controls.iter().filter(|c| c.name == *name);
        let c = rows.next().ok_or("missing_control")?;
        if rows.next().is_some() {
            return Err("ambiguous_control");
        }
        if !c.enabled || !c.actions.iter().any(|s| s == action.kind()) {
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
    use base64::{Engine, engine::general_purpose::STANDARD};
    if x >= obs.width || y >= obs.height {
        return Err("invalid_receipt");
    }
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
    let i = y as usize * info.line_size + x as usize * info.color_type.samples();
    Ok([buf[i], buf[i + 1], buf[i + 2]])
}

#[derive(Default, Serialize)]
pub struct Step {
    turn: u32,
    observe_ms: u128,
    model_ms: u128,
    dispatch_ms: u128,
    action: Option<&'static str>,
    acknowledged: bool,
}
#[derive(Serialize)]
pub struct Outcome {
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
    let start = Instant::now();
    let caps = executor.capabilities();
    let mut steps = vec![];
    let mut history = vec![];
    let mut pending = None;
    let mut unstable = 0;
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
            let observed = Instant::now();
            steps.push(Step {
                turn,
                ..Step::default()
            });
            let step = steps.last_mut().unwrap();
            let obs = if pending.is_some() && matches!(task.expect, Receipt::Control { .. }) {
                executor.observe_receipt(turn)
            } else {
                executor.observe(turn)
            };
            step.observe_ms = observed.elapsed().as_millis();
            // A receipt can appear between a host's before/after samples.
            // Retry reads only, preserving any pending write and its deadline.
            if matches!(obs, Err("unstable_window")) && unstable < 3 {
                unstable += 1;
                std::thread::sleep(Duration::from_millis(4 << (unstable - 1)));
                continue;
            }
            unstable = 0;
            let mut obs = obs?;
            check()?;
            if obs.turn != turn {
                return Err("stale_observation");
            }
            if task.verified(&obs)? {
                return Ok(());
            }
            // After a button or coordinate action, poll only. Never resubmit.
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
            let t = Instant::now();
            let decision = model.decide(&task.goal, &obs, &task.allow, &history);
            step.model_ms = t.elapsed().as_millis();
            check()?;
            let Decision {
                turn: source,
                action,
            } = decision?;
            if source != turn || observed.elapsed() >= Duration::from_secs(15) {
                return Err("expired_frame");
            }
            step.action = Some(action.kind());
            if action == Action::Listen {
                // No lease survives into the next observation.
                continue;
            }
            task.check(&obs, &action, &history)?;
            check()?;
            let t = Instant::now();
            let sent = executor.dispatch(turn, &action);
            step.dispatch_ms = t.elapsed().as_millis();
            sent?;
            step.acknowledged = true;
            if matches!(action, Action::Invoke { .. } | Action::Click { .. }) {
                pending = Some(Instant::now() + Duration::from_secs(3));
            }
            history.push(action);
        }
        Err("step_limit")
    })();
    if cancelled() {
        executor.handoff();
    }
    Outcome {
        ok: result.is_ok(),
        error: result.err(),
        elapsed_ms: start.elapsed().as_millis(),
        capabilities: caps,
        steps,
    }
}
