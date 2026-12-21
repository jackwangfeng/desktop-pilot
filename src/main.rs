mod demo;
mod mcp;
mod monitor;
mod ocr;
mod vision;
use desktop_pilot::{backend, protocol::*, runner};
use std::{
    io::{self, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
fn execute(input: Option<Vec<u8>>) -> Result<Report> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let signal = cancelled.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))
        .map_err(|_| "signal_error")?;
    let req = read_request(input)?;
    Ok(runner::run(req, &cancelled, backend::connect))
}
fn read_request(input: Option<Vec<u8>>) -> Result<Request> {
    let data = match input {
        Some(d) => d,
        None => {
            let mut d = Vec::new();
            io::stdin()
                .take(65537)
                .read_to_end(&mut d)
                .map_err(|_| "stdin_error")?;
            d
        }
    };
    if data.len() > 65536 {
        return Err("request_too_large");
    }
    serde_json::from_slice(&data).map_err(|_| "invalid_request")
}
fn preview() -> Result<serde_json::Value> {
    let req = read_request(None)?;
    req.validate()?;
    Ok(serde_json::json!({"ok":true,"mode":"dry_run","executed":false,"plan":req}))
}
fn failure(e: &'static str) -> Report {
    Report {
        error: Some(e),
        ..Report::default()
    }
}
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let r = match args.get(1).map(String::as_str) {
        Some("--mcp-demo") | Some("--mcp-calc") | Some("--mcp-office") | Some("--mcp-web")
            if cfg!(target_os = "linux") || args[1] == "--mcp-demo" =>
        {
            if let Err(e) = mcp::serve() {
                eprintln!("{e}");
                std::process::exit(1)
            }
            return;
        }
        Some("--dry-run") => match preview() {
            Ok(plan) => {
                println!("{plan}");
                return;
            }
            Err(e) => failure(e),
        },
        Some("--fixture") => std::process::exit(
            if demo::fixture(
                args.get(2).map_or("Pilot Demo", String::as_str),
                args.get(3).is_some(),
            ) {
                0
            } else {
                2
            },
        ),
        Some("--demo") => demo::run().unwrap_or_else(|e| {
            eprintln!("{e}");
            failure("demo_error")
        }),
        None => execute(None).unwrap_or_else(failure),
        _ => failure("invalid_argument"),
    };
    println!("{}", serde_json::to_string(&r).unwrap());
    if !r.ok {
        std::process::exit(1)
    }
}
