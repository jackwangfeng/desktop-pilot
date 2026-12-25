mod task_mcp;
use pilot_agent::{
    cli::{Cli, Target},
    model::Provider,
    *,
};
use std::{
    io::{BufRead, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const USAGE: &str = "pilot-agent --capabilities\npilot-agent (--task-stdin | --goal-stdin | --task-mcp) PROFILE --write (--password-stdin | --invite-stdin)\npilot-agent --inspect-window XID\npilot-agent --skills DIR --request-status ID\npilot-agent --memory DIR < COMMAND.json\npilot-agent --memory DIR [--memory-title LABEL] TASK.json ...\npilot-agent --assist [--write] < REQUEST.json\npilot-agent TASK.json MODEL.json --skills DIR VALUES.json [--auto-transfer [--field-aliases FILE] | --transfer-form SOURCE.json MAP.json] [--anchor ROLE NAME | --visual-anchor X Y] [--request-id ID [--recover-fields]] [--repair] [--resume ALIASES.json] [--background] [--write] [--images] TARGET\npilot-agent TASK.json MODEL.json --auto-skill FILE ROLE ANCHOR VALUES.json [--write] TARGET\npilot-agent TASK.json --skill FILE VALUES.json [--write] TARGET\npilot-agent TASK.json MODEL.json [--learn FILE ROLE ANCHOR] [--write] [--images] (--window XID | --target-key HEX --auto-window XID | --target-key HEX --web-window XID | --desktop [KEY] | --socket PATH | --invite-stdin | --password-stdin)";
fn config<T: serde::de::DeserializeOwned>(path: &str) -> Result<T> {
    let raw = std::fs::read(path).map_err(|_| "config_unavailable")?;
    serde_json::from_slice(&raw).map_err(|_| "invalid_config")
}
fn execute() -> Result<serde_json::Value> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if let [flag, id] = args.as_slice()
        && flag == "--inspect-window"
    {
        return Cli::inspect(id.parse().map_err(|_| "invalid_target")?);
    }
    if let [skills, dir, flag, id] = args.as_slice()
        && skills == "--skills"
        && flag == "--request-status"
    {
        return skill::catalog::request_status(std::path::Path::new(dir), id);
    }
    if let [flag, tail @ ..] = args.as_slice()
        && flag == "--assist"
    {
        let write = match tail {
            [] => false,
            [w] if w == "--write" => true,
            _ => return Err("invalid_arguments"),
        };
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .take(16384)
            .read_line(&mut line)
            .map_err(|_| "invalid_command")?;
        return assistant::execute(
            serde_json::from_str(&line).map_err(|_| "invalid_command")?,
            write,
        );
    }
    let (memory, args) = match args.as_slice() {
        [flag, dir, rest @ ..] if flag == "--memory" && !dir.starts_with("--") => {
            let store = memory::Memory::open(std::path::Path::new(dir))?;
            if rest.is_empty() {
                let mut bytes = Vec::new();
                std::io::stdin()
                    .take(65537)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "invalid_command")?;
                if bytes.len() > 65536 {
                    return Err("invalid_command");
                }
                return store
                    .command(serde_json::from_slice(&bytes).map_err(|_| "invalid_command")?);
            }
            (Some(store), rest)
        }
        _ => (None, args.as_slice()),
    };
    let (title, args) = match args {
        [flag, title, rest @ ..] if flag == "--memory-title" && memory.is_some() => {
            (Some(title.as_str()), rest)
        }
        _ => (None, args),
    };
    let [task, model, mut_tail @ ..] = args else {
        return Err("invalid_arguments");
    };
    let task: Task = config(task)?;
    let mut catalog = None;
    let mut options = skill::catalog::Options::default();
    let mut learning = None;
    let mut playback = None;
    let mut auto = None;
    let mut tail = match (model.as_str(), mut_tail) {
        (_, [flag, dir, values, rest @ ..]) if flag == "--skills" => {
            catalog = Some((dir, values));
            rest
        }
        ("--skill" | "--skill-staged", [file, values, rest @ ..]) => {
            playback = Some((file, values));
            rest
        }
        ("--skill" | "--skill-staged", _) => return Err("invalid_arguments"),
        (_, [flag, file, role, name, values, rest @ ..]) if flag == "--auto-skill" => {
            auto = Some((role, name, values));
            if std::path::Path::new(file)
                .try_exists()
                .map_err(|_| "skill_path_error")?
            {
                playback = Some((file, values));
            } else {
                learning = Some((file, role, name));
            }
            rest
        }
        (_, [flag, file, role, name, rest @ ..]) if flag == "--learn" => {
            if std::path::Path::new(file).try_exists().unwrap_or(true) {
                return Err("skill_exists");
            }
            learning = Some((file, role, name));
            rest
        }
        _ => mut_tail,
    };
    let mut write = false;
    let mut images = false;
    let mut background = false;
    let mut target_key = None;
    while let [flag, rest @ ..] = tail {
        match flag.as_str() {
            "--auto-transfer" if catalog.is_some() && !options.auto_transfer => {
                options.auto_transfer = true
            }
            "--field-aliases" if catalog.is_some() && options.field_aliases.is_none() => {
                let [path, remaining @ ..] = rest else {
                    return Err("invalid_arguments");
                };
                options.field_aliases = Some(config(path)?);
                tail = remaining;
                continue;
            }
            "--transfer-form" if catalog.is_some() && options.transfer.is_none() => {
                let [source, map, remaining @ ..] = rest else {
                    return Err("invalid_arguments");
                };
                options.transfer = Some(skill::catalog::Transfer {
                    source: source.into(),
                    fields: config(map)?,
                });
                tail = remaining;
                continue;
            }
            "--recover-fields" if catalog.is_some() && !options.recover_fields => {
                options.recover_fields = true
            }
            "--request-id" if catalog.is_some() && options.request_id.is_none() => {
                let [id, remaining @ ..] = rest else {
                    return Err("invalid_arguments");
                };
                options.request_id = Some(id.clone());
                tail = remaining;
                continue;
            }
            "--resume" if catalog.is_some() && options.resume.is_empty() => {
                let [file, remaining @ ..] = rest else {
                    return Err("invalid_arguments");
                };
                options.resume = config(file)?;
                tail = remaining;
                continue;
            }
            "--repair" if catalog.is_some() && !options.repair => options.repair = true,
            "--anchor" | "--visual-anchor"
                if catalog.is_some()
                    && options.anchor.is_none()
                    && options.visual_anchor.is_none() =>
            {
                let [a, b, remaining @ ..] = rest else {
                    return Err("invalid_arguments");
                };
                if flag == "--anchor" {
                    options.anchor = Some((a.clone(), b.clone()))
                } else {
                    options.visual_anchor = Some([
                        a.parse().map_err(|_| "invalid_arguments")?,
                        b.parse().map_err(|_| "invalid_arguments")?,
                    ])
                }
                tail = remaining;
                continue;
            }
            "--target-key" if target_key.is_none() => {
                let [key, more @ ..] = rest else {
                    return Err("invalid_arguments");
                };
                target_key = Some(key.clone());
                tail = more;
                continue;
            }
            "--write" if !write => write = true,
            "--images" if !images => images = true,
            "--background" if !background => background = true,
            _ => break,
        }
        tail = rest;
    }
    if target_key.is_some()
        && !matches!(tail,[s,_] if matches!(s.as_str(),"--web-window"|"--auto-window"))
    {
        return Err("invalid_target");
    }
    let target = match tail {
        [s, x] if s == "--window" => Target::Window(x.parse().map_err(|_| "invalid_target")?),
        [s, x] if matches!(s.as_str(), "--web-window" | "--auto-window") => {
            if images || background || options.recover_fields {
                return Err("unsupported_web_mode");
            }
            Target::Routed {
                id: x.parse().map_err(|_| "invalid_target")?,
                web_only: s == "--web-window",
                expected: target_key,
            }
        }
        [s] if s == "--desktop" => Target::Desktop(None),
        [s, key] if s == "--desktop" => {
            Target::Desktop(Some(key.parse().map_err(|_| "invalid_target")?))
        }
        [s, path] if s == "--socket" => Target::Socket(path.clone()),
        [s] if s == "--password-stdin" => {
            let mut line = String::new();
            std::io::stdin()
                .lock()
                .take(4096)
                .read_line(&mut line)
                .map_err(|_| "login_failed")?;
            if !line.ends_with('\n') {
                return Err("login_failed");
            }
            Target::Password(line.trim_end().into())
        }
        [s] if s == "--invite-stdin" => {
            let mut line = String::new();
            std::io::stdin()
                .lock()
                .take(1024)
                .read_line(&mut line)
                .map_err(|_| "invite_failed")?;
            Target::Invite(line.trim_end().into())
        }
        _ => return Err("invalid_arguments"),
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let signal = cancel.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Release))
        .map_err(|_| "signal_error")?;
    let provider = if playback.is_none() && catalog.is_none() {
        Some(config::<Provider>(model)?)
    } else {
        None
    };
    // Catalog hits remain usable without a model config. Select AX transitions
    // for local multi-button tasks even when the model is offline.
    let controls = matches!(
        provider,
        Some(Provider::Discover { .. } | Provider::Adaptive { .. })
    ) || model == "--skill-staged"
        || ((catalog.is_some() || auto.is_some())
            && (task.allow.invoke.len() > 1 || cfg!(target_os = "macos")));
    let mut cli = match target {
        Target::Window(id) if background && !images => Cli::window_controls(id, write, true)?,
        _ if background => return Err("invalid_background_target"),
        Target::Window(id) if controls && !images => Cli::controls(id, write)?,
        _ => Cli::open(target, write, images && playback.is_none())?,
    };
    let cancelled = || cancel.load(Ordering::Acquire);
    let scope = cli.capabilities().scope;
    let values = catalog
        .or(playback)
        .map(|(_, path)| path)
        .or_else(|| auto.map(|(_, _, path)| path))
        .map(|path| config(path))
        .transpose()?;
    let session = memory
        .as_ref()
        .map(|m| m.begin(&task, scope, values.as_ref(), title))
        .transpose()?;
    let attach = |p| match &session {
        Some(s) => s.attach(p),
        None => p,
    };
    let finish = |mut report| {
        if let (Some(m), Some(s)) = (&memory, &session) {
            m.record(s, &mut report);
        }
        report
    };
    if let Some((dir, _)) = catalog {
        return skill::catalog::execute(
            std::path::Path::new(dir),
            &task,
            values.unwrap_or_default(),
            options,
            || config::<Provider>(model).map(attach),
            &mut cli,
            &cancelled,
        )
        .map(finish);
    }
    if let Some((file, _)) = playback {
        let skill: skill::Skill = config(file)?;
        if auto.is_some_and(|(role, name, _)| !skill.matches_anchor(role, name)) {
            return Err("skill_anchor_changed");
        }
        let mut player = if model == "--skill-staged" || auto.is_some() {
            skill.bind_staged(&task, scope, values.unwrap_or_default())?
        } else {
            skill.bind(&task, scope, values.unwrap_or_default())?
        };
        let mut report =
            serde_json::to_value(run(&task, &mut player, &mut cli, &cancelled)).unwrap();
        report["skill_mode"] = "replay".into();
        return Ok(finish(report));
    }
    let mut provider = attach(provider.ok_or("invalid_provider")?);
    if let Some((file, role, name)) = learning {
        let mut skill = skill::Skill::new(&task, scope, role.clone(), name.clone())?;
        if let Some(values) = &values {
            skill::validate_values(&task.goal, &task.allow, values)?;
        }
        let outcome = skill.learn(&task, &mut provider, values.as_ref(), &mut cli, &cancelled);
        let mut report = serde_json::to_value(&outcome).unwrap();
        report["skill_mode"] = "learn".into();
        if let Provider::LiveVision { session, .. } = &provider {
            report["live_vision"] = serde_json::json!(session.stats);
            report["field_bindings_checked"] = values.is_some().into();
        }
        if let Provider::Adaptive { planner, .. } = &provider {
            report["adaptive"] = serde_json::json!(planner.stats);
            report["field_bindings_checked"] = values.is_some().into();
        }
        // Never represent an already committed user action as a failed dispatch.
        if outcome.ok {
            match skill.save(file) {
                Ok(()) => report["skill_saved"] = true.into(),
                Err(err) => {
                    report["skill_saved"] = false.into();
                    report["skill_error"] = err.into();
                }
            }
        }
        return Ok(finish(report));
    }
    let mut report = serde_json::to_value(run(&task, &mut provider, &mut cli, &cancelled)).unwrap();
    if let Provider::LiveVision { session, .. } = &provider {
        report["live_vision"] = serde_json::json!(session.stats);
        report["field_bindings_checked"] = false.into();
    }
    if let Provider::Adaptive { planner, .. } = provider {
        report["adaptive"] = serde_json::json!(planner.stats);
        report["field_bindings_checked"] = false.into();
    }
    Ok(finish(report))
}
fn main() {
    if let Some(mode @ ("--task-mcp" | "--task-stdin" | "--goal-stdin")) =
        std::env::args().nth(1).as_deref()
    {
        match task_mcp::serve(mode) {
            Ok(true) => return,
            Ok(false) => std::process::exit(1),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(2);
            }
        }
    }
    if std::env::args().nth(1).as_deref() == Some("--capabilities") {
        let mut targets = serde_json::json!({"invite":["set_text","invoke"]});
        if cfg!(target_os = "macos") {
            targets["auto_window"] = serde_json::json!(["set_text", "invoke"]);
            targets["web_window"] = serde_json::json!(["set_text", "invoke"]);
        }
        if cfg!(unix) {
            targets["socket"] = serde_json::json!(["set_text", "invoke"]);
        }
        if cfg!(any(windows, target_os = "macos")) {
            targets["window"] = serde_json::json!(["set_text", "invoke"]);
            targets["desktop"] = serde_json::json!(["click"]);
        }
        println!(
            "{}",
            serde_json::json!({
                "task_mcp":["auto","replay"],"task_stdin":true,"goal_stdin":true,
                "memory":{"opt_in":true,"backend":"sqlite","facts":true,"task_history":true},
                "skills":{"learn":true,"auto":true,"catalog":true,"resident_auto":true,"recover_fields":cfg!(target_os="macos"),"resume":"authorized_transition","staged_catalog":true,"background_ax":cfg!(target_os="macos"),"background_uia":cfg!(windows),"repair":"pre_dispatch","visual":"exact_patch","actions":["set_text","invoke","click"],"version":1},"targets":targets,"providers":["vision_stream","live_vision","replay","openai","adaptive","stream","stream_form","discover"],"staged_skill_version":2,"discovered_skill_version":3,
                "assist":{"available":cfg!(any(windows,target_os="macos")),"preview_required":true,"max_actions":4,"background":true},
                "input":{"controls":true,"images":"opt_in","audio":false,"streaming":"external_jsonl"},
                "receipts":["control","pixel"],"write_default":false,"max_actions":8,
            })
        );
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--help") {
        println!("{USAGE}");
        return;
    }
    let result = match execute() {
        Ok(outcome) => outcome,
        Err(error) => serde_json::json!({"ok":false,"error":error}),
    };
    println!("{result}");
    if result["ok"] != true {
        std::process::exit(1)
    }
}
