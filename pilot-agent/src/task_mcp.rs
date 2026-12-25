//! One delegation per MCP connection. Authority and the idempotency key
//! come from the launcher, never from tool arguments.
use super::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Write, path::PathBuf, time::Instant};

type Fields = BTreeMap<String, String>;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    skills: PathBuf,
    memory: Option<PathBuf>,
    request_id: String,
    model: Option<Value>,
    anchor: (String, String),
    expect: Receipt,
    allow: Grant,
    #[serde(default)]
    digits_from: Fields,
    #[serde(default)]
    goal_only: bool,
    #[serde(default)]
    field_aliases: Fields,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Auto,
    Replay,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    goal: String,
    #[serde(default)]
    values: Fields,
    #[serde(default)]
    mode: Mode,
}

fn digits(obs: &Observation, prefix: &str) -> Result<String> {
    let mut candidates = obs
        .controls
        .iter()
        .filter(|c| c.role == "label" && c.actions.is_empty())
        .filter_map(|c| c.name.strip_prefix(prefix))
        .filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_digit()));
    let v = candidates.next().ok_or("missing_source")?;
    if candidates.next().is_some() {
        return Err("ambiguous_source");
    }
    Ok(v.to_owned())
}

struct Form<'a> {
    cli: Cli,
    sources: &'a Fields,
    values: &'a Fields,
    initial: Option<Observation>,
    submitted: bool,
}
impl Executor for Form<'_> {
    fn lease_started(&self) -> Option<Instant> {
        self.cli.lease_started()
    }
    fn carry_poll(&mut self, turn: u32) -> bool {
        self.cli.carry_poll(turn)
    }
    fn capabilities(&self) -> Capabilities {
        self.cli.capabilities()
    }
    fn binding(&self) -> Option<blake3::Hash> {
        self.cli.binding()
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        self.observe_checked(turn, false, &|| Ok(()))
    }
    fn observe_checked(
        &mut self,
        turn: u32,
        receipt: bool,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Observation> {
        check()?;
        let obs = match self.initial.take() {
            Some(obs) if obs.turn == turn && !receipt => obs,
            _ => self.cli.observe_checked(turn, receipt, check)?,
        };
        if !self.submitted {
            for (name, prefix) in self.sources {
                if self.values.get(name) != Some(&digits(&obs, prefix)?) {
                    return Err("source_changed");
                }
            }
        }
        Ok(obs)
    }
    fn dispatch(&mut self, t: u32, a: &Action) -> Result<()> {
        self.dispatch_checked(t, a, &|| Ok(()))
    }
    fn dispatch_checked(
        &mut self,
        t: u32,
        a: &Action,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        if self.submitted {
            return Err("already_submitted");
        }
        self.submitted = matches!(a, Action::Invoke { .. });
        self.cli.dispatch_checked(t, a, check)
    }
    fn handoff(&mut self) {
        self.cli.handoff()
    }
}

impl Profile {
    fn run(&self, target: Target, mut call: Call, cancel: &dyn Fn() -> bool) -> Result<Value> {
        if self.goal_only {
            if !call.values.is_empty() || !self.digits_from.is_empty() {
                return Err("invalid_task_bindings");
            }
            call.values = skill::catalog::bind_goal(&call.goal, &self.allow, &self.field_aliases)?;
            // Only after parsing the entire instruction can we discard surface
            // wording. The same ordered bindings support deterministic replay.
            let fields = call
                .values
                .iter()
                .map(|(k, v)| format!("{}={}", json!(k), json!(v)))
                .collect::<Vec<_>>();
            call.goal = format!(
                "{}, then click {}",
                fields.join(", "),
                json!(self.allow.invoke[0])
            );
        }
        if !self.skills.is_absolute()
            || self.allow.click_rect.is_some()
            || self.allow.invoke.len() != 1
            || self
                .allow
                .set_text
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != self.allow.set_text.len()
            || self.digits_from.values().any(|s| s.trim().is_empty())
            || call.goal.trim().is_empty()
            || call.goal.len() > 4096
            || call.values.len() + self.digits_from.len() != self.allow.set_text.len()
            || self
                .allow
                .set_text
                .iter()
                .any(|k| call.values.contains_key(k) == self.digits_from.contains_key(k))
            || self
                .digits_from
                .keys()
                .any(|k| !self.allow.set_text.contains(k))
        {
            return Err("invalid_task_bindings");
        }
        if cancel() {
            return Err("cancelled");
        }
        let memory = self
            .memory
            .as_deref()
            .map(|dir| {
                if !dir.is_absolute() {
                    return Err("invalid_memory_dir");
                }
                memory::Memory::open(dir)
            })
            .transpose()?;
        let mut cli = Cli::open(target, true, false)?;
        let initial = cli.observe_checked(1, false, &|| {
            if cancel() { Err("cancelled") } else { Ok(()) }
        })?;
        // This entry point grants exactly one form and one terminal button.
        // Catch stale mappings before a model can partially fill another field.
        for (names, op) in [
            (&self.allow.set_text, "set_text"),
            (&self.allow.invoke, "invoke"),
        ] {
            for name in names {
                let mut matches = initial
                    .controls
                    .iter()
                    .filter(|c| c.name == *name && c.actions.iter().any(|a| a == op));
                let c = matches.next().ok_or("missing_form_control")?;
                if matches.next().is_some() {
                    return Err("ambiguous_form_control");
                }
                if op == "set_text" && !c.enabled {
                    return Err("action_unavailable");
                }
            }
        }
        for (name, prefix) in &self.digits_from {
            call.values.insert(name.clone(), digits(&initial, prefix)?);
        }
        let task = Task {
            goal: format!(
                "{}\nSet fields exactly as specified in {} then invoke {}.",
                call.goal,
                json!(call.values),
                json!(self.allow.invoke[0])
            ),
            allow: self.allow.clone(),
            expect: self.expect.clone(),
        };
        let session = memory
            .as_ref()
            .map(|db| db.begin(&task, cli.capabilities().scope, Some(&call.values), None))
            .transpose()?;
        let mut form = Form {
            cli,
            sources: &self.digits_from,
            values: &call.values,
            initial: Some(initial),
            submitted: false,
        };
        let options = skill::catalog::Options {
            anchor: Some(self.anchor.clone()),
            request_id: Some(self.request_id.clone()),
            ..Default::default()
        };
        let mut compiled = false;
        let mut report = skill::catalog::execute(
            &self.skills,
            &task,
            call.values.clone(),
            options,
            || {
                if matches!(call.mode, Mode::Replay) {
                    return Err("skill_not_found");
                }
                if self.goal_only && self.model.is_none() {
                    compiled = true;
                    let actions = self
                        .allow
                        .set_text
                        .iter()
                        .map(|name| Action::SetText {
                            name: name.clone(),
                            value: call.values[name].clone(),
                        })
                        .chain(std::iter::once(Action::Invoke {
                            name: self.allow.invoke[0].clone(),
                        }))
                        .collect();
                    return Ok(Provider::Replay { actions });
                }
                match serde_json::from_value(self.model.clone().ok_or("model_required")?)
                    .map_err(|_| "invalid_model")?
                {
                    p @ (Provider::Adaptive { .. }
                    | Provider::Discover { .. }
                    | Provider::Openai { .. }
                    | Provider::StreamForm { .. }) => Ok(match &session {
                        Some(session) => session.attach(p),
                        None => p,
                    }),
                    _ => Err("unsupported_model"),
                }
            },
            &mut form,
            cancel,
        )?;
        if report["ok"] == true {
            if !form.submitted {
                return Err("unexpected_form_receipt");
            }
            report["verified"] = json!(self.expect);
        }
        if compiled {
            report["planner"] = json!("bound_fields");
        }
        if compiled || report["skill_mode"] == "replay" {
            report["requests"] = json!(0);
            report["fast_requests"] = json!(0);
            report["reviews"] = json!(0);
        }
        if let (Some(db), Some(session)) = (memory, session) {
            db.record(&session, &mut report);
        }
        Ok(report)
    }
    fn tool(&self) -> Value {
        if self.goal_only {
            return json!({"name":"desktop_run_task","description":format!(
                "Only on explicit submission. Pass the exact original user text in goal, without translation or rewriting. Fields: {}. Aliases: {}. Button: {}. Never retry.",
                json!(self.allow.set_text), json!(self.field_aliases), json!(self.allow.invoke)),
                "inputSchema":{"type":"object","additionalProperties":false,"required":["goal"],
                    "properties":{"goal":{"type":"string","minLength":1,"maxLength":4096}}}});
        }
        let fields = self
            .allow
            .set_text
            .iter()
            .filter(|s| !self.digits_from.contains_key(*s))
            .collect::<Vec<_>>();
        // Make required fields visible to clients that use only the JSON schema.
        // Screen-derived values remain outside the caller's authority.
        let mut properties = serde_json::Map::new();
        for field in &fields {
            properties.insert((*field).clone(), json!({"type":"string","minLength":1}));
        }
        let required = if fields.is_empty() {
            vec!["goal"]
        } else {
            vec!["goal", "values"]
        };
        json!({"name":"desktop_run_task","description":format!(
            "Call once to fill the authorized form and verify the receipt. Copy the user's original goal verbatim. Required values keys: {}. Read automatically from screen: {}. Final button: {}. Never retry.",json!(fields),json!(self.digits_from),json!(self.allow.invoke)),
            "inputSchema":{"type":"object","required":required,"additionalProperties":false,
            "properties":{"goal":{"type":"string","minLength":1},"mode":{"type":"string","enum":["auto","replay"]},
            "values":{"type":"object","properties":properties,"required":fields,"additionalProperties":false}}}})
    }
}

fn respond(
    p: &Profile,
    target: &mut Option<Target>,
    req: &Value,
    cancel: &dyn Fn() -> bool,
) -> Option<Value> {
    let id = req.get("id")?;
    if req["jsonrpc"] != "2.0" || !(id.is_string() || id.is_number()) {
        return None;
    }
    let result = match req["method"].as_str()? {
        "initialize" => json!({"protocolVersion":match req["params"]["protocolVersion"].as_str(){
            Some(v@("2024-11-05"|"2025-03-26"|"2025-06-18"|"2025-11-25"))=>v,_=>"2025-06-18"},
            "instructions":"Use the fully qualified tool mcp__desktop_pilot__desktop_run_task on server desktop_pilot once for the authorized form. Pass the user's goal unchanged. Omit values for fields inferred from labels. No files, shell commands, resources or separate connection steps are needed. Report the verified receipt or error without retrying.",
            "capabilities":{"tools":{}},"serverInfo":{"name":"desktop-pilot-planner","version":env!("CARGO_PKG_VERSION")}}),
        "ping" => json!({}),
        "tools/list" => json!({"tools":[p.tool()]}),
        "tools/call" if req["params"]["name"] == "desktop_run_task" => {
            let start = Instant::now();
            let mut report = serde_json::from_value(req["params"]["arguments"].clone())
                .map_err(|_| "invalid_arguments")
                .and_then(|call| p.run(target.take().ok_or("task_consumed")?, call, cancel))
                .unwrap_or_else(|e| json!({"ok":false,"error":e}));
            report["total_ms"] = json!(start.elapsed().as_millis());
            json!({"isError":report["ok"]!=true,"structuredContent":report,"content":[{"type":"text","text":report.to_string()}]})
        }
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unknown method or tool"}}),
            );
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

pub fn serve(mode: &str) -> Result<bool> {
    let args = std::env::args().skip(2).collect::<Vec<_>>();
    let [path, write, auth] = args.as_slice() else {
        return Err("invalid_planner_arguments");
    };
    if write != "--write" || !std::path::Path::new(path).is_absolute() {
        return Err("invalid_planner_arguments");
    }
    let mut profile: Profile = config(path)?;
    if mode == "--goal-stdin" {
        profile.goal_only = true;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Release))
        .map_err(|_| "signal_handler")?;
    let mut input = std::io::stdin().lock();
    let mut login = String::new();
    input
        .by_ref()
        .take(16385)
        .read_line(&mut login)
        .map_err(|_| "invalid_login")?;
    if login.len() > 16384 || !login.ends_with('\n') {
        return Err("invalid_login");
    }
    login.pop();
    if login.ends_with('\r') {
        login.pop();
    }
    let target = match auth.as_str() {
        "--password-stdin" => Target::Password(login),
        "--invite-stdin" => Target::Invite(login),
        _ => return Err("invalid_auth"),
    };
    if mode != "--task-mcp" {
        // Parse the entire input before opening the target. A second JSON
        // document must not cause even the first task to be dispatched.
        let mut body = Vec::new();
        input
            .take(65537)
            .read_to_end(&mut body)
            .map_err(|_| "input_failed")?;
        if body.len() > 65536 {
            return Err("request_too_large");
        }
        let call: Call = serde_json::from_slice(&body).map_err(|_| "invalid_arguments")?;
        let start = Instant::now();
        let mut report = profile
            .run(target, call, &|| stop.load(Ordering::Acquire))
            .unwrap_or_else(|e| json!({"ok":false,"error":e}));
        report["total_ms"] = json!(start.elapsed().as_millis());
        writeln!(std::io::stdout().lock(), "{report}").map_err(|_| "output_failed")?;
        return Ok(report["ok"] == true);
    }
    drop(input);
    let mut target = Some(target);
    // Keep reading cancellation notifications while model or UI calls block.
    // Only the main thread can consume the one-shot execution capability.
    let (tx, rx) = std::sync::mpsc::sync_channel(32);
    std::thread::spawn(move || {
        if let Err(e) = read_requests(&tx) {
            let _ = tx.send(Err(e));
        }
    });
    use std::sync::mpsc::RecvTimeoutError;
    while !stop.load(Ordering::Acquire) {
        let (req, cancelled) = match rx.recv_timeout(std::time::Duration::from_millis(25)) {
            Ok(msg) => msg?,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if let Some(reply) = respond(&profile, &mut target, &req, &|| {
            stop.load(Ordering::Acquire) || cancelled.load(Ordering::Acquire)
        }) {
            writeln!(std::io::stdout().lock(), "{reply}").map_err(|_| "output_failed")?;
        }
    }
    Ok(true)
}

type Incoming = Result<(Value, Arc<AtomicBool>)>;

fn read_requests(tx: &std::sync::mpsc::SyncSender<Incoming>) -> Result<()> {
    let mut input = std::io::stdin().lock();
    let mut pending = Vec::<(Value, std::sync::Weak<AtomicBool>)>::new();
    loop {
        let mut line = String::new();
        if input
            .by_ref()
            .take(65537)
            .read_line(&mut line)
            .map_err(|_| "input_failed")?
            == 0
        {
            return Ok(());
        }
        if line.len() > 65536 {
            return Err("request_too_large");
        }
        let req: Value = serde_json::from_str(&line).map_err(|_| "invalid_request")?;
        pending.retain(|(_, weak)| weak.strong_count() > 0);
        if req["jsonrpc"] == "2.0"
            && req["method"] == "notifications/cancelled"
            && req.get("id").is_none()
        {
            for (id, weak) in &pending {
                if id == &req["params"]["requestId"]
                    && let Some(flag) = weak.upgrade()
                {
                    flag.store(true, Ordering::Release);
                }
            }
            continue;
        }
        let flag = Arc::new(AtomicBool::new(false));
        if req["method"] == "tools/call"
            && let Some(id) = req.get("id")
        {
            pending.push((id.clone(), Arc::downgrade(&flag)));
        }
        if tx.send(Ok((req, flag))).is_err() {
            return Ok(());
        }
    }
}
