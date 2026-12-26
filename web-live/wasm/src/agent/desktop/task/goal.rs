//! Goal-only entry point. Only the original goal goes to the loopback model.
//! Model output is a proposal, never a wire event, permission or receipt.
mod page;

// Transient text is untrusted. Report only coarse evidence, never raw text or success.
pub(in crate::agent::desktop) fn event_signal(w: u32, h: u32, rgba: &[u8]) -> Result<&'static str> {
    let scan = hybrid::ocr::Scan::notification(w, h, rgba)?;
    let lines = scan.lines().collect::<Vec<_>>();
    let failed = lines.iter().any(|s| {
        let line = s.to_lowercase();
        [
            "失败",
            "错误",
            "未通过",
            "拒绝",
            "error",
            "failed",
            "denied",
            "tryagain",
        ]
        .iter()
        .any(|k| line.contains(k))
    });
    Ok(match page::classify(lines.iter().cloned()) {
        page::State::HumanVerification => "human_verification",
        page::State::Failed => "possible_error",
        _ if failed => "possible_error",
        _ if !lines.is_empty() => "text_visible",
        _ => "no_text",
    })
}

use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    goal: String,
    request_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    app: String,
    page: Option<String>,
    steps: Vec<Step>,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    Open,
    Click { label: String },
    Fill { label: String, value: String },
    Expect { label: String },
    Pause,
}

fn named_app(goal: &str, app: &str) -> bool {
    let text = goal.to_lowercase();
    match app {
        "notepad" => text.contains("记事本") || text.contains("notepad"),
        "calculator" => text.contains("计算器") || text.contains("calculator"),
        "explorer" => text.contains("资源管理器") || text.contains("explorer"),
        "terminal" => text.contains("终端") || text.contains("terminal"),
        "textedit" => text.contains("文本编辑") || text.contains("textedit"),
        _ => known(app) && text.contains(app),
    }
}

impl Proposal {
    fn parse(raw: &str, goal: &str) -> Result<Self> {
        let p: Self = serde_json::from_str(raw).map_err(|_| "invalid_plan")?;
        if p.steps.is_empty() || p.steps.len() > 12 {
            return Err("invalid_plan");
        }
        if p.app != "browser" && !named_app(goal, &p.app) {
            return Err("unsupported_goal");
        }
        let lower = goal.to_lowercase();
        let denied = |label: &str| {
            let name = label.to_lowercase();
            lower.match_indices(&name).any(|(i, _)| {
                let prefix = lower[..i]
                    .rsplit(['，', '。', ',', '.', '！', '!', '；', ';', '、'])
                    .next()
                    .unwrap_or_default();
                [
                    "不要",
                    "别",
                    "不许",
                    "禁止",
                    "无需",
                    "不得",
                    "不用",
                    "不提交",
                    "do not",
                    "never",
                    "don't",
                    "without",
                ]
                .iter()
                .any(|word| prefix.contains(word))
            })
        };
        let mut clicked = Vec::new();
        let mut filled = Vec::new();
        let literal = |s: &str| valid_target(s) && goal.contains(s);
        if p.page
            .as_deref()
            .is_some_and(|page| p.app != "browser" || !literal(page))
        {
            return Err("invalid_page");
        }
        if p.app == "browser"
            && p.page.is_none()
            && ["打开", "访问", "前往", "navigate to", "go to", "open "]
                .iter()
                .any(|v| lower.starts_with(v))
            && !matches!(p.steps.first(), Some(Step::Pause))
        {
            return Err("page_required");
        }
        for (i, step) in p.steps.iter().enumerate() {
            let next = p.steps.get(i + 1);
            match step {
                Step::Open
                    if i == 0
                        && p.app != "browser"
                        && ["打开", "启动", "运行", "open", "launch", "start"]
                            .iter()
                            .any(|k| lower.contains(k) && !denied(k)) => {}
                Step::Click { label }
                    if literal(label)
                        && !denied(label)
                        && matches!(next, Some(Step::Expect { .. } | Step::Fill { .. }))
                        && !clicked.contains(&label) =>
                {
                    clicked.push(label);
                }
                Step::Fill { label, value }
                    if p.app == "browser"
                        && literal(label)
                        && !denied(label)
                        && ![
                            "密码",
                            "验证码",
                            "password",
                            "passcode",
                            "verification code",
                            "otp",
                        ]
                        .iter()
                        .any(|w| label.to_lowercase().contains(w))
                        && !label.contains(value)
                        && valid(value)
                        && goal.contains(value)
                        && value.chars().count() <= 256
                        && !filled.contains(&label) =>
                {
                    filled.push(label);
                }
                Step::Expect { label } if literal(label) => (),
                Step::Pause if next.is_none() => (),
                _ => return Err("unverified_plan"),
            }
        }
        if !matches!(p.steps.first(), Some(Step::Pause))
            && filled.is_empty()
            && ["填写", "填入", "输入到", "填成", "fill in", "type into"]
                .iter()
                .any(|k| lower.contains(k) && !denied(k))
        {
            return Err("missing_fill");
        }
        if ["等待我", "等我", "等用户", "wait for me", "wait for my"]
            .iter()
            .any(|s| lower.contains(s))
            && !matches!(p.steps.last(), Some(Step::Pause))
        {
            return Err("pause_required");
        }
        Ok(p)
    }
}

// Only full foreground browser plans can use window-relative web controls.
// A named but unusable target must never silently become a pixel click.
pub(super) fn web_target<'a>(s: &'a Value, label: &str, op: &str) -> Result<Option<&'a str>> {
    if rows(s)
        .iter()
        .any(|r| r["web"] == true && r["partial"] == true)
    {
        return Err("incomplete_controls");
    }
    let mut matches = rows(s).iter().filter(|r| {
        r["web"] == true && r["name"].as_str().is_some_and(|n| n.trim() == label.trim())
    });
    let Some(row) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err("text_not_unique_or_missing");
    }
    if row["enabled"] != true
        || row["actions"]
            .as_array()
            .is_none_or(|a| !a.iter().any(|v| v == op))
    {
        return Err("invalid_control");
    }
    row["id"].as_str().map(Some).ok_or("invalid_control")
}

struct Execution<'a> {
    page: page::Page,
    desktop: &'a mut Desktop,
    marker: std::fs::File,
    start: Instant,
    actions: Vec<&'static str>,
    observations: usize,
    step: usize,
    uncertain: bool,
}
impl Execution<'_> {
    fn budget(&self) -> Result<()> {
        if self.start.elapsed() > Duration::from_secs(110) {
            Err("goal_timeout")
        } else {
            Ok(())
        }
    }
    fn look(&mut self) -> Result<Value> {
        self.budget()?;
        self.observations += 1;
        let s = self.desktop.command(json!({"op":"look"}));
        check(&s)?;
        Ok(s)
    }
    fn send(&mut self, shot: &mut Value, kind: &'static str, mut q: Value) -> Result<()> {
        self.budget()?;
        check(shot)?;
        writeln!(self.marker, "intent {} {kind}", self.step)
            .and_then(|_| self.marker.sync_data())
            .map_err(|_| "request_store_error")?;
        q["view"] = shot["view"].clone();
        *shot = self.desktop.command(q);
        if shot["dispatched"] == true {
            self.actions.push(kind)
        } else if shot["dispatched"] != false || shot["outcome_unknown"] == true {
            self.uncertain = true;
            return Err("outcome_unknown");
        }
        if shot["ok"] != true || shot["dispatched"] != true {
            return Err(match shot["error"].as_str() {
                Some("field_not_empty") => "field_not_empty",
                Some("field_not_found") => "field_not_found",
                Some("field_not_editable") => "field_not_editable",
                Some("focus_denied") => "focus_denied",
                Some("ambiguous_window") => "ambiguous_window",
                Some("window_not_found") => "window_not_found",
                Some("text_not_unique_or_missing") => "text_not_unique_or_missing",
                Some("browser_fill_unavailable") => "browser_fill_unavailable",
                Some("target_changed" | "screen_changed" | "focus_changed") => "target_changed",
                _ => "dispatch_rejected",
            });
        }
        check(shot)
    }
    fn wait_for(
        &mut self,
        s: &mut Value,
        label: &str,
        region: Option<[u32; 4]>,
        validate: &impl Fn(&Value) -> Result<()>,
    ) -> Result<()> {
        for attempt in 0..=6 {
            match self.page.guard() {
                Err("form_pending" | "send_unconfirmed" | "signing_in") if attempt < 6 => (),
                Err(e) => return Err(e),
                Ok(()) if self.page.visible(s, label, region)? => return Ok(()),
                Ok(()) if attempt >= 3 => return Err("receipt_missing"),
                Ok(()) => (),
            }
            std::thread::sleep(Duration::from_millis(250));
            *s = self.look()?;
            validate(s)?;
            self.page.observe(s, region)?;
        }
        Err("receipt_missing")
    }
    fn run(&mut self, p: &Proposal) -> Result<bool> {
        if matches!(p.steps.first(), Some(Step::Pause)) {
            return Ok(false);
        }
        let mut s = self.look()?;
        let browser = p.app == "browser";
        let foreground = |s: &Value| {
            s["foreground_app"] == p.app || (browser && s["foreground_app"] == "safari")
        };
        let open = matches!(p.steps.first(), Some(Step::Open));
        if !foreground(&s) {
            if !browser && !open {
                return Err("wrong_foreground");
            }
            let op = if browser { "focus_window" } else { "open_app" };
            self.send(&mut s, op, json!({"op":"act","action":op,"app":p.app}))?;
            if !foreground(&s) {
                return Err("wrong_foreground");
            }
        }
        let mut scope = hybrid::Hybrid::default();
        scope.browser = browser;
        scope.bind_browser(&s)?;
        let validate = |s: &Value| -> Result<()> {
            check(s)?;
            if !foreground(&s) {
                return Err("wrong_foreground");
            }
            scope.check_scope(s)
        };
        self.page.observe(&s, scope.region)?;
        self.page.guard()?;
        if let Some(page) = &p.page
            && !self.page.visible(&s, page, scope.region)?
        {
            return Err("page_not_confirmed");
        }
        for (i, step) in p.steps.iter().enumerate() {
            self.step = i + 1;
            self.budget()?;
            validate(&s)?;
            match step {
                Step::Pause => return Ok(false),
                Step::Open => (),
                Step::Expect { label } => {
                    self.wait_for(&mut s, label, scope.region, &validate)?;
                }
                Step::Fill { label, value } => {
                    let native = web_target(&s, label, "set_text")?.map(str::to_owned);
                    if native.is_none() && s["browser_fill"] != true {
                        return Err("browser_fill_unavailable");
                    }
                    if let Some(Step::Expect { label: after }) = p.steps.get(i + 1)
                        && self.page.visible(&s, after, scope.region)?
                    {
                        return Err("unexpected_receipt");
                    }
                    if let Some(id) = native {
                        // Both web hosts acknowledge set_text only after reading
                        // the exact value back from the same empty editor.
                        self.send(
                            &mut s,
                            "set_text",
                            json!({"op":"act","action":"set_text","id":id,"value":value}),
                        )?;
                    } else {
                        self.send(
                            &mut s,
                            "fill_field",
                            json!({"op":"fill_field","label":label,"value":value}),
                        )?;
                        if s["verified"] != true {
                            return Err("field_unverified");
                        }
                    }
                    validate(&s)?;
                    self.page.observe(&s, scope.region)?;
                    self.page.guard()?;
                }
                Step::Click { label } => {
                    let Some(Step::Expect { label: after } | Step::Fill { label: after, .. }) =
                        p.steps.get(i + 1)
                    else {
                        return Err("unverified_plan");
                    };
                    if self.page.visible(&s, after, scope.region)? {
                        if matches!(p.steps[i + 1], Step::Fill { .. }) {
                            continue;
                        }
                        return Err("unexpected_receipt");
                    }
                    let q = if let Some(rect) = scope.region {
                        if let Some(id) = web_target(&s, label, "invoke")? {
                            json!({"op":"act","action":"invoke","id":id})
                        } else {
                            let [x, y] = self.page.point(&s, label, rect)?;
                            json!({"op":"act","action":"click","x":x,"y":y})
                        }
                    } else {
                        let mut items = rows(&s).iter().filter(|r| {
                            r["name"] == *label
                                && r["enabled"] == true
                                && r["actions"]
                                    .as_array()
                                    .is_some_and(|a| a.contains(&json!("invoke")))
                        });
                        let row = items.next().ok_or("text_not_unique_or_missing")?;
                        if items.next().is_some() {
                            return Err("text_not_unique_or_missing");
                        }
                        json!({"op":"act","action":"invoke","id":row["id"]})
                    };
                    self.send(&mut s, "click", q)?;
                    validate(&s)?;
                    self.page.observe(&s, scope.region)?;
                    self.wait_for(&mut s, after, scope.region, &validate)?;
                }
            }
        }
        Ok(true)
    }
}

fn observation_region(s: &Value, requested: Option<&Value>) -> Result<[u32; 4]> {
    let mut scope = hybrid::Hybrid::default();
    if let Some(value) = requested {
        let rect @ [x, y, w, h]: [u32; 4] =
            serde_json::from_value(value.clone()).map_err(|_| "invalid_click_region")?;
        if w == 0
            || h == 0
            || x.checked_add(w)
                .is_none_or(|r| u64::from(r) > s["width"].as_u64().unwrap_or(0))
            || y.checked_add(h)
                .is_none_or(|b| u64::from(b) > s["height"].as_u64().unwrap_or(0))
        {
            return Err("invalid_click_region");
        }
        scope.region = Some(rect);
    }
    if s["foreground_app"].is_null() {
        if s["writable"] == false && s["browser_region"].is_null() {
            return scope.region.ok_or("browser_region_unavailable");
        }
        return Err("browser_region_unavailable");
    }
    scope.browser = true;
    scope.bind_browser(s)?;
    scope.region.ok_or("browser_region_unavailable")
}

pub(in crate::agent::desktop) fn inspect(s: &mut Value, requested: Option<&Value>) {
    let result = (|| {
        if s["reconnected"] == true {
            return Err("observation_lost");
        }
        let region = observation_region(s, requested)?;
        page::Page::inspect(s, region)
    })();
    match result {
        Ok(Value::Object(fields)) => s.as_object_mut().unwrap().extend(fields),
        Err(e) => {
            s["ok"] = json!(false);
            s["error"] = json!(e);
            if e == "browser_region_unavailable" {
                s["page_next"] = json!(
                    "Check the current view. For a read-only session without browser metadata, supply the verified browser region in pixels [x,y,width,height]."
                );
            }
        }
        _ => unreachable!(),
    }
}

fn reject(error: &str) -> Value {
    json!({"ok":false,"verified":false,"error":error,"dispatched":false,"next":"Stop. Check the request and current page. Never switch to raw input."})
}

pub fn run(desktop: &mut Desktop, args: Value) -> Value {
    if !desktop.write_enabled() {
        return reject("read_only");
    }
    let Ok(Request { goal, request_id }) = serde_json::from_value(args) else {
        return reject("invalid_goal");
    };
    if !valid(&goal) {
        return reject("invalid_goal");
    }
    let id = match request_id {
        Some(i)
            if (8..=128).contains(&i.len())
                && i.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') =>
        {
            i
        }
        Some(_) => return reject("invalid_request_id"),
        None => {
            use sha2::{Digest, Sha256};
            let mut digest = Sha256::new();
            digest.update(desktop.goal_nonce);
            digest.update(goal.trim().as_bytes());
            format!("goal-{:x}", digest.finalize())
        }
    };
    let Ok(path) = request_path(&id) else {
        return reject("request_store_error");
    };
    let marker = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
    {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return json!({"ok":false,"verified":false,"error":"duplicate_request","request_id":id,"next":"No replay. Inspect the previous result."});
        }
        Err(_) => return reject("request_store_error"),
    };
    if std::fs::File::open(path.parent().unwrap())
        .and_then(|d| d.sync_all())
        .is_err()
    {
        return reject("request_store_error");
    }
    let mut job = Execution {
        page: page::Page::default(),
        desktop,
        marker,
        start: Instant::now(),
        actions: vec![],
        observations: 0,
        step: 0,
        uncertain: false,
    };
    let mut requests = 0;
    let result = (|| {
        let mut error = "invalid_plan";
        for _ in 0..2 {
            requests += 1;
            let raw = pilot_agent::model::desktop_plan(
                &goal,
                if requests == 1 { None } else { Some(error) },
            )?;
            match Proposal::parse(&raw, &goal) {
                Ok(p) => return job.run(&p),
                Err(e) => error = e,
            }
        }
        Err(error)
    })();
    let mut r = json!({"request_id":id,"requests":requests,"ok":result==Ok(true),"verified":result==Ok(true),"actions":job.actions,"step":job.step,"observations":job.observations,"total_ms":job.start.elapsed().as_millis()});
    if !job.page.history.is_empty() {
        r.as_object_mut()
            .unwrap()
            .extend(job.page.summary().as_object().unwrap().clone());
    }
    if job.uncertain {
        r["outcome_unknown"] = json!(true)
    } else {
        r["dispatched"] = json!(!job.actions.is_empty())
    }
    match result {
        Ok(true) => r["status"] = json!("verified"),
        Ok(false) => {
            r["status"] = json!("needs_user");
            r["reason"] = json!(if job.actions.is_empty() {
                "clarify_goal_or_target"
            } else {
                "waiting_for_user"
            });
            r["next"] = json!(
                "Pause. Ask for missing details or user input. Do not repeat completed actions or submit."
            )
        }
        Err(e @ ("human_verification" | "resend_countdown" | "code_sent")) => {
            r["status"] = json!("needs_user");
            r["reason"] = json!(e);
            r["next"] = r["page_next"].clone();
        }
        Err(e) => {
            r["status"] = json!("stopped");
            r["error"] = json!(e);
            r["next"] = json!(
                "Stop. Inspect the current state. Do not replay or fall back to coordinates or raw typing."
            )
        }
    }
    r
}

pub fn standalone(login: &Path, via: Option<&str>, args: Value) -> io::Result<Value> {
    let bytes = private(login)?;
    let mut data = bytes.as_slice();
    let mut desktop = Desktop::login_via(&mut data, true, via)?;
    if !data.is_empty() {
        return Err(io::Error::other("expected one login line"));
    }
    let result = run(&mut desktop, args);
    desktop.command(json!({"op":"handoff"}));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_web_controls_require_a_unique_enabled_exact_match() {
        let mut s = json!({"controls":[{"web":true,"id":"c0","name":" Email ","actions":["set_text"],"enabled":true},
            {"web":false,"id":"c1","name":"Email","actions":["invoke"],"enabled":true}]});
        assert_eq!(web_target(&s, "Email", "set_text"), Ok(Some("c0")));
        assert_eq!(web_target(&s, "Mail", "set_text"), Ok(None));
        s["controls"][0]["partial"] = json!(true);
        assert_eq!(
            web_target(&s, "Email", "set_text"),
            Err("incomplete_controls")
        );
        assert_eq!(
            web_target(&s, "Mail", "set_text"),
            Err("incomplete_controls")
        );
        s["controls"][0]["partial"] = json!(false);
        assert_eq!(web_target(&s, "Email", "invoke"), Err("invalid_control"));
        s["controls"][0]["enabled"] = json!(false);
        assert_eq!(web_target(&s, "Email", "set_text"), Err("invalid_control"));
        s["controls"][1]["web"] = json!(true);
        assert_eq!(
            web_target(&s, "Email", "invoke"),
            Err("text_not_unique_or_missing")
        );
    }
    #[test]
    fn read_only_page_requires_explicit_bounds_without_metadata() {
        let mut s = json!({"width":900,"height":700,"writable":false});
        let region = json!([5, 10, 800, 600]);
        assert_eq!(
            observation_region(&s, None),
            Err("browser_region_unavailable")
        );
        assert_eq!(observation_region(&s, Some(&region)), Ok([5, 10, 800, 600]));
        assert!(observation_region(&s, Some(&json!([0, 0, 901, 500]))).is_err());
        s["foreground_app"] = json!("notepad");
        assert_eq!(
            observation_region(&s, Some(&region)),
            Err("browser_not_foreground")
        );
        s["foreground_app"] = json!("browser");
        s["browser_region"] = json!([7, 20, 890, 620]);
        assert_eq!(observation_region(&s, Some(&region)), Ok([7, 20, 798, 590]));
    }
    fn parse(steps: Value, goal: &str) -> bool {
        Proposal::parse(&json!({"app":"browser","steps":steps}).to_string(), goal).is_ok()
    }
    #[test]
    fn reject_invented_or_unverifiable_steps() {
        let goal = "点击资料，在城市填写上海，等待我提供验证码，不要提交";
        let field = json!({"op":"fill","label":"城市","value":"上海"});
        let pause = json!({"op":"pause"});
        assert!(parse(
            json!([{"op":"click","label":"资料"},field,pause]),
            goal
        ));
        assert!(!parse(json!([field]), goal));
        assert!(!parse(
            json!([{"op":"fill","label":"城市","value":"城市"},pause]),
            goal
        ));
        assert!(!parse(json!([field]), "打开示例站点，城市填写上海"));
        assert!(!parse(json!([field, field, pause]), goal));
        assert!(!parse(
            json!([{"op":"click","label":"提交"},field,pause]),
            goal
        ));
        assert!(!parse(
            json!([{"op":"click","label":"资料","x":2},field,pause]),
            goal
        ));
        assert!(!parse(
            json!([{"op":"fill","label":"城市","value":"北京"},pause]),
            goal
        ));
        assert!(!parse(
            json!([{"op":"fill","label":"验证码","value":"上海"},pause]),
            goal
        ));
        assert!(!parse(json!([{"op":"click","label":"资料"},pause]), goal));
        assert!(!parse(json!([{"op":"type_text","text":"上海"}]), goal));
    }
    #[test]
    fn require_named_app() {
        let p = r#"{"app":"notepad","steps":[{"op":"open"}]}"#;
        assert!(Proposal::parse(p, "打开记事本").is_ok());
        assert!(Proposal::parse(p, "不要打开记事本").is_err());
        assert!(Proposal::parse(p, "打开计算器").is_err());
    }
}
