//! Local access is chosen by the CLI caller, never by session JSON.
use super::*;
const USAGE: &str =
    "expected --local list_windows | --local XID [--write] session | --local XID observe [new.png]";

pub(super) fn start(args: &[String]) -> io::Result<Option<Agent>> {
    let Some(first) = args.first() else {
        return Err(io::Error::other(USAGE));
    };
    if first == "list_windows" && args.len() == 1 {
        println!("{}", native::list()?);
        return Ok(None);
    }
    let xid = first
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| io::Error::other(USAGE))?;
    let write = match &args[1..] {
        [op] if op == "session" || op == "observe" => false,
        [op, _] if op == "observe" => false,
        [flag, op] if flag == "--write" && op == "session" => true,
        _ => return Err(io::Error::other(USAGE)),
    };
    Ok(Some(scoped(native::open(xid, write)?, write)))
}

pub(super) fn scoped(mut host: Host, write: bool) -> Agent {
    Agent::local(move |msg| {
        match msg["op"].as_str() {
            Some("live" | "list_windows") => (),
            Some("invoke" | "set_text" | "verify_text" | "focus_window") if write => (),
            Some("invoke" | "set_text" | "verify_text" | "focus_window") => {
                return Ok(json!({"ok":false,"error":"read_only"}));
            }
            _ => return Ok(json!({"ok":false,"error":"outside_scope"})),
        }
        host(msg)
    })
}

type Host = Box<dyn FnMut(Value) -> io::Result<Value> + Send>;

#[cfg(windows)]
mod native {
    use super::*;
    use std::sync::mpsc::sync_channel;

    pub fn list() -> io::Result<Value> {
        let windows = pilot_windows::window::list().map_err(io::Error::other)?;
        Ok(json!({"ok":true,"windows":windows,"writable":false}))
    }

    pub fn open(xid: u32, write: bool) -> io::Result<Host> {
        // COM objects must be created, used and destroyed on the same thread.
        let (send, requests) = sync_channel::<Value>(0);
        let (reply, recv) = sync_channel(0);
        std::thread::Builder::new()
            .name("local-uia".into())
            .spawn(move || {
                let mut window = match pilot_windows::LocalWindow::open(xid, write) {
                    Ok(host) => host,
                    Err(e) => {
                        let _ = reply.send(Err(e));
                        return;
                    }
                };
                if reply.send(Ok(Value::Null)).is_err() {
                    return;
                }
                for req in requests {
                    if reply.send(Ok(window.dispatch(req))).is_err() {
                        break;
                    }
                }
            })?;
        let read = move || {
            recv.recv()
                .map_err(io::Error::other)?
                .map_err(io::Error::other)
        };
        read()?;
        Ok(Box::new(move |msg| {
            send.send(msg).map_err(io::Error::other)?;
            read()
        }))
    }
}

#[cfg(target_os = "macos")]
#[path = "local_mac.rs"]
pub(super) mod native;

#[cfg(not(any(windows, target_os = "macos")))]
mod native {
    use super::*;
    const UNSUPPORTED: &str = "local window sessions require Windows or macOS";
    pub fn list() -> io::Result<Value> {
        Err(io::Error::other(UNSUPPORTED))
    }
    pub fn open(_: u32, _: bool) -> io::Result<Host> {
        Err(io::Error::other(UNSUPPORTED))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(write: bool, change: bool) -> Agent {
        let mut sample = 0;
        scoped(
            Box::new(move |req| {
                assert!(req.get("token").is_none());
                if req["op"] == "invoke" {
                    assert!(write);
                    assert_eq!(req["id"], "verify");
                    return Ok(json!({"ok":true}));
                }
                assert_eq!(req["op"], "live");
                assert_eq!(req["controls_only"], true);
                sample += 1;
                let name = if change && sample > 1 {
                    "Done"
                } else {
                    "Start"
                };
                Ok(
                    json!({"ok":true,"frame":sample.to_string(),"controls_only":true,
                "window":{"xid":42,"rect":[0,0,100,100],"title":"Test"},
                "controls":[{"id":"verify","name":name,"enabled":true,"actions":["invoke"]}]}),
                )
            }),
            write,
        )
    }

    #[test]
    fn field_verification_is_local_single_use_and_never_a_write() {
        for write in [false, true] {
            let mut agent = scoped(
                Box::new(move |req| match req["op"].as_str() {
                    Some("live") => Ok(json!({"ok":true,"controls_only":true,"frame":"once",
                    "window":{"xid":42,"title":"Test","rect":[0,0,80,80]},
                    "controls":[{"id":"city","enabled":true,"actions":["set_text"]}]})),
                    Some("verify_text") if write => Ok(json!({"ok":true,"verified":true})),
                    _ => panic!("unexpected host operation"),
                }),
                write,
            );
            agent.observe_controls().unwrap();
            let reply = agent
                .act("once", "city", "verify_text", Some("Oslo"))
                .unwrap();
            if write {
                assert_eq!(reply["verified"], true)
            } else {
                assert_eq!(reply["error"], "read_only")
            }
            assert_eq!(
                agent.act("once", "city", "set_text", Some("Oslo")).unwrap()["error"],
                "expired_frame"
            );
        }
    }

    #[test]
    fn local_scope_and_single_use() {
        let mut agent = fixture(false, false);
        assert_eq!(agent.select_window(43).unwrap()["error"], "outside_scope");
        assert_eq!(agent.focus_window().unwrap()["error"], "read_only");
        let obs = agent.observe_controls().unwrap();
        assert_eq!(obs["stats"]["request"], 0);
        assert_eq!(
            agent.act("1", "verify", "invoke", None).unwrap()["error"],
            "read_only"
        );
        assert_eq!(
            agent.act("1", "verify", "invoke", None).unwrap()["error"],
            "expired_frame"
        );
        assert_eq!(agent.handoff().unwrap()["revoked"], true);
        assert!(agent.observe_controls().is_err());
    }

    #[test]
    fn local_event_refreshes_lease_and_timeout_spends_it() {
        for change in [true, false] {
            let mut agent = fixture(true, change);
            let obs = agent.observe_controls().unwrap();
            let result = agent
                .wait_event(&json!({"frame":obs["frame"],"timeout_ms":5}))
                .unwrap();
            if change {
                assert_eq!(result["event"], "controls_changed");
                assert_eq!(result["frame"], "2");
                assert_eq!(
                    agent.act("2", "verify", "invoke", None).unwrap()["ok"],
                    true
                );
            } else {
                assert_eq!(result["error"], "timeout");
            }
            assert_eq!(
                agent.act("1", "verify", "invoke", None).unwrap()["error"],
                "expired_frame"
            );
        }
    }

    #[test]
    fn malformed_local_grants_are_rejected_before_opening_a_window() {
        for line in [
            "",
            "0 session",
            "1 --write observe",
            "1 session --write",
            "1 --write session extra",
        ] {
            let args = line
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>();
            assert_eq!(start(&args).err().unwrap().to_string(), USAGE);
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn web(args: &[String], input: impl BufRead) -> io::Result<()> {
    let (xid, write, script) = web_script::parse_args(args)?;
    // Chrome can expose the window before its accessibility tree is ready.
    // Retry only discovery, never a write or an already bound session.
    for attempt in 0..=4 {
        let r = native::call(json!({"op":"open_web","xid":xid,"write":write}))?;
        if r["ok"] == true {
            break;
        }
        let error = r["error"].as_str().unwrap_or("web_unavailable");
        if error != "stale_controls" || attempt == 4 {
            println!("{}", json!({"ok":false,"error":error,"completed":0}));
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    if script {
        let result = web_script::run(input, write, |req| {
            native::call(json!({"op":"web","request":req}))
        })?;
        println!("{result}");
        return Ok(());
    }
    // Never forward free-form session input to the native host dispatcher.
    let mut stopped = false;
    session(input, |req| {
        if stopped {
            return Ok(json!({"ok":false,"error":"stopped"}));
        }
        stopped = req == json!({"op":"handoff"});
        native::call(json!({"op":"web","request":req}))
    })
}

/// Internal control-only session. Bind one host before exposing any observations.
#[cfg(target_os = "macos")]
pub(super) fn routed(args: &[String], input: impl BufRead) -> io::Result<()> {
    if args[0] == "native-pool" {
        return native_pool::run(args, input, native::call);
    }
    let (xid, write, script) = web_script::parse_args(&args[1..])?;
    if script {
        return Err(io::Error::other("expected session"));
    }
    let mut routed = false;
    let mut agent = None;
    let mut stopped = false;
    session(input, |req| {
        if stopped {
            return Ok(json!({"ok":false,"error":"stopped"}));
        }
        if !routed {
            if req != json!({"op":"route"}) {
                return Ok(json!({"ok":false,"error":"invalid_action"}));
            }
            let mut r = Value::Null;
            for attempt in 0..=4 {
                r = native::call(
                    json!({"op":"open_auto","xid":xid,"write":write,"web_only":args[0]=="web-only"}),
                )?;
                if r["error"] != "stale_controls" || attempt == 4 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            if r["ok"] != true {
                stopped = true;
                return Ok(r);
            }
            if r["scope"] == "application" && args[0] == "auto" {
                agent = Some(scoped(Box::new(native::call), write));
            } else if r["scope"] != "web" {
                stopped = true;
                return Ok(json!({"ok":false,"error":"invalid_action"}));
            }
            routed = true;
            return Ok(r);
        }
        stopped = req == json!({"op":"handoff"});
        if !matches!(
            req["op"].as_str(),
            Some("observe" | "set_text" | "invoke" | "handoff")
        ) {
            stopped = true;
            return Ok(json!({"ok":false,"error":"invalid_action"}));
        }
        if let Some(client) = agent.as_mut() {
            if req["op"] == "observe" && req != json!({"op":"observe","controls_only":true}) {
                stopped = true;
                return Ok(json!({"ok":false,"error":"invalid_action"}));
            }
            return command(client, req);
        }
        native::call(json!({"op":"web","request":req}))
    })
}
