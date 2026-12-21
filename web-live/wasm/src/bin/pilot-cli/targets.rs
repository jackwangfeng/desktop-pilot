//! A command always names a preauthorized target. Switching, failing a
//! command, or handing off discards the previous local action lease.
use super::{Agent, BufRead, Value, command, io, json};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
};

enum Target {
    Pending(String),
    Connected(Box<Agent>),
    Closed,
}
#[derive(Default)]
pub(super) struct Targets {
    entries: HashMap<String, Target>,
    active: Option<String>,
}

impl Targets {
    pub(super) fn read(input: &mut impl BufRead) -> io::Result<Self> {
        let bad = || io::Error::other("invalid invitation list");
        let mut line = String::new();
        input.take(4096).read_line(&mut line)?;
        if !line.ends_with('\n') {
            return Err(bad());
        }
        let list: Vec<Value> = serde_json::from_str(&line).map_err(|_| bad())?;
        if !(2..=8).contains(&list.len()) {
            return Err(bad());
        }
        let mut endpoints = HashSet::new();
        let mut targets = Self::default();
        for entry in list {
            let name = entry["target"].as_str().ok_or_else(bad)?;
            let invite = entry["invite"].as_str().ok_or_else(bad)?;
            let addr = Agent::invitation_address(invite).ok_or_else(bad)?;
            if entry.as_object().unwrap().len() != 2
                || !(1..=32).contains(&name.len())
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                || !endpoints.insert(addr)
                || targets.entries.contains_key(name)
            {
                return Err(bad());
            }
            targets
                .entries
                .insert(name.to_owned(), Target::Pending(format!("{invite}\n")));
        }
        Ok(targets)
    }

    fn release(&mut self) {
        if let Some(name) = self.active.take()
            && let Some(Target::Connected(agent)) = self.entries.get_mut(&name)
        {
            agent.release();
        }
    }

    pub(super) fn dispatch(&mut self, mut req: Value) -> Value {
        let name = req.as_object_mut().and_then(|q| q.remove("target"));
        let target = name.as_ref().and_then(Value::as_str);
        if target != self.active.as_deref() {
            self.release()
        }
        let Some(name) = target else {
            return json!({"ok":false,"error":"missing_target"});
        };
        let Some(entry) = self.entries.get_mut(name) else {
            return json!({"ok":false,"error":"unknown_target"});
        };
        let mut result = if req["op"] == "disconnect" {
            *entry = Target::Closed;
            self.active = None;
            json!({"ok":true,"disconnected":true})
        } else if req["op"] == "release" {
            self.release();
            json!({"ok":true,"observe_required":true})
        } else {
            self.active = Some(name.to_owned());
            entry.execute(req)
        };
        if result["ok"] != true {
            self.release()
        }
        result["target"] = json!(name);
        result
    }
}

impl Target {
    fn execute(&mut self, req: Value) -> Value {
        if let Self::Pending(line) = self {
            if !matches!(req["op"].as_str(), Some("observe" | "wait_for")) {
                return json!({"ok":false,"error":"observe_first"});
            }
            let Ok(agent) = Agent::from_source("--invite-stdin".as_ref(), &mut line.as_bytes())
            else {
                *self = Self::Closed;
                return json!({"ok":false,"error":"connection_failed"});
            };
            *self = Self::Connected(Box::new(agent));
        }
        let Self::Connected(agent) = self else {
            return json!({"ok":false,"error":"target_closed"});
        };
        let write = matches!(
            req["op"].as_str(),
            Some("invoke" | "set_text" | "act_and_wait")
        );
        match command(agent, req) {
            Ok(result) => result,
            Err(_) => {
                *self = Self::Closed;
                json!({"ok":false,"error":"target_closed","outcome_unknown":write})
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_all_targets_before_any_connection() {
        let invite = |port| {
            format!(
                "pilot+ai://127.0.0.1:{port}#{}.{}",
                "a".repeat(64),
                "b".repeat(64)
            )
        };
        let read = |name, port| {
            let list =
                json!([{"target":"a","invite":invite(3)},{"target":name,"invite":invite(port)}]);
            Targets::read(&mut format!("{list}\n").as_bytes())
        };
        assert!(read("a", 4).is_err());
        assert!(read("b", 3).is_err());
        assert!(read("x/b", 4).is_err());
        let mut targets = read("b", 4).unwrap();
        assert_eq!(
            targets.dispatch(json!({"op":"observe"}))["error"],
            "missing_target"
        );
        assert_eq!(
            targets.dispatch(json!({"op":"observe","target":"c"}))["error"],
            "unknown_target"
        );
        assert_eq!(
            targets.dispatch(json!({"op":"invoke","target":"a","frame":"b","id":"c0"}))["error"],
            "observe_first"
        );
        assert_eq!(
            targets.dispatch(json!({"op":"disconnect","target":"a"}))["ok"],
            true
        );
        assert_eq!(
            targets.dispatch(json!({"op":"observe","target":"a"}))["error"],
            "target_closed"
        );
        assert_eq!(
            targets.dispatch(json!({"op":"invoke","target":"b","frame":"a","id":"c0"}))["error"],
            "observe_first"
        );
    }
}
