use serde::{Deserialize, Serialize};
pub type Result<T> = std::result::Result<T, &'static str>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub timeout_ms: u64,
    pub actions: Vec<Action>,
    pub target: Option<Target>,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub id: u64,
    pub title: String,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    WaitWindow { title: String, timeout_ms: u64 },
    Click { x: i16, y: i16, button: Button },
    WaitClosed { timeout_ms: u64 },
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    Left,
}
fn valid_title(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.contains('\0')
}
impl Request {
    pub fn validate(&self) -> Result<()> {
        if !(1..=60000).contains(&self.timeout_ms) || !(1..=64).contains(&self.actions.len()) {
            return Err("invalid_limits");
        }
        if let Some(t) = &self.target
            && (t.id == 0 || t.id > u32::MAX as u64 || !valid_title(&t.title))
        {
            return Err("invalid_target");
        }
        let mut bound = self.target.is_some();
        for a in &self.actions {
            match a {
                Action::WaitWindow { title, timeout_ms } => {
                    if !valid_title(title) || !(1..=60000).contains(timeout_ms) {
                        return Err("invalid_wait");
                    }
                    bound = true;
                }
                _ if !bound => return Err("no_target"),
                Action::Click { x, y, .. } => {
                    if *x < 0 || *y < 0 {
                        return Err("out_of_bounds");
                    }
                }
                Action::WaitClosed { timeout_ms } => {
                    if !(1..=60000).contains(timeout_ms) {
                        return Err("invalid_wait");
                    }
                    bound = false;
                }
            }
        }
        Ok(())
    }
}
#[derive(Serialize, Default)]
pub struct Report {
    pub ok: bool,
    pub elapsed_ms: f64,
    pub steps: Vec<Step>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_id: Option<u64>,
}
#[derive(Serialize)]
pub struct Step {
    pub op: &'static str,
    pub elapsed_ms: f64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_ns: Option<u64>,
}
