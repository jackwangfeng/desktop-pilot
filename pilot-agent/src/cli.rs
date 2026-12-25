use super::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
};

pub enum Target {
    Window(u32),
    Routed {
        id: u32,
        web_only: bool,
        expected: Option<String>,
    },
    Desktop(Option<u64>),
    Socket(String),
    Invite(String),
    Password(String),
}
struct Route {
    id: u32,
    pid: u64,
    title: String,
    key: String,
}

pub struct Cli {
    child: Child,
    input: Sender<String>,
    output: Receiver<String>,
    stopped: bool,
    route: Option<Route>,
    caps: Capabilities,
    lease: Option<(u32, Value, Instant)>,
}

// Host rectangles use screen coordinates. Ignore partial or invalid boxes:
// a clipped UI element is not a reliable way to locate a visual target.
fn region(window: &Value, control: &Value) -> Option<[u16; 4]> {
    fn rect(v: &Value) -> Option<[i64; 4]> {
        let [x, y, w, h] = v.as_array()?.as_slice() else {
            return None;
        };
        Some([x.as_i64()?, y.as_i64()?, w.as_i64()?, h.as_i64()?])
    }
    let [x, y, w, h] = rect(window)?;
    let [cx, cy, cw, ch] = rect(control)?;
    let (l, t) = (cx.checked_sub(x)?, cy.checked_sub(y)?);
    let (r, b) = (l.checked_add(cw)?, t.checked_add(ch)?);
    if l < 0 || t < 0 || cw <= 0 || ch <= 0 || r > w || b > h {
        return None;
    }
    let norm = |v: i64, dim: i64| ((i128::from(v) * 1000) / i128::from(dim)) as u16;
    let bounds = [norm(l, w), norm(t, h), norm(r, w), norm(b, h)];
    (bounds[0] < bounds[2] && bounds[1] < bounds[3]).then_some(bounds)
}

fn verify_route(
    r: &Value,
    id: u32,
    web_only: bool,
    expected: Option<&str>,
) -> Result<(Scope, String)> {
    use base64::Engine;
    if !r["title"].is_string()
        || r["xid"] != id
        || !["pid", "process_started"]
            .iter()
            .all(|k| r[*k].as_u64().is_some_and(|v| v > 0))
    {
        return Err("target_changed");
    }
    let context: [u8; 32] = base64::engine::general_purpose::STANDARD
        .decode(r["context"].as_str().ok_or("missing_identity")?)
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or("missing_identity")?;
    let scope = match r["scope"].as_str() {
        Some("web") => Scope::Web(context),
        Some("application") if !web_only => Scope::Application(context),
        _ => return Err("scope_changed"),
    };
    let key = blake3::hash(
        json!([id, r["pid"], r["process_started"], r["title"], scope])
            .to_string()
            .as_bytes(),
    )
    .to_hex()
    .to_string();
    if expected.is_some_and(|v| v != key) {
        return Err("target_changed");
    }
    Ok((scope, key))
}

impl Cli {
    pub fn open(target: Target, write: bool, images: bool) -> Result<Self> {
        Self::spawn(target, write, images, Stdio::null(), None)
    }

    /// Only for local form benchmarks. Preserve native timing diagnostics.
    pub fn form_lab(window: u32, write: bool) -> Result<Self> {
        Self::spawn(Target::Window(window), write, false, Stdio::inherit(), None)
    }

    pub fn controls(window: u32, write: bool) -> Result<Self> {
        Self::window_controls(window, write, false)
    }
    pub fn window_controls(window: u32, write: bool, background: bool) -> Result<Self> {
        if background && !cfg!(any(target_os = "macos", windows)) {
            return Err("background_unsupported");
        }
        Self::spawn(
            Target::Window(window),
            write,
            false,
            Stdio::null(),
            Some(background),
        )
    }
    fn spawn(
        target: Target,
        write: bool,
        images: bool,
        stderr: Stdio,
        controls: Option<bool>,
    ) -> Result<Self> {
        let exe = std::env::current_exe()
            .map_err(|_| "missing_cli")?
            .with_file_name(format!("pilot-cli{}", std::env::consts::EXE_SUFFIX));
        let mut cmd = Command::new(exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        cmd.env_remove("PILOT_AX_BACKGROUND")
            .env_remove("PILOT_UIA_MODE");
        if let Some(background) = controls
            && cfg!(windows)
        {
            cmd.env(
                "PILOT_UIA_MODE",
                if background {
                    "background"
                } else {
                    "foreground"
                },
            );
        }
        if let Some(background) = controls
            && cfg!(target_os = "macos")
        {
            if background {
                cmd.env("PILOT_AX_BACKGROUND", "1");
            }
            cmd.env("PILOT_LOCAL_AX_ONLY", "1")
                .env("PILOT_AX_TRANSITIONS", "1")
                .env_remove("PILOT_FORM_STAGES");
        }
        let mut invite = None;
        let mut routing = None;
        let scope = match target {
            Target::Routed {
                id,
                web_only,
                expected,
            } if id > 0 => {
                if images || controls.is_some() {
                    return Err("unsupported_web_mode");
                }
                if write && expected.is_none() {
                    return Err("target_key_required");
                }
                cmd.args(["--app", if web_only { "web-only" } else { "auto" }])
                    .arg(id.to_string());
                routing = Some((id, web_only, expected));
                Scope::Window // replaced before returning the executor
            }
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
            Target::Password(line) if !line.chars().any(char::is_control) => {
                invite = Some(line);
                cmd.arg("--password-stdin");
                Scope::Invite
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
            .stderr(stderr)
            .spawn()
            .map_err(|_| "missing_cli")?;
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (input, commands) = mpsc::channel::<String>();
        let (responses, output) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            if let Some(key) = invite
                && writeln!(stdin, "{key}").is_err()
            {
                return;
            }
            for command in commands {
                if writeln!(stdin, "{command}")
                    .and_then(|_| stdin.flush())
                    .is_err()
                    || command == "quit"
                {
                    break;
                }
                let mut line = String::new();
                if stdout
                    .by_ref()
                    .take(64 * 1024 * 1024)
                    .read_line(&mut line)
                    .is_err()
                    || !line.ends_with('\n')
                    || responses.send(line).is_err()
                {
                    break;
                }
            }
        });
        let mut cli = Self {
            input,
            output,
            stopped: false,
            route: None,
            child,
            caps: Capabilities {
                scope,
                writable: write,
                images,
            },
            lease: None,
        };
        if let Some((id, web_only, expected)) = routing {
            let r = cli.exchange(json!({"op":"route"}))?;
            let (scope, key) = verify_route(&r, id, web_only, expected.as_deref())?;
            cli.caps.scope = scope;
            cli.route = Some(Route {
                id,
                pid: r["pid"].as_u64().ok_or("missing_identity")?,
                title: r["title"].as_str().ok_or("missing_identity")?.to_owned(),
                key,
            });
        }
        Ok(cli)
    }

    pub fn inspect(id: u32) -> Result<Value> {
        let cli = Self::open(
            Target::Routed {
                id,
                web_only: false,
                expected: None,
            },
            false,
            false,
        )?;
        Ok(
            json!({"ok":true,"xid":id,"scope":cli.caps.scope.label(),"target_key":cli.route.as_ref().ok_or("invalid_target")?.key}),
        )
    }

    fn snapshot(
        &mut self,
        turn: u32,
        receipt_only: bool,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Observation> {
        self.lease = None;
        let started = Instant::now();
        let images = self.caps.images && !receipt_only;
        let mut r = self.exchange_checked(
            if matches!(self.caps.scope, Scope::Web(_)) {
                json!({"op":"observe"})
            } else if images {
                json!({"op":"observe","image":true})
            } else {
                json!({"op":"observe","controls_only":true})
            },
            check,
        )?;
        if !r["frame"].is_string() {
            return Err("missing_frame");
        }
        let mut obs = Observation {
            turn,
            ..Default::default()
        };
        let desktop = self.caps.scope == Scope::Desktop;
        if desktop != (r["scope"] == "desktop")
            || matches!(self.caps.scope, Scope::Web(_)) != (r["scope"] == "web")
            || self.route.as_ref().is_some_and(|route| {
                r["window"]["xid"] != route.id
                    || r["window"]["pid"] != route.pid
                    || r["window"]["title"] != route.title
            })
        {
            return Err("scope_changed");
        }
        let rect = r["window"]["rect"].clone();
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
                if images
                    && c["enabled"] == true
                    && c["actions"].as_array().is_some_and(|a| !a.is_empty())
                    && let Some(bounds) = region(&rect, &c["rect"])
                {
                    obs.regions.insert(
                        obs.controls.len(),
                        VisualRegion {
                            box_1000: bounds,
                            empty: c["empty"].as_bool(),
                            matches_expected: c["matches_expected"].as_bool(),
                        },
                    );
                }
                obs.controls.push(Control {
                    name: c["name"].as_str().unwrap_or_default().into(),
                    role: c["role"].as_str().unwrap_or_default().into(),
                    enabled: c["enabled"] == true,
                    actions: c["actions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .filter(|op| self.route.is_none() || matches!(*op, "set_text" | "invoke"))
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
                    ("window".into(), r["window"].take()),
                    ("frame".into(), frame),
                    ("controls".into(), controls),
                ])),
                started,
            ));
        }
        Ok(obs)
    }
    pub(crate) fn window_identity(&self) -> Result<&Value> {
        let window = &self.lease.as_ref().ok_or("expired_frame")?.1["window"];
        if window["pid"].as_u64().is_none() || window["xid"].as_u64().is_none() {
            return Err("missing_identity");
        }
        Ok(window)
    }
    pub(crate) fn target_geometry(&self, actions: &[Action]) -> Result<Vec<Value>> {
        let table = self.lease.as_ref().ok_or("expired_frame")?.1["controls"]
            .as_array()
            .ok_or("missing_controls")?;
        actions
            .iter()
            .map(|a| {
                let name = match a {
                    Action::SetText { name, .. } | Action::Invoke { name } => name,
                    _ => return Err("invalid_action"),
                };
                let row = unique_target(table.iter().filter(|c| c["name"] == *name), |c| {
                    c["actions"]
                        .as_array()
                        .is_some_and(|aa| aa.iter().any(|v| v == a.kind()))
                })?;
                Ok(row["rect"].clone())
            })
            .collect()
    }
    fn take_action(&mut self, turn: u32, action: &Action) -> Result<Value> {
        let (_, r, started) = self
            .lease
            .take()
            .filter(|(t, _, _)| *t == turn)
            .ok_or("expired_frame")?;
        if started.elapsed() >= Duration::from_secs(15) {
            return Err("expired_frame");
        }
        if !self.caps.writable {
            return Err("read_only");
        }
        let mut req = json!({"frame":r["frame"],"op":action.kind()});
        match action {
            Action::SetText { name, .. } | Action::Invoke { name }
                if self.caps.scope != Scope::Desktop =>
            {
                let named = r["controls"]
                    .as_array()
                    .ok_or("missing_controls")?
                    .iter()
                    .filter(|c| c["name"] == *name);
                let target = unique_target(named, |c| {
                    c["actions"]
                        .as_array()
                        .is_some_and(|actions| actions.iter().any(|a| a == action.kind()))
                })?;
                req["id"] = json!(target["id"].as_str().ok_or("missing_control")?);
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
        Ok(req)
    }
    fn exchange(&mut self, req: Value) -> Result<Value> {
        self.exchange_checked(req, &|| Ok(()))
    }
    fn abort(&mut self) {
        self.stopped = true;
        self.lease = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
    fn exchange_checked(&mut self, req: Value, check: &dyn Fn() -> Result<()>) -> Result<Value> {
        check()?;
        if self.stopped {
            return Err("cli_unavailable");
        }
        let writing = matches!(req["op"].as_str(), Some("set_text" | "invoke" | "click"));
        let limit = if req["op"] == "handoff" {
            Duration::from_millis(200)
        } else {
            Duration::from_secs(15)
        };
        let start = Instant::now();
        self.input
            .send(req.to_string())
            .map_err(|_| "cli_unavailable")?;
        let line = loop {
            if let Err(e) = check() {
                self.abort();
                return Err(if writing { "outcome_unknown" } else { e });
            }
            if start.elapsed() >= limit {
                self.abort();
                return Err("cli_unavailable");
            }
            match self.output.recv_timeout(Duration::from_millis(25)) {
                Ok(line) => break line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    self.abort();
                    return Err("cli_unavailable");
                }
            }
        };
        let r: Value = serde_json::from_str(&line).map_err(|_| "bad_cli_reply")?;
        if r["ok"] != true {
            let err = r["error"].as_str();
            return Err([
                "unsupported_browser",
                "ambiguous_window",
                "expired_frame",
                "stale_image",
                "read_only",
                "stale_controls",
                "unstable_window",
                "unsupported_control",
                "action_failed",
                "outcome_unknown",
                "window_unavailable",
                "accessibility_denied",
                "screen_recording_denied",
                "stopped",
                "window_changed",
                "user_takeover",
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
        if self.stopped {
            return;
        }
        let _ = self.input.send("quit".into());
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(200) {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        self.abort();
    }
}
impl Executor for Cli {
    fn lease_started(&self) -> Option<Instant> {
        self.lease.as_ref().map(|x| x.2)
    }
    fn carry_poll(&mut self, turn: u32) -> bool {
        if let Some((current, _, _)) = &mut self.lease
            && *current == turn
            && turn < u32::MAX
        {
            *current += 1;
            return true;
        }
        false
    }
    fn recovery_window(&self) -> Result<blake3::Hash> {
        if self.caps.scope != Scope::Window || self.caps.images {
            return Err("recovery_unsupported");
        }
        let window = self.window_identity()?;
        if window["pid"] == 0 || window["xid"] == 0 {
            return Err("missing_identity");
        }
        let started = window["process_started"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("recovery_unsupported")?;
        let title = window["title"].as_str().ok_or("missing_identity")?;
        // Geometry is revalidated inside each lease. The window can move between runs.
        Ok(blake3::hash(
            json!([window["pid"], started, window["xid"], title])
                .to_string()
                .as_bytes(),
        ))
    }
    fn verify_text_checked(
        &mut self,
        turn: u32,
        action: &Action,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        if !matches!(action, Action::SetText { .. }) {
            return Err("invalid_action");
        }
        self.recovery_window()?;
        let mut req = self.take_action(turn, action)?;
        req["op"] = "verify_text".into();
        let reply = self.exchange_checked(req, check)?;
        if reply["verified"] != true {
            return Err("field_not_verified");
        }
        Ok(())
    }
    fn capabilities(&self) -> Capabilities {
        self.caps
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        self.snapshot(turn, false, &|| Ok(()))
    }
    fn observe_receipt(&mut self, turn: u32) -> Result<Observation> {
        self.snapshot(turn, true, &|| Ok(()))
    }
    fn observe_checked(
        &mut self,
        turn: u32,
        receipt: bool,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Observation> {
        self.snapshot(turn, receipt, check)
    }
    fn binding(&self) -> Option<blake3::Hash> {
        let (_, r, _) = self.lease.as_ref()?;
        let mut digest = blake3::Hasher::new();
        digest.update(r["window"].to_string().as_bytes());
        for c in r["controls"].as_array().into_iter().flatten() {
            if c["role"] == "group"
                && c["name"] == ""
                && c["actions"].as_array().is_some_and(Vec::is_empty)
            {
                continue;
            }
            digest.update(
                json!([c["id"], c["rect"], c["checked"]])
                    .to_string()
                    .as_bytes(),
            );
        }
        Some(digest.finalize())
    }
    fn dispatch(&mut self, turn: u32, action: &Action) -> Result<()> {
        self.dispatch_checked(turn, action, &|| Ok(()))
    }
    fn dispatch_checked(
        &mut self,
        turn: u32,
        action: &Action,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let req = self.take_action(turn, action)?;
        let reply = self.exchange_checked(req, check).map_err(|e| {
            if matches!(e, "cli_unavailable" | "bad_cli_reply") {
                "outcome_unknown"
            } else {
                e
            }
        })?;
        if matches!(self.caps.scope, Scope::Web(_)) {
            let ack = match action {
                Action::SetText { .. } => "verified",
                Action::Invoke { .. } => "posted",
                _ => return Err("outside_scope"),
            };
            if reply[ack] != true {
                return Err("outcome_unknown");
            }
        }
        Ok(())
    }
    fn handoff(&mut self) {
        self.lease = None;
        let _ = self.exchange(json!({"op":"handoff"}));
    }
}

#[test]
fn regions_are_local_and_bounded() {
    let w = json!([-180, 20, 200, 100]);
    assert_eq!(
        region(&w, &json!([-160, 50, 40, 10])),
        Some([100, 300, 300, 400])
    );
    for rect in [
        json!([-181, 50, 40, 10]),
        json!([0, 0, 10, 1]),
        json!([0, 20, 30, 30]),
        json!([0, 40, 0, 1]),
        json!([i64::MAX, 40, 1, 1]),
        json!(null),
    ] {
        assert_eq!(region(&w, &rect), None);
    }
}
