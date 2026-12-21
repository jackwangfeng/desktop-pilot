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
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let token = name.repeat(64);
    let invite = format!("pilot+ai://{addr}#{:x}.{token}", Sha256::digest(cert.der()));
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
    config.alpn_protocols = vec![b"pilot-ai1".to_vec()];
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
