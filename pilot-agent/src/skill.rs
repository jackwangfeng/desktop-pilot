//! Learn a parameterized control sequence from a verified run.
//! Skills never grant authority. The usual task and executor checks still run.
use super::*;
pub mod catalog;
pub fn validate_values(goal: &str, allow: &Grant, values: &BTreeMap<String, String>) -> Result<()> {
    if values
        .iter()
        .any(|(key, value)| !valid(value) || !allow.set_text.contains(key) || !goal.contains(value))
    {
        return Err("invalid_skill_values");
    }
    Ok(())
}
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Skill {
    version: u8,
    scope: Scope,
    anchor: Anchor,
    expect: Receipt,
    steps: Vec<StepSpec>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Anchor {
    role: String,
    name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum StepSpec {
    SetText { name: String, role: String },
    Invoke { name: String, role: String },
}

impl Anchor {
    fn check(&self, obs: &Observation) -> Result<()> {
        if obs
            .controls
            .iter()
            .filter(|c| c.role == self.role && c.name == self.name)
            .count()
            != 1
        {
            return Err("skill_anchor_changed");
        }
        Ok(())
    }
}

impl Skill {
    pub fn new(task: &Task, scope: Scope, role: String, name: String) -> Result<Self> {
        if scope == Scope::Desktop
            || !valid(&role)
            || !valid(&name)
            || !matches!(task.expect, Receipt::Control { .. })
        {
            return Err("invalid_skill_scope");
        }
        Ok(Self {
            version: 1,
            scope,
            anchor: Anchor { role, name },
            expect: task.expect.clone(),
            steps: vec![],
        })
    }

    pub fn matches_anchor(&self, role: &str, name: &str) -> bool {
        self.anchor.role == role && self.anchor.name == name
    }

    /// No plaintext input values, goals, frames or runtime IDs are retained.
    pub fn learn(
        &mut self,
        task: &Task,
        provider: &mut dyn ModelProvider,
        bindings: Option<&BTreeMap<String, String>>,
        executor: &mut dyn Executor,
        cancelled: &dyn Fn() -> bool,
    ) -> Outcome {
        self.learn_from(task, provider, bindings, executor, cancelled, None)
    }

    fn learn_from(
        &mut self,
        task: &Task,
        provider: &mut dyn ModelProvider,
        bindings: Option<&BTreeMap<String, String>>,
        executor: &mut dyn Executor,
        cancelled: &dyn Fn() -> bool,
        initial: Option<(Instant, Observation, Option<Vec<String>>)>,
    ) -> Outcome {
        let (initial, expected) = match initial {
            Some((start, obs, buttons)) => (Some((start, obs)), buttons),
            None => (None, None),
        };
        // A repair may update roles, never replace, skip or add a button.
        let required_buttons = (initial.is_some() && !self.steps.is_empty()).then(|| {
            self.steps
                .iter()
                .filter_map(|s| match s {
                    StepSpec::Invoke { name, .. } => Some(name.clone()),
                    _ => None,
                })
                .collect()
        });
        self.version = 1;
        self.steps.clear();
        let mut teacher = Teacher {
            skill: self,
            repairing: required_buttons.is_some(),
            required_buttons: required_buttons.or(expected),
            provider,
            bindings,
        };
        let outcome = run_from(task, &mut teacher, executor, cancelled, initial);
        if !outcome.ok
            || outcome.steps.iter().filter(|s| s.acknowledged).count() != self.steps.len()
        {
            self.steps.clear();
        }
        outcome
    }

    pub fn save(&self, path: &str) -> Result<()> {
        use std::io::Write;
        if self.steps.is_empty() {
            return Err("nothing_learned");
        }
        let raw = serde_json::to_vec_pretty(self).map_err(|_| "invalid_skill")?;
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path).map_err(|_| "skill_create_failed")?;
        file.write_all(&raw)
            .and_then(|_| file.sync_all())
            .map_err(|_| "skill_write_failed")
    }

    pub fn bind(
        self,
        task: &Task,
        scope: Scope,
        values: BTreeMap<String, String>,
    ) -> Result<Player> {
        self.bind_inner(task, scope, values, false)
    }

    /// Explicit opt-in to replay an ordered chain of newly revealed buttons.
    pub fn bind_staged(
        self,
        task: &Task,
        scope: Scope,
        values: BTreeMap<String, String>,
    ) -> Result<Player> {
        self.bind_inner(task, scope, values, true)
    }
    fn bind_inner(
        self,
        task: &Task,
        scope: Scope,
        values: BTreeMap<String, String>,
        staged: bool,
    ) -> Result<Player> {
        if matches!(self.version, 2 | 3) {
            let buttons: Vec<_> = self
                .steps
                .iter()
                .filter_map(|s| {
                    if let StepSpec::Invoke { name, .. } = s {
                        Some(name.as_str())
                    } else {
                        None
                    }
                })
                .collect();
            if !staged
                || buttons.len() < 2
                || (self.version == 2 && buttons != task.allow.invoke)
                || buttons.iter().collect::<BTreeSet<_>>().len() != buttons.len()
                || self
                    .steps
                    .iter()
                    .skip_while(|s| matches!(s, StepSpec::SetText { .. }))
                    .any(|s| !matches!(s, StepSpec::Invoke { .. }))
            {
                return Err("invalid_skill");
            }
        }
        if !matches!(self.version, 1..=3)
            || self.scope != scope
            || scope == Scope::Desktop
            || !valid(&self.anchor.role)
            || !valid(&self.anchor.name)
            || self.expect != task.expect
            || !matches!(self.expect, Receipt::Control { .. })
            || !(1..=8).contains(&self.steps.len())
        {
            return Err("invalid_skill");
        }
        let mut fields = BTreeSet::new();
        for (index, step) in self.steps.iter().enumerate() {
            let (name, role, allowed) = match step {
                StepSpec::SetText { name, role } => {
                    if !fields.insert(name)
                        || !values
                            .get(name)
                            .is_some_and(|v| valid(v) && task.goal.contains(v))
                    {
                        return Err("invalid_skill_values");
                    }
                    (name, role, &task.allow.set_text)
                }
                StepSpec::Invoke { name, role } => {
                    if self.version == 1 && index + 1 != self.steps.len() {
                        return Err("invalid_skill");
                    }
                    (name, role, &task.allow.invoke)
                }
            };
            if !valid(name) || !valid(role) || !allowed.contains(name) {
                return Err("outside_scope");
            }
        }
        if fields.len() != values.len() {
            return Err("invalid_skill_values");
        }
        Ok(Player {
            skill: self,
            values,
        })
    }
}

struct Teacher<'a> {
    repairing: bool,
    required_buttons: Option<Vec<String>>,
    skill: &'a mut Skill,
    provider: &'a mut dyn ModelProvider,
    bindings: Option<&'a BTreeMap<String, String>>,
}
impl ModelProvider for Teacher<'_> {
    fn form_stats(&self) -> Option<(usize, usize)> {
        self.provider.form_stats()
    }
    fn binding_changed(&mut self) -> Result<()> {
        self.provider.binding_changed()
    }
    fn continuous(&self) -> bool {
        self.provider.continuous()
    }
    fn discard_proposal(&mut self, completed: usize) {
        // A proposal may be stale at the final lease check, before dispatch.
        self.skill.steps.truncate(completed);
        self.provider.discard_proposal(completed);
    }
    fn live_vision(&self) -> bool {
        self.provider.live_vision()
    }
    fn finish_task(&mut self) {
        self.provider.finish_task()
    }
    fn adaptive(&self) -> bool {
        self.provider.adaptive()
    }
    fn follows_changes(&self) -> bool {
        self.provider.follows_changes()
    }
    fn next_button(&self, n: usize) -> Option<&str> {
        self.provider.next_button(n)
    }

    fn validate_state(&self, obs: &Observation, completed: usize, verified: bool) -> Result<()> {
        self.provider.validate_state(obs, completed, verified)?;
        self.skill.anchor.check(obs)?;
        if verified && completed == 0 {
            return Err("already_satisfied");
        }
        if verified
            && self.required_buttons.as_ref().is_some_and(|buttons| {
                self.skill
                    .steps
                    .iter()
                    .filter(|s| matches!(s, StepSpec::Invoke { .. }))
                    .count()
                    != buttons.len()
            })
        {
            return Err("unexpected_skill_receipt");
        }
        if verified
            && self.bindings.is_some_and(|b| {
                b.len()
                    != self
                        .skill
                        .steps
                        .iter()
                        .filter(|s| matches!(s, StepSpec::SetText { .. }))
                        .count()
            })
        {
            return Err("incomplete_skill");
        }
        Ok(())
    }
    fn supports_images(&self) -> bool {
        self.provider.supports_images()
    }
    fn decide(
        &mut self,
        goal: &str,
        obs: &Observation,
        allow: &Grant,
        history: &[Action],
    ) -> Result<Decision> {
        self.decide_live(goal, obs, allow, history, &mut || Ok(()))
    }
    fn decide_live(
        &mut self,
        goal: &str,
        obs: &Observation,
        allow: &Grant,
        history: &[Action],
        poll: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Decision> {
        if let Some(b) = self.bindings {
            validate_values(goal, allow, b)?;
        }
        if self.provider.requires_bindings()
            && !allow.set_text.is_empty()
            && self.bindings.is_none_or(|b| b.is_empty())
        {
            return Err("skill_bindings_required");
        }
        let decision = self.provider.decide_live(goal, obs, allow, history, poll)?;
        if let Some(bindings) = self.bindings {
            match &decision.action {
                Action::SetText { name, value } if bindings.get(name) != Some(value) => {
                    return Err("skill_value_mismatch");
                }
                Action::Invoke { .. }
                    if bindings.len()
                        != history
                            .iter()
                            .filter(|a| matches!(a, Action::SetText { .. }))
                            .count() =>
                {
                    return Err("incomplete_skill");
                }
                _ => (),
            }
        }
        if let Action::Invoke { name } = &decision.action
            && let Some(buttons) = &self.required_buttons
            && buttons.get(
                history
                    .iter()
                    .filter(|a| matches!(a, Action::Invoke { .. }))
                    .count(),
            ) != Some(name)
        {
            return Err(if self.repairing {
                "repair_action_changed"
            } else {
                "skill_sequence_changed"
            });
        }
        let target = |name: &str| -> Result<String> {
            let role = &control(obs, name, decision.action.kind())?.role;
            if !valid(role) {
                return Err("invalid_skill_role");
            }
            Ok(role.clone())
        };
        let step = match &decision.action {
            Action::SetText { name, .. } => StepSpec::SetText {
                name: name.clone(),
                role: target(name)?,
            },
            Action::Invoke { name } => StepSpec::Invoke {
                name: name.clone(),
                role: target(name)?,
            },
            Action::Click { .. } => return Err("unsupported_skill_action"),
            Action::Listen | Action::Stop => return Ok(decision),
        };
        if matches!(step, StepSpec::Invoke { .. })
            && self.provider.next_button(history.len() + 1).is_some()
        {
            self.skill.version = 2;
        }
        if self.provider.follows_changes()
            && matches!(step, StepSpec::Invoke { .. })
            && history.iter().any(|a| matches!(a, Action::Invoke { .. }))
        {
            self.skill.version = 3;
        }
        self.skill.steps.push(step);
        Ok(decision)
    }
}

pub struct Player {
    skill: Skill,
    values: BTreeMap<String, String>,
}
impl ModelProvider for Player {
    fn next_button(&self, n: usize) -> Option<&str> {
        if matches!(self.skill.version, 2 | 3)
            && let Some(StepSpec::Invoke { name, .. }) = self.skill.steps.get(n)
        {
            Some(name)
        } else {
            None
        }
    }

    fn validate_state(&self, obs: &Observation, completed: usize, verified: bool) -> Result<()> {
        self.skill.anchor.check(obs)?;
        if verified && completed != self.skill.steps.len() {
            return Err("unexpected_skill_receipt");
        }
        Ok(())
    }
    fn supports_images(&self) -> bool {
        true
    }
    fn decide(
        &mut self,
        _: &str,
        obs: &Observation,
        _: &Grant,
        history: &[Action],
    ) -> Result<Decision> {
        let (action, role, name) = match self
            .skill
            .steps
            .get(history.len())
            .ok_or("skill_exhausted")?
        {
            StepSpec::SetText { name, role } => (
                Action::SetText {
                    name: name.clone(),
                    value: self.values[name].clone(),
                },
                role,
                name,
            ),
            StepSpec::Invoke { name, role } => (Action::Invoke { name: name.clone() }, role, name),
        };
        if &control(obs, name, action.kind())?.role != role {
            return Err("skill_role_changed");
        }
        Ok(Decision {
            turn: obs.turn,
            action,
        })
    }
}
