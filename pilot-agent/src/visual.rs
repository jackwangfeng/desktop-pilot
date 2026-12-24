//! Single desktop click learned from an authorized frame. Only exact,
//! unique translations are replayed. No image is written to the catalog.
use super::*;

const R: u32 = 12;
const SIDE: u32 = 2 * R + 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Visual {
    point: [u32; 2],
    pub(crate) guard: String,
    target: Patch,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    digest: String,
    // Sparse color probes reject most locations before hashing a tile.
    probes: [[u8; 5]; 4],
}

fn digest(frame: &Frame, [x, y]: [u32; 2]) -> Result<String> {
    if x < R || y < R || x >= frame.width.saturating_sub(R) || y >= frame.height.saturating_sub(R) {
        return Err("visual_patch_out_of_bounds");
    }
    let mut data = [0u8; (SIDE * SIDE * 3) as usize];
    for (i, chunk) in data.chunks_exact_mut(3).enumerate() {
        chunk.copy_from_slice(&frame.rgb(x - R + i as u32 % SIDE, y - R + i as u32 / SIDE));
    }
    Ok(blake3::hash(&data).to_hex().to_string())
}

impl Patch {
    fn learn(frame: &Frame, point: [u32; 2]) -> Result<Self> {
        let digest = digest(frame, point)?;
        let mut samples = Vec::new();
        for dy in 0..SIDE {
            for dx in 0..SIDE {
                let [r, g, b] = frame.rgb(point[0] - R + dx, point[1] - R + dy);
                samples.push([dx as u8, dy as u8, r, g, b]);
            }
        }
        let mut probes = [[0; 5]; 4];
        // Prefer colors uncommon inside the patch, spread across quadrants.
        let mut counts = std::collections::HashMap::new();
        for p in &samples {
            *counts.entry(&p[2..]).or_insert(0usize) += 1;
        }
        if counts.values().copied().max().unwrap() > samples.len() - 16 {
            return Err("visual_low_detail");
        }
        for (i, probe) in probes.iter_mut().enumerate() {
            *probe = *samples
                .iter()
                .filter(|p| usize::from(p[0] >= R as u8) + 2 * usize::from(p[1] >= R as u8) == i)
                .min_by_key(|p| counts[&p[2..]])
                .unwrap();
        }
        probes.sort_by_key(|p| counts[&p[2..]]);
        Ok(Self { digest, probes })
    }
    fn locate(&self, frame: &Frame, [l, t, w, h]: [u32; 4]) -> Result<[u32; 2]> {
        if self
            .probes
            .iter()
            .any(|p| p[0] as u32 >= SIDE || p[1] as u32 >= SIDE)
            || self.digest.len() != 64
        {
            return Err("invalid_skill");
        }
        let mut found = None;
        let mut candidates = 0;
        for y in t.max(R)..t.saturating_add(h).min(frame.height.saturating_sub(R)) {
            for x in l.max(R)..l.saturating_add(w).min(frame.width.saturating_sub(R)) {
                if self.probes.iter().all(|&[dx, dy, r, g, b]| {
                    frame.rgb(x - R + dx as u32, y - R + dy as u32) == [r, g, b]
                }) {
                    candidates += 1;
                    if candidates > 4096 {
                        return Err("visual_too_many_candidates");
                    }
                    if digest(frame, [x, y])? == self.digest && found.replace([x, y]).is_some() {
                        return Err("ambiguous_visual_target");
                    }
                }
            }
        }
        found.ok_or("visual_target_missing")
    }
}

impl Visual {
    pub(crate) fn matches(&self, frame: &Frame, point: Option<[u32; 2]>) -> bool {
        point.is_none_or(|p| p == self.point)
            && digest(frame, self.point).is_ok_and(|v| v == self.guard)
    }
    pub(crate) fn locate(&self, frame: &Frame, grant: &Grant) -> Result<[u32; 2]> {
        self.target
            .locate(frame, grant.click_rect.ok_or("outside_scope")?)
    }
    pub(crate) fn point(&self) -> [u32; 2] {
        self.point
    }
}

pub(crate) struct Vision<'a> {
    point: [u32; 2],
    guard: String,
    pub plan: Option<Visual>,
    provider: Option<&'a mut dyn ModelProvider>,
}
impl<'a> Vision<'a> {
    pub fn new(
        frame: &Frame,
        point: [u32; 2],
        plan: Option<Visual>,
        provider: Option<&'a mut dyn ModelProvider>,
    ) -> Result<Self> {
        let guard = Patch::learn(frame, point)?.digest;
        Ok(Self {
            point,
            guard,
            plan,
            provider,
        })
    }
}
impl ModelProvider for Vision<'_> {
    fn live_vision(&self) -> bool {
        self.provider.as_ref().is_some_and(|m| m.live_vision())
    }
    fn finish_task(&mut self) {
        if let Some(m) = self.provider.as_deref_mut() {
            m.finish_task()
        }
    }
    fn supports_images(&self) -> bool {
        self.provider.as_ref().is_none_or(|m| m.supports_images())
    }
    fn validate_state(&self, obs: &Observation, completed: usize, verified: bool) -> Result<()> {
        if verified && completed != 1 {
            return Err("unexpected_skill_receipt");
        }
        if completed > 0 && digest(&image(obs)?, self.point)? != self.guard {
            return Err("skill_anchor_changed");
        }
        Ok(())
    }
    fn decide(
        &mut self,
        goal: &str,
        obs: &Observation,
        grant: &Grant,
        history: &[Action],
    ) -> Result<Decision> {
        self.decide_live(goal, obs, grant, history, &mut || Ok(()))
    }
    fn decide_live(
        &mut self,
        goal: &str,
        obs: &Observation,
        grant: &Grant,
        history: &[Action],
        poll: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Decision> {
        let frame = image(obs)?;
        if digest(&frame, self.point)? != self.guard {
            return Err("skill_anchor_changed");
        }
        if let Some(plan) = &self.plan {
            let [x, y] = plan.locate(&frame, grant)?;
            return Ok(Decision {
                turn: obs.turn,
                action: Action::Click { x, y },
            });
        }
        let decision = self
            .provider
            .as_deref_mut()
            .ok_or("missing_provider")?
            .decide_live(goal, obs, grant, history, poll)?;
        if let Action::Click { x, y } = decision.action {
            let plan = Visual {
                point: self.point,
                guard: self.guard.clone(),
                target: Patch::learn(&frame, [x, y])?,
            };
            if plan.locate(&frame, grant)? != [x, y] {
                return Err("outside_scope");
            }
            self.plan = Some(plan);
        } else if !matches!(decision.action, Action::Listen | Action::Stop) {
            return Err("unsupported_skill_action");
        }
        Ok(decision)
    }
}
