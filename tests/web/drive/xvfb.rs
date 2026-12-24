//! Test host for the unmodified Freefall Linux libraries (67d3757).
//! Only a fresh, authenticated xvfb-run display and an owned loopback brain.
use freefall_client_core::{
    Client, ClientConfig,
    consent::Gate,
    disclosure, owner,
    protocol::{BrainEvent, Mode},
    transport::WsTransport,
};
use std::{
    env, fs,
    io::{self, BufRead},
    time::{Duration, Instant},
};

fn main() -> Result<(), String> {
    let args: Vec<_> = env::args().collect();
    if args.len() != 2 || args[1] != "--consent-xvfb-bw" {
        return Err("isolated test consent required".into());
    }
    let display = env::var("DISPLAY").unwrap();
    let num = display.strip_prefix(':').unwrap().parse::<u32>().unwrap();
    let auth = env::var("XAUTHORITY").unwrap();
    let pid = fs::read_to_string(format!("/tmp/.X{num}-lock"))
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap();
    let exe = fs::read_link(format!("/proc/{pid}/exe")).unwrap();
    let cmd = fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap();
    let words = cmd.split('\0').collect::<Vec<_>>();
    if !exe.ends_with("Xvfb")
        || !words.contains(&display.as_str())
        || !auth.contains("xvfb-run.")
        || !words.windows(2).any(|a| a == ["-auth", auth.as_str()])
        || !words.windows(2).any(|a| a == ["-nolisten", "tcp"])
        || env::var_os("WAYLAND_DISPLAY").is_some()
    {
        return Err("expected disposable Xvfb".into());
    }
    let port = env::var("FF_PORT").unwrap().parse::<u16>().unwrap();
    let url = format!("ws://127.0.0.1:{port}/v1/session");
    let mut cfg = ClientConfig::new(freefall_linux::CLIENT_NAME);
    cfg.owner_token = Some(owner::from_env(&url).ok_or("missing launch proof")?);
    cfg.mode = Mode::Drive;
    cfg.drive_consent = args[1] == "--consent-xvfb-bw";
    let backend = freefall_linux::real_backends(cfg.mode, None)?;
    let mon = freefall_linux::require_monitor(cfg.mode, backend.monitor)?;
    let mut client = Client::new(
        cfg,
        WsTransport::connect(&url, Duration::from_secs(5))?,
        backend.backends,
    );
    client.set_user_monitor(freefall_linux::user_monitor(mon));
    let session = client.start(Duration::from_secs(6))?;
    if session.provider.as_deref() != Some("vllm:coder390") {
        return Err(format!("unexpected provider {:?}", session.provider));
    }
    let recipients = disclosure::recipients(&session, &disclosure::env_base_url);
    Gate::terminal(true).check(&recipients, &mut |line| eprintln!("{line}"))?;
    println!("READY");
    let goal = io::stdin().lock().lines().next().unwrap().unwrap();
    let start = Instant::now();
    if !client.capture_once()? {
        return Err("no frame".into());
    }
    client.send_text(&goal)?;
    let mut last = Instant::now();
    let mut status = "timeout".to_owned();
    while start.elapsed() < Duration::from_secs(29) {
        client.poll_user()?;
        if client.stopped() {
            status = "interrupted".into();
            break;
        }
        let event = client.pump(Duration::from_millis(100))?;
        match event {
            Some(BrainEvent::TaskUpdated(t)) if matches!(t.state.as_str(), "done" | "stopped") => {
                status = t.state;
                break;
            }
            Some(BrainEvent::Commands(c)) => eprintln!(
                "commands after {}ms {:?}",
                start.elapsed().as_millis(),
                c.cmds
            ),
            Some(BrainEvent::Error(e)) => {
                eprintln!("error: {e:?}");
                status = "error".into();
                break;
            }
            _ => {}
        }
        if last.elapsed() >= Duration::from_secs(1) {
            client.capture_once()?;
            last = Instant::now();
        }
    }
    client.release_input();
    for r in &client.results {
        eprintln!("{} {} {} {:?}", r.cmd_id, r.ok, r.at, r.error);
    }
    for line in &client.log {
        eprintln!("{line}")
    }
    println!("{status}");
    Ok(())
}
