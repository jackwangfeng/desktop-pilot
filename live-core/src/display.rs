//! The host owns output identity and selection. Only the kind and advertised
//! sizes cross the network. A virtual output never implies permission to create one.
use serde_json::{Value, json};

#[cfg(any(target_os = "macos", test))]
mod macos;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    System,
    Headless,
    VirtualMonitor,
    VirtualAdapter,
}

impl OutputKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Headless => "headless",
            Self::VirtualMonitor => "virtualMonitor",
            Self::VirtualAdapter => "virtualAdapter",
        }
    }
}

/// Implemented by native adapters for already enumerated outputs.
/// By default a lost monitor cannot be replaced by another monitor.
pub trait DisplayOutput: Eq + Sized {
    fn kind(&self) -> OutputKind;
    fn replacement(&self, outputs: &[Self], _single_at_start: bool) -> Option<usize> {
        unique(outputs, |d| d == self)
    }
}

fn unique<T>(outputs: &[T], matches: impl Fn(&T) -> bool) -> Option<usize> {
    let mut hits = outputs.iter().enumerate().filter(|(_, d)| matches(d));
    let (i, _) = hits.next()?;
    hits.next().is_none().then_some(i)
}

/// A desktop switch can briefly hide or resize the pinned display. Sharing is
/// paused at once. It only ends if the same display stays missing.
#[derive(Debug, Default)]
pub struct Grace(std::cell::Cell<Option<std::time::Instant>>);

impl Grace {
    pub const LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

    /// Returns true once the display has been missing for the whole limit.
    pub fn expired(&self, now: std::time::Instant) -> bool {
        let since = self.0.get().unwrap_or(now);
        self.0.set(Some(since));
        now.saturating_duration_since(since) >= Self::LIMIT
    }

    /// Any other result means the display was not seen to be missing.
    pub fn clear(&self) {
        self.0.set(None);
    }
}

/// A mode change always targets the currently granted display. Callers still
/// check their own mode catalog, lease and native display generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeRequest {
    Restore,
    Set(i32, i32),
}

impl ModeRequest {
    pub fn parse(event: &Value) -> Option<Self> {
        if event["kind"] != "resolution" {
            return None;
        }
        match event.as_object()?.len() {
            2 if event["restore"] == true => Some(Self::Restore),
            3 => {
                let dimension = |name: &str| {
                    event[name]
                        .as_u64()
                        .filter(|v| (1..=8192).contains(v))
                        .map(|v| v as i32)
                };
                Some(Self::Set(dimension("width")?, dimension("height")?))
            }
            _ => None,
        }
    }
}

fn display_pair(pair: &Value) -> bool {
    pair.as_array().is_some_and(|dims| {
        dims.len() == 2 && dims.iter().all(|n| matches!(n.as_u64(), Some(1..=8192)))
    })
}

/// Filter untrusted metadata. Unknown providers have no special semantics.
pub(crate) fn display_modes(info: &Value) -> Option<Value> {
    let modes = info["modes"].as_array()?;
    if !display_pair(&info["current"])
        || !display_pair(&info["original"])
        || modes.len() > 64
        || !modes.iter().all(display_pair)
    {
        return None;
    }
    let mut out = json!({"current":info["current"],"original":info["original"],"modes":modes});
    if display_pair(&info["pixels"]) {
        out["pixels"] = info["pixels"].clone();
    }
    if let Some(name) = info["output"].as_str()
        && [
            OutputKind::System,
            OutputKind::Headless,
            OutputKind::VirtualMonitor,
            OutputKind::VirtualAdapter,
        ]
        .iter()
        .any(|k| k.name() == name)
    {
        out["output"] = json!(name);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_display_only_expires_after_an_uninterrupted_limit() {
        let start = std::time::Instant::now();
        let ms = std::time::Duration::from_millis;
        let grace = Grace::default();
        assert!(!grace.expired(start));
        assert!(!grace.expired(start + Grace::LIMIT - ms(1)));
        // The display came back, or the desktop itself became unavailable.
        grace.clear();
        let again = start + Grace::LIMIT;
        assert!(!grace.expired(again));
        assert!(!grace.expired(again + Grace::LIMIT - ms(1)));
        assert!(grace.expired(again + Grace::LIMIT));
        assert!(grace.expired(again + Grace::LIMIT + ms(1)));
    }
    #[test]
    fn only_public_output_metadata_crosses_the_wire() {
        let mut info = json!({"current":[800,600],"original":[800,600],"modes":[[800,600]],"deviceId":42,"create":true});
        let old = display_modes(&info).unwrap();
        assert_eq!(old.as_object().unwrap().len(), 3);
        for kind in ["headless", "virtualMonitor", "virtualAdapter", "system"] {
            info["output"] = json!(kind);
            let packet = display_modes(&info).unwrap();
            assert_eq!(packet["output"], kind);
            assert_eq!(packet.as_object().unwrap().len(), 4);
        }
        info["output"] = json!("future");
        assert_eq!(display_modes(&info).unwrap(), old);
    }
}
