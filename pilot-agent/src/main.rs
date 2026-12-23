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

const USAGE: &str = "pilot-agent --capabilities\npilot-agent TASK.json MODEL.json [--write] [--images] (--window XID | --desktop [KEY] | --socket PATH | --invite-stdin)";
fn config<T: serde::de::DeserializeOwned>(path: &str) -> Result<T> {
    let raw = std::fs::read(path).map_err(|_| "config_unavailable")?;
    serde_json::from_slice(&raw).map_err(|_| "invalid_config")
}
fn execute() -> Result<Outcome> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [task, model, mut_tail @ ..] = args.as_slice() else {
        return Err("invalid_arguments");
    };
    let task: Task = config(task)?;
    let mut provider: Provider = config(model)?;
    let mut tail = mut_tail;
    let mut write = false;
    let mut images = false;
    while let [flag, rest @ ..] = tail {
        match flag.as_str() {
            "--write" if !write => write = true,
            "--images" if !images => images = true,
            _ => break,
        }
        tail = rest;
    }
    let target = match tail {
        [s, x] if s == "--window" => Target::Window(x.parse().map_err(|_| "invalid_target")?),
        [s] if s == "--desktop" => Target::Desktop(None),
        [s, key] if s == "--desktop" => {
            Target::Desktop(Some(key.parse().map_err(|_| "invalid_target")?))
        }
        [s, path] if s == "--socket" => Target::Socket(path.clone()),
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
    let mut cli = Cli::open(target, write, images)?;
    Ok(run(&task, &mut provider, &mut cli, &|| {
        cancel.load(Ordering::Acquire)
    }))
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--capabilities") {
        let mut targets = serde_json::json!({"invite":["set_text","invoke"]});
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
                "targets":targets,"providers":["replay","openai","stream"],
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
        Ok(outcome) => serde_json::to_value(outcome).unwrap(),
        Err(error) => serde_json::json!({"ok":false,"error":error}),
    };
    println!("{result}");
    if result["ok"] != true {
        std::process::exit(1)
    }
}
