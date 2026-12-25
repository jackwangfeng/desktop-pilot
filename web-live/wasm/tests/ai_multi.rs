//! Drive the real CLI against two independent loopback peers. The second
//! peer deliberately drops its connection after receiving one write.
#![cfg(not(target_arch = "wasm32"))]
use base64::{Engine, engine::general_purpose::STANDARD};
use rustls::{ServerConfig, ServerConnection, StreamOwned, crypto, pki_types::PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::Duration,
};

fn observation(target: &str, seq: u64, saved: bool) -> Value {
    let mut rgb = vec![0; 16 * 8 * 3];
    let start = if seq == 1 { 0 } else { 8 };
    for y in 0..8 {
        for x in 0..8 {
            let i = 3 * (y * 16 + x + start);
            rgb[i..i + 3].fill((x * 25 + y * 3) as u8);
        }
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, 16, 8);
    encoder.set_color(png::ColorType::Rgb);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&rgb)
        .unwrap();
    let label = if saved { "Saved" } else { "Save" };
    json!({"ok":true,"frame":format!("{target}{seq}"),"window":{"xid":1,"title":"test","rect":[0,0,16,8]},
       "controls":[{"name":label,"enabled":true,"id":"c0","actions":["invoke"]}],
       "video":{"kind":"full","seq":seq,"base":null,"size":[16,8],"blocks":[[0,0,STANDARD.encode(png)]],"sha256":format!("{:x}",Sha256::digest(rgb))}})
}

fn peer(name: &'static str, expected: &'static [&str]) -> (Value, thread::JoinHandle<()>) {
    let (listener, config, pin) = server(b"pilot-ai1");
    let addr = listener.local_addr().unwrap();
    let token = name.repeat(64);
    let invite = format!("pilot+ai://{addr}#{pin}.{token}");
    let handle = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut stream = BufReader::new(StreamOwned::new(
            ServerConnection::new(Arc::new(config)).unwrap(),
            socket,
        ));
        let mut seq = 0;
        let mut saved = false;
        for &op in expected {
            let mut line = String::new();
            stream.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["token"], token);
            assert_eq!(req["op"], op);
            let reply = if op == "live" {
                seq += 1;
                observation(name, seq, saved)
            } else {
                assert_eq!(req["frame"], format!("{name}{seq}"));
                assert_eq!(req["id"], "c0");
                if name == "b" {
                    return;
                }
                saved = true;
                json!({"ok":true})
            };
            writeln!(stream.get_mut(), "{reply}").unwrap();
            stream.get_mut().flush().unwrap();
        }
    });
    (json!({"target":name,"invite":invite}), handle)
}

#[test]
fn explicit_target_switch_lost_write_and_independent_receipt() {
    let (a, first) = peer("a", &["live", "live", "live", "live", "invoke", "live"]);
    let (b, second) = peer("b", &["live", "live", "invoke"]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_pilot-cli"))
        .args(["--invites-stdin", "session"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", json!([a, b])).unwrap();
    let observe = |target| json!({"target":target,"op":"observe"});
    let invoke = |target, frame| json!({"target":target,"op":"invoke","frame":frame,"id":"c0"});
    for q in [
        observe("a"),
        json!({"target":"a","op":"locate","base":1,"template":[0,0,8,8]}),
        invoke("a", "a2"),
        observe("a"),
        observe("b"),
        invoke("a", "a3"),
        observe("b"),
        invoke("b", "b2"),
        invoke("b", "b2"),
        observe("a"),
        invoke("a", "a4"),
        json!({"target":"a","op":"wait_for","name":"Saved"}),
    ] {
        writeln!(input, "{q}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.stderr.is_empty()
            && !lines.contains(&"a".repeat(64))
            && !lines.contains(&"b".repeat(64))
    );
    let r: Vec<Value> = lines
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(r[1]["rect"], json!([8, 0, 8, 8]));
    assert_eq!(r[2]["error"], "expired_frame");
    assert_eq!(r[5]["error"], "expired_frame");
    assert_eq!(r[7]["outcome_unknown"], true);
    assert_eq!(r[8]["error"], "target_closed");
    assert_eq!(r[10]["ok"], true);
    assert_eq!(r[11]["target"], "a");
    assert_eq!(r[11]["control"]["name"], "Saved");
    first.join().unwrap();
    second.join().unwrap();
}

fn server(protocol: &[u8]) -> (TcpListener, ServerConfig, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let pin = format!("{:x}", Sha256::digest(cert.der()));
    #[allow(deprecated)]
    let provider = crypto::ring::default_provider();
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
        )
        .unwrap();
    config.alpn_protocols = vec![protocol.to_vec()];
    (listener, config, pin)
}

fn desktop_peer(guided: bool) -> (std::net::SocketAddr, String, thread::JoinHandle<()>) {
    let (listener, config, pin) = server(b"pilot-hd1");
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let config = Arc::new(config);
        let accept = || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(12)))
                .unwrap();
            BufReader::new(StreamOwned::new(
                ServerConnection::new(config.clone()).unwrap(),
                socket,
            ))
        };
        let mut auth = accept();
        let mut line = String::new();
        auth.read_line(&mut line).unwrap();
        let login: Value = serde_json::from_str(&line).unwrap();
        assert!(login["op"] == "login" && login["password"] == "test-password");
        let token = "b".repeat(64);
        writeln!(auth.get_mut(), "{}", json!({"ok":true,"token":token})).unwrap();
        auth.get_mut().flush().unwrap();
        drop(auth);
        let mut live = accept();
        let mut writes = 0;
        for seq in 1..=12 {
            let after_write = writes > 0;
            line.clear();
            live.read_line(&mut line).unwrap();
            let q: Value = serde_json::from_str(&line).unwrap();
            assert!(q["token"] == token && q["op"] == "live");
            let mut reply = observation("mock", 1, false);
            reply["video"]["seq"] = json!(seq);
            reply["desktop"] = json!(true);
            reply["control"] = json!(true);
            if guided {
                // A blinking caret on a legacy peer without focus metadata.
                let mut rgb = vec![0; 160 * 80 * 3];
                if seq % 2 == 0 {
                    for y in 12..32 {
                        rgb[(y * 160 + 100) * 3] = 255;
                    }
                }
                let mut png = Vec::new();
                let mut enc = png::Encoder::new(&mut png, 160, 80);
                enc.set_color(png::ColorType::Rgb);
                enc.write_header().unwrap().write_image_data(&rgb).unwrap();
                reply["window"]["rect"] = json!([0, 0, 160, 80]);
                reply["video"]["size"] = json!([160, 80]);
                reply["video"]["blocks"] = json!([[0, 0, STANDARD.encode(png)]]);
                reply["video"]["sha256"] = json!(format!("{:x}", Sha256::digest(rgb)));
            }
            if let Some(events) = q.get("input") {
                if guided {
                    assert_eq!((seq - 1) % 2, 1);
                }
                assert_eq!(q["base"], seq - 1);
                assert_eq!(events, &json!([{"kind":"text","text":"输入测试"}]));
                writes += 1;
                reply["inputOk"] = json!(true);
            }
            writeln!(live.get_mut(), "{reply}").unwrap();
            live.get_mut().flush().unwrap();
            if after_write || (!guided && writes > 0) {
                break;
            }
        }
        assert_eq!(writes, 1);
    });
    (addr, pin, server)
}

#[test]
#[ignore = "requires python3 and waits beyond the native frame lifetime"]
fn guided_desktop_slow_agent() {
    let (addr, pin, server) = desktop_peer(true);
    let scripts =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/desktop-pilot/scripts");
    let mut child = Command::new("python3")
        .current_dir(scripts)
        .args([
            "-B",
            "-c",
            "import sys,desktop_session as d; sys.exit(d.session(sys.argv[1],sys.argv[2:]))",
            env!("CARGO_BIN_EXE_pilot-cli"),
            &addr.to_string(),
            "--pin",
            &pin,
            "--guide",
            "--write",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut read = || -> Value {
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    writeln!(input, "test-password").unwrap();
    let first = read();
    assert_eq!(first["writable"], true);
    thread::sleep(Duration::from_secs(18));
    writeln!(input, "{} type 输入测试", first["view"].as_str().unwrap()).unwrap();
    let second = read();
    assert_eq!(second["dispatched"], true);
    assert_ne!(first["view"], second["view"]);
    assert!(std::path::Path::new(second["image_path"].as_str().unwrap()).exists());
    writeln!(input, "quit").unwrap();
    assert_eq!(read()["disconnected"], true);
    assert!(child.wait().unwrap().success());
    server.join().unwrap();
}

#[test]
fn desktop_stdio_login_and_events() {
    for (mcp, guided) in [(false, false), (true, false), (false, true), (true, true)] {
        let (addr, pin, server) = desktop_peer(guided);
        let mut cmd = Command::new(if mcp {
            env!("CARGO_BIN_EXE_pilot-mcp")
        } else {
            env!("CARGO_BIN_EXE_pilot-cli")
        });
        cmd.args(["--password-stdin", "--desktop", "--write"]);
        if !mcp {
            cmd.arg("session");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        writeln!(
            stdin,
            "{}",
            json!({"address":addr,"fingerprint":pin,"password":"test-password"})
        )
        .unwrap();
        if mcp {
            writeln!(
                stdin,
                "{}",
                json!({"jsonrpc":"2.0","id":1,"method":"initialize"})
            )
            .unwrap();
            stdout.read_line(&mut String::new()).unwrap();
            writeln!(
                stdin,
                "{}",
                json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .unwrap();
        }
        let mut call = |op: &str, mut args: Value| {
            let q = if mcp {
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":format!("desktop_{op}"),"arguments":args}})
            } else {
                args["op"] = json!(op);
                args
            };
            writeln!(stdin, "{q}").unwrap();
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            assert!(!line.contains("test-password") && !line.contains(&"b".repeat(64)));
            let r: Value = serde_json::from_str(&line).unwrap();
            if mcp {
                if matches!(op, "screenshot" | "look" | "act") {
                    assert_eq!(r["result"]["content"][1]["mimeType"], "image/png");
                }
                r["result"]["structuredContent"].clone()
            } else {
                r
            }
        };
        if guided {
            let before = call("look", json!({}));
            assert_eq!(before["writable"], true);
            assert!(before.get("frame").is_none());
            assert!(before["view"].is_string());
            let after = call(
                "act",
                json!({"view":before["view"], "action":"type_text","text":"输入测试"}),
            );
            assert_eq!(after["dispatched"], true);
            assert!(after["view"].is_string());
            assert_ne!(after["view"], before["view"]);
            if !mcp {
                assert!(after["png_base64"].is_string());
            }
        } else {
            let r = call("screenshot", json!({}));
            assert_eq!(r["writable"], true);
            let input = json!({"frame":r["frame"],"text":"输入测试"});
            assert_eq!(call("type_text", input.clone())["dispatched"], true);
            assert_eq!(call("type_text", input)["error"], "expired_frame");
        }
        assert_eq!(call("handoff", json!({}))["disconnected"], true);
        drop(stdin);
        assert!(child.wait().unwrap().success());
        server.join().unwrap();
    }
}

// A real TLS session with synthetic pixels only. Drop the first live stream
// without a close notification. The next read must restart with no delta base.
fn desktop_recovery(duration: Duration) {
    use pilot_web::agent::desktop::Desktop;
    use std::time::Instant;
    let (listener, config, pin) = server(b"pilot-hd1");
    let addr = listener.local_addr().unwrap();
    let host = thread::spawn(move || {
        let config = Arc::new(config);
        let accept = || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(14)))
                .unwrap();
            BufReader::new(StreamOwned::new(
                ServerConnection::new(config.clone()).unwrap(),
                socket,
            ))
        };
        let mut auth = accept();
        let mut line = String::new();
        auth.read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["op"], "login");
        let token = "e".repeat(64);
        writeln!(auth.get_mut(), "{}", json!({"ok":true,"token":token})).unwrap();
        auth.get_mut().flush().unwrap();
        drop(auth);
        for first in [true, false] {
            let mut live = accept();
            let mut seq = 0u64;
            loop {
                line.clear();
                match live.read_line(&mut line) {
                    Ok(0) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                    other => {
                        other.unwrap();
                    }
                }
                let q: Value = serde_json::from_str(&line).unwrap();
                assert!(q["op"] == "live" && q["token"] == token && q.get("input").is_none());
                assert_eq!(q["base"].as_u64(), (seq > 0).then_some(seq));
                seq += 1;
                let mut reply = observation("mock", 1, false);
                reply["video"]["seq"] = json!(seq);
                reply["desktop"] = json!(true);
                reply["control"] = json!(true);
                writeln!(live.get_mut(), "{reply}").unwrap();
                live.get_mut().flush().unwrap();
                if first {
                    break;
                }
            }
            assert!(seq > 0);
        }
    });
    let login = format!(
        "{}\n",
        json!({"address":addr,"fingerprint":pin,"password":"test-password"})
    );
    let mut session = Desktop::login(&mut login.as_bytes(), true).unwrap();
    let observe = json!({"op":"observe"});
    let old = session.command(observe.clone());
    assert_eq!(old["ok"], true);
    let recovered = session.command(observe.clone());
    assert_eq!(recovered["reconnected"], true, "{recovered}");
    assert_eq!(
        session.command(json!({"op":"click","x":0,"y":0,"frame":old["frame"]}))["error"],
        "expired_frame"
    );
    let start = Instant::now();
    let mut seq = 1;
    while start.elapsed() < duration {
        thread::sleep(Duration::from_secs(30).min(duration.saturating_sub(start.elapsed())));
        let result = session.command(observe.clone());
        assert_eq!(result["ok"], true, "{result}");
        let next = result["seq"].as_u64().unwrap();
        assert!(next > seq);
        if duration >= Duration::from_secs(30)
            && duration.saturating_sub(start.elapsed()) > Duration::from_secs(1)
        {
            assert!(next > seq + 1);
        }
        seq = next;
        eprintln!("elapsed={}s seq={seq}", start.elapsed().as_secs());
    }
    assert_eq!(session.command(json!({"op":"handoff"}))["ok"], true);
    host.join().unwrap();
}

#[test]
fn desktop_reconnect_invalidates_old_frame() {
    desktop_recovery(Duration::ZERO);
}

#[test]
#[ignore = "one hour of wall-clock time on an isolated TLS loopback"]
fn desktop_one_hour() {
    desktop_recovery(Duration::from_secs(3600));
}
