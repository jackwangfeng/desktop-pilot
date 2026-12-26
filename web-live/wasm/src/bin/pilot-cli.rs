//! CLI uses the same Agent as MCP, without a model, GUI or MCP runtime.
#[cfg(target_os = "macos")]
#[path = "pilot-cli/app_mac.rs"]
mod app_mac;
#[cfg(not(target_arch = "wasm32"))]
#[path = "pilot-cli/desktop.rs"]
mod desktop;
#[cfg(not(target_arch = "wasm32"))]
#[path = "pilot-cli/local.rs"]
mod local;
#[cfg(any(target_os = "macos", test))]
#[path = "pilot-cli/native_pool.rs"]
mod native_pool;
#[cfg(not(target_arch = "wasm32"))]
#[path = "pilot-cli/targets.rs"]
mod targets;
#[cfg(any(target_os = "macos", test))]
#[path = "pilot-cli/web_script.rs"]
mod web_script;

#[cfg(not(target_arch = "wasm32"))]
use {
    pilot_web::agent::Agent,
    serde_json::{Value, json},
    std::io::{self, BufRead, Write},
};

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::io::Result<()> {
    use std::{env, fs::OpenOptions};
    let mut args = env::args().skip(1).collect::<Vec<_>>().into_iter();
    let via = if args.as_slice().first().is_some_and(|a| a == "--via") {
        args.next();
        Some(
            args.next()
                .ok_or_else(|| io::Error::other("expected SSH alias"))?,
        )
    } else {
        None
    };
    let socket = args.next().unwrap_or_default();
    if socket == "--fingerprint" && args.len() == 1 {
        println!(
            "{}",
            Agent::fingerprint_via(&args.next().unwrap(), via.as_deref())?
        );
        return Ok(());
    }
    if socket.is_empty() || socket == "--help" {
        println!(
            "pilot-cli --fingerprint IP[:PORT]|ID\npilot-cli --via SSH_ALIAS --fingerprint IP[:PORT] (Unix)\npilot-cli --via SSH_ALIAS --password-stdin --desktop [--write] session (Unix)\nDesktop guide: target-v1. For a plan use flow with view, steps (invoke or set_text by distinct visible id) and optional expect (new control name). Prefer controls when mode=controls. Use invoke with id or set_text with id,value. Otherwise inspect the PNG. look returns a view and PNG. When controls_more=true, use look with more=true for the next page. Only the latest view and IDs are valid. act takes view, action and its fields, checks the screen and returns the next PNG.\nDesktop runtime: runtime_state, queue_start, queue_push, queue_finish, queue_cancel. Queue acceptance is not execution.\nDesktop streams: subscribe (streams: video or keyframes, controls, events, ocr, state; max_fps 1-15), sample (reset optional), peek (parallel image), unsubscribe. No action grant.\nDesktop keepalive: adaptive after look, every 5s after observe, 15min idle expiry, reconnect on observation only\npilot-cli --password-stdin --desktop [--write] session (look, act, invoke, set_text, open_app, focus_window, wait_window, win_r, type_and_enter, observe, screenshot, move, click, double_click, right_click, drag, scroll, type_text, paste_text, key, hotkey, physical, switch_ime, toggle_ime, wait_change, release, handoff)\npilot-cli --local list_displays\npilot-cli --local desktop [--display KEY] [--write] session (observe, move, click, drag, scroll, handoff)\npilot-cli --local list_windows\npilot-cli --app list_windows (macOS)\npilot-cli --app|--local native-pool [--write] session (macOS)\npilot-cli --app|--local web XID [--write] session|script (macOS Chrome: observe, set_text, insert_text, replace_text, replace_input, invoke, handoff)\npilot-cli --local XID [--write] session\npilot-cli --local XID observe [new.png]\npilot-cli SOCKET|--invite-stdin|--password-stdin [observe [new.png] | list_windows | session]\npilot-cli --invites-stdin session (invitation array first, then explicit target per command)\nSession reads one JSON object per line. Use list_windows, select_window with xid (capture only), or focus_window (raise selected). Use wait_for with name, optional role, stable_ms and timeout_ms for one enabled control. Use wait_event with frame and timeout_ms (1-4000) for host-side control changes, handoff to revoke the AI invitation. Use wait_change for pixel changes since the last observation. Use locate with base and template to find a unique image crop. Use release to forget the current frame. Use inspect_window with an exact unique title for a controls-only frame. Use observe before invoke or set_text with frame, id and optional value. Use act_and_wait with action, frame, id and expect (name, optional role, stable_ms, timeout_ms) for single dispatch and outcome verification. Type quit to exit."
        );
        #[cfg(target_os = "linux")]
        println!(
            "pilot-cli [--via SSH_ALIAS] --desktop-task PROFILE --login-file LOGIN --write (desktop_run_task)\npilot-cli [--via SSH_ALIAS] --desktop-goal --login-file LOGIN --write (desktop_run_goal, goal JSON on stdin)"
        );
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if socket == "--desktop-goal" {
        use std::io::Read;
        let [flag, login, write] = args.as_slice() else {
            return Err(io::Error::other("expected --login-file LOGIN --write"));
        };
        if flag != "--login-file" || write != "--write" {
            return Err(io::Error::other("expected --login-file LOGIN --write"));
        }
        let mut data = Vec::new();
        io::stdin().lock().take(65537).read_to_end(&mut data)?;
        if data.len() > 65536 {
            return Err(io::Error::other("goal too large"));
        }
        let args =
            serde_json::from_slice(&data).map_err(|_| io::Error::other("expected goal JSON"))?;
        let result = pilot_web::agent::desktop::task::goal::standalone(
            login.as_ref(),
            via.as_deref(),
            args,
        )?;
        println!("{result}");
        if result["verified"] != true {
            std::process::exit(1)
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if socket == "--desktop-task" {
        use std::io::Read;
        let [profile, flag, login, write] = args.as_slice() else {
            return Err(io::Error::other(
                "expected PROFILE --login-file LOGIN --write",
            ));
        };
        if flag != "--login-file" || write != "--write" {
            return Err(io::Error::other("expected --login-file LOGIN --write"));
        }
        let mut task = pilot_web::agent::desktop::task::Task::open(
            profile.as_ref(),
            login.as_ref(),
            via.as_deref(),
        )?;
        let mut body = vec![];
        io::stdin().lock().take(65537).read_to_end(&mut body)?;
        if body.len() > 65536 {
            return Err(io::Error::other("task too large"));
        }
        let goal = serde_json::from_slice(&body).map_err(|_| io::Error::other("invalid task"))?;
        let result = task.run(&goal);
        println!("{result}");
        if result["ok"] != true {
            std::process::exit(1)
        }
        return Ok(());
    }
    if via.is_some()
        && !(socket == "--password-stdin"
            && args.as_slice().first().is_some_and(|a| a == "--desktop"))
    {
        return Err(io::Error::other(
            "--via requires a desktop session or fingerprint probe",
        ));
    }
    #[cfg(target_os = "macos")]
    if socket == "--app" {
        return app_mac::run(args.as_slice());
    }
    let mut input = io::stdin().lock();
    if args.as_slice().iter().any(|arg| arg == "--desktop") {
        let usage = || io::Error::other("expected --password-stdin --desktop [--write] session");
        if socket != "--password-stdin" {
            return Err(usage());
        }
        let write = match args.as_slice() {
            [mode, op] if mode == "--desktop" && op == "session" => false,
            [mode, flag, op] if mode == "--desktop" && flag == "--write" && op == "session" => true,
            _ => return Err(usage()),
        };
        let mut client =
            pilot_web::agent::desktop::Desktop::login_via(&mut input, write, via.as_deref())?;
        return session(input, |req| {
            #[cfg(target_os = "linux")]
            if req["op"] == "guide_task" {
                return Ok(pilot_web::agent::desktop::task::attached(&mut client, req));
            }
            Ok(client.command(req))
        });
    }
    if socket == "--local"
        && matches!(
            args.as_slice().first().map(String::as_str),
            Some("desktop" | "list_displays")
        )
    {
        return desktop::run(args.as_slice(), input);
    }
    #[cfg(target_os = "macos")]
    if socket == "--local" && args.as_slice().first().map(String::as_str) == Some("web") {
        return local::web(&args.as_slice()[1..], input);
    }
    #[cfg(target_os = "macos")]
    if socket == "--local"
        && matches!(
            args.as_slice().first().map(String::as_str),
            Some("auto" | "web-only" | "native-pool")
        )
    {
        return local::routed(args.as_slice(), input);
    }
    if socket == "--invites-stdin" {
        if args.next().as_deref() != Some("session") || args.next().is_some() {
            return Err(io::Error::other("expected --invites-stdin session"));
        }
        let mut targets = targets::Targets::read(&mut input)?;
        return session(input, |req| Ok(targets.dispatch(req)));
    }
    let mut client = if socket == "--local" {
        let Some(client) = local::start(args.as_slice())? else {
            return Ok(());
        };
        args.next();
        if args.as_slice().first().map(String::as_str) == Some("--write") {
            args.next();
        }
        client
    } else {
        Agent::from_source(socket.as_ref(), &mut input)?
    };
    let mut observe = |file: Option<String>| -> io::Result<()> {
        let obs = client.observe()?;
        if let Some(path) = file {
            let png = obs.png()?;
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(path)?.write_all(&png)?;
        }
        println!("{}", obs.metadata());
        Ok(())
    };
    match args.next().as_deref() {
        None | Some("observe") => return observe(args.next()),
        Some("list_windows") => {
            println!("{}", client.list_windows()?);
            return Ok(());
        }
        Some("session") => (),
        _ => {
            return Err(io::Error::other(
                "expected observe, list_windows or session",
            ));
        }
    }
    session(input, |req| command(&mut client, req))
}

#[cfg(not(target_arch = "wasm32"))]
fn command(client: &mut Agent, req: Value) -> io::Result<Value> {
    if req.get("target").is_some() {
        client.release();
        return Ok(json!({"ok":false,"error":"unexpected_target"}));
    }
    Ok(match req["op"].as_str() {
        Some("list_windows") if req.as_object().is_some_and(|obj| obj.len() == 1) => {
            client.list_windows()?
        }
        Some("inspect_window") => {
            let title = req["title"]
                .as_str()
                .filter(|_| req.as_object().is_some_and(|obj| obj.len() == 2));
            client.inspect_window(title.unwrap_or_default())?
        }
        Some("focus_window") if req.as_object().is_some_and(|obj| obj.len() == 1) => {
            client.focus_window()?
        }
        Some("select_window") if req.as_object().is_some_and(|obj| obj.len() == 2) => {
            match req["xid"].as_u64().and_then(|v| u32::try_from(v).ok()) {
                Some(xid) => client.select_window(xid)?,
                None => json!({"ok":false,"error":"invalid_xid"}),
            }
        }
        Some("handoff") if req.as_object().is_some_and(|o| o.len() == 1) => client.handoff()?,
        Some(op @ ("wait_for" | "wait_change" | "locate" | "wait_event")) => {
            let mut query = req.clone();
            query.as_object_mut().unwrap().remove("op");
            if op == "wait_event" {
                client.wait_event(&query)?
            } else if op == "locate" {
                client.locate(&query)?
            } else if op == "wait_for" {
                client.wait_for(&query)?
            } else {
                client.wait_change(&query)?
            }
        }
        Some("observe") if req.get("controls_only").is_some() => {
            if req["controls_only"] != true || req["image"] == true {
                client.release();
                json!({"ok":false,"error":"invalid_arguments"})
            } else {
                client.observe_controls()?
            }
        }
        Some("observe") => {
            use base64::{Engine, engine::general_purpose::STANDARD};
            let obs = client.observe()?;
            let mut metadata = obs.metadata();
            if req["image"] == true {
                metadata["png_base64"] = json!(STANDARD.encode(obs.png()?));
            }
            metadata
        }
        Some("act_and_wait") => {
            let mut query = req.clone();
            let obj = query.as_object_mut().unwrap();
            if obj.contains_key("control_id") {
                return Ok(json!({"ok":false,"error":"invalid_arguments"}));
            }
            let id = obj.remove("id").unwrap_or_default();
            let action = obj.remove("action").unwrap_or_default();
            query["op"] = action;
            query["control_id"] = id;
            client.act_and_wait(&query)
        }
        Some("release") => client.release(),
        Some(op @ ("invoke" | "set_text" | "verify_text")) => {
            if let (Some(frame), Some(id)) = (req["frame"].as_str(), req["id"].as_str()) {
                client.act(frame, id, op, req["value"].as_str())?
            } else {
                json!({"ok":false,"error":"missing_frame_or_id"})
            }
        }
        _ => json!({"ok":false,"error":"invalid_command"}),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn session(input: impl BufRead, mut run: impl FnMut(Value) -> io::Result<Value>) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line == "quit" {
            break;
        }
        let req: Value = serde_json::from_str(&line).unwrap_or_default();
        let result = run(req)?;
        println!("{result}");
        io::stdout().flush()?;
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {
    eprintln!("pilot-cli requires a native build");
    std::process::exit(1)
}
