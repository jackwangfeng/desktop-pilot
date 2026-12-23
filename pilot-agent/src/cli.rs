use super::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

pub enum Target {
    Window(u32),
    Desktop(Option<u64>),
    Socket(String),
    Invite(String),
}
pub struct Cli {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    caps: Capabilities,
    lease: Option<(u32, Value)>,
}

impl Cli {
    pub fn open(target: Target, write: bool, images: bool) -> Result<Self> {
        let exe = std::env::current_exe()
            .map_err(|_| "missing_cli")?
            .with_file_name(format!("pilot-cli{}", std::env::consts::EXE_SUFFIX));
        let mut cmd = Command::new(exe);
        let mut invite = None;
        let scope = match target {
            Target::Window(id) if id > 0 => {
                cmd.arg("--local").arg(id.to_string());
                Scope::Window
            }
            Target::Desktop(key) => {
                cmd.args(["--local", "desktop"]);
                if let Some(k) = key {
                    cmd.arg("--display").arg(k.to_string());
                }
                Scope::Desktop
            }
            Target::Socket(path) if std::path::Path::new(&path).is_absolute() => {
                cmd.arg(path);
                Scope::Socket
            }
            Target::Invite(line)
                if line.starts_with("pilot+ai://") && !line.chars().any(char::is_control) =>
            {
                invite = Some(line);
                cmd.arg("--invite-stdin");
                Scope::Invite
            }
            _ => return Err("invalid_target"),
        };
        if write && matches!(scope, Scope::Window | Scope::Desktop) {
            cmd.arg("--write");
        }
        let mut child = cmd
            .arg("session")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "missing_cli")?;
        let mut cli = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            caps: Capabilities {
                scope,
                writable: write,
                images,
            },
            lease: None,
        };
        if let Some(key) = invite {
            writeln!(cli.input, "{key}").map_err(|_| "invite_failed")?;
        }
        Ok(cli)
    }

    fn snapshot(&mut self, turn: u32, receipt_only: bool) -> Result<Observation> {
        self.lease = None;
        let images = self.caps.images && !receipt_only;
        let mut r = self.exchange(if images {
            json!({"op":"observe","image":true})
        } else {
            json!({"op":"observe","controls_only":true})
        })?;
        if !r["frame"].is_string() {
            return Err("missing_frame");
        }
        let mut obs = Observation {
            turn,
            ..Default::default()
        };
        let desktop = self.caps.scope == Scope::Desktop;
        if desktop != (r["scope"] == "desktop") {
            return Err("scope_changed");
        }
        let rect = &r["window"]["rect"];
        for (axis, v) in [
            (if desktop { &r["width"] } else { &rect[2] }, &mut obs.width),
            (
                if desktop { &r["height"] } else { &rect[3] },
                &mut obs.height,
            ),
        ] {
            *v = axis
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or("missing_dimensions")?;
        }
        if images {
            let Value::String(png) = r["png_base64"].take() else {
                return Err("missing_image");
            };
            obs.png = Some(png);
        }
        if !desktop {
            for c in r["controls"].as_array().ok_or("missing_controls")? {
                obs.controls.push(Control {
                    name: c["name"].as_str().unwrap_or_default().into(),
                    role: c["role"].as_str().unwrap_or_default().into(),
                    enabled: c["enabled"] == true,
                    actions: c["actions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect(),
                });
            }
        }
        if !receipt_only {
            // Keep only the opaque identifiers needed by dispatch.
            let frame = r["frame"].take();
            let controls = r["controls"].take();
            self.lease = Some((
                turn,
                Value::Object(serde_json::Map::from_iter([
                    ("frame".into(), frame),
                    ("controls".into(), controls),
                ])),
            ));
        }
        Ok(obs)
    }
    fn exchange(&mut self, req: Value) -> Result<Value> {
        writeln!(self.input, "{req}")
            .and_then(|_| self.input.flush())
            .map_err(|_| "cli_unavailable")?;
        let mut line = String::new();
        self.output
            .by_ref()
            .take(64 * 1024 * 1024)
            .read_line(&mut line)
            .map_err(|_| "cli_unavailable")?;
        if !line.ends_with('\n') {
            return Err("cli_unavailable");
        }
        let r: Value = serde_json::from_str(&line).map_err(|_| "bad_cli_reply")?;
        if r["ok"] != true {
            let err = r["error"].as_str();
            return Err([
                "expired_frame",
                "stale_image",
                "read_only",
                "stale_controls",
                "unstable_window",
                "stopped",
                "window_changed",
                "invalid_action",
                "out_of_bounds",
            ]
            .into_iter()
            .find(|v| Some(*v) == err)
            .unwrap_or("cli_refused"));
        }
        Ok(r)
    }
}
impl Drop for Cli {
    fn drop(&mut self) {
        let _ = writeln!(self.input, "quit");
        let _ = self.child.wait();
    }
}
impl Executor for Cli {
    fn capabilities(&self) -> Capabilities {
        self.caps
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        self.snapshot(turn, false)
    }
    fn observe_receipt(&mut self, turn: u32) -> Result<Observation> {
        self.snapshot(turn, true)
    }
    fn dispatch(&mut self, turn: u32, action: &Action) -> Result<()> {
        let (_, r) = self
            .lease
            .take()
            .filter(|(t, _)| *t == turn)
            .ok_or("expired_frame")?;
        if !self.caps.writable {
            return Err("read_only");
        }
        let mut req = json!({"frame":r["frame"],"op":action.kind()});
        match action {
            Action::SetText { name, .. } | Action::Invoke { name }
                if self.caps.scope != Scope::Desktop =>
            {
                let mut matching = r["controls"]
                    .as_array()
                    .ok_or("missing_controls")?
                    .iter()
                    .filter(|c| c["name"] == *name);
                let id = matching
                    .next()
                    .and_then(|c| c["id"].as_str())
                    .ok_or("missing_control")?;
                if matching.next().is_some() {
                    return Err("ambiguous_control");
                }
                req["id"] = json!(id);
                if let Action::SetText { value, .. } = action {
                    req["value"] = json!(value);
                }
            }
            Action::Click { x, y } if self.caps.scope == Scope::Desktop => {
                req["x"] = json!(x);
                req["y"] = json!(y);
            }
            _ => return Err("outside_scope"),
        }
        self.exchange(req).map_err(|e| {
            if matches!(e, "cli_unavailable" | "bad_cli_reply") {
                "outcome_unknown"
            } else {
                e
            }
        })?;
        Ok(())
    }
    fn handoff(&mut self) {
        self.lease = None;
        let _ = self.exchange(json!({"op":"handoff"}));
    }
}
