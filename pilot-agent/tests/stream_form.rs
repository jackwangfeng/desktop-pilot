use pilot_agent::{model::Provider, skill::Skill, *};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::Duration,
};

/// The server refuses to send the next token until the executor saw the write.
fn provider(
    tail: &'static str,
    finish: &'static str,
) -> (Provider, mpsc::Sender<()>, thread::JoinHandle<()>) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut conn, _) = socket.accept().unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let mut reader = BufReader::new(&conn);
        let mut len = 0;
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if let Some(v) = line.to_lowercase().strip_prefix("content-length: ") {
                len = v.trim().parse().unwrap()
            }
            if line.trim().is_empty() {
                break;
            }
        }
        let mut bytes = vec![0; len];
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["stream"],
            true
        );
        write!(
            conn,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let data = |text: &str| json!({"choices":[{"delta":{"content":text}}]});
        writeln!(conn, "data: {}\n\ndata: {}\n", data("\"te"), data("a\"\n")).unwrap();
        rx.recv_timeout(Duration::from_secs(3))
            .expect("stream was buffered");
        let _ = writeln!(
            conn,
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n",
            data(tail),
            json!({"choices":[{"delta":{},"finish_reason":finish}]})
        );
    });
    let p = serde_json::from_value(json!({"provider":"stream_form","model":"test","port":port}))
        .unwrap();
    (p, tx, handle)
}

#[derive(Default)]
struct Window {
    notify: Option<mpsc::Sender<()>>,
    actions: Vec<Action>,
    changed: bool,
    ambiguous: bool,
    changed_role: bool,
}
impl Executor for Window {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            scope: Scope::Window,
            writable: true,
            images: false,
        }
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        let count = self.actions.len();
        let mut controls = vec![
            Control {
                name: "Page".into(),
                role: "label".into(),
                ..Default::default()
            },
            Control {
                name: "Query".into(),
                role: if self.changed_role { "entry" } else { "text" }.into(),
                enabled: true,
                actions: vec!["set_text".into()],
            },
        ];
        if count < 3 {
            controls.push(Control {
                name: if count == 2 { "Finish" } else { "Preview" }.into(),
                role: "button".into(),
                enabled: true,
                actions: vec!["invoke".into()],
            });
            if self.ambiguous && count == 2 {
                controls.push(controls[2].clone())
            }
        } else {
            controls.push(Control {
                name: "Done".into(),
                role: "label".into(),
                ..Default::default()
            })
        }
        Ok(Observation {
            turn,
            controls,
            width: if self.changed && count > 0 { 99 } else { 100 },
            ..Default::default()
        })
    }
    fn dispatch(&mut self, _: u32, a: &Action) -> Result<()> {
        self.actions.push(a.clone());
        if let Some(tx) = self.notify.take() {
            tx.send(()).unwrap()
        }
        Ok(())
    }
    fn handoff(&mut self) {}
}
fn task() -> Task {
    serde_json::from_value(json!({"goal":"Fill Query with tea then Preview then Finish","allow":{"set_text":["Query"],"invoke":["Preview","Finish"]},"expect":{"name":"Done"}})).unwrap()
}
const BUTTONS: &str = r#"["Preview","Finish"]"#;

#[test]
fn real_stream_then_staged_replay() {
    let (mut planner, tx, handle) = provider(BUTTONS, "stop");
    let mut w = Window {
        notify: Some(tx),
        ..Default::default()
    };
    let mut skill = Skill::new(&task(), Scope::Window, "label".into(), "Page".into()).unwrap();
    let r = skill.learn(&task(), &mut planner, None, &mut w, &|| false);
    handle.join().unwrap();
    assert!(r.ok, "{:?}", r.error);
    let params = std::collections::BTreeMap::from([("Query".to_string(), "tea".to_string())]);
    let copy: Skill = serde_json::from_value(json!(skill)).unwrap();
    assert!(copy.bind(&task(), Scope::Window, params.clone()).is_err());
    let mut player = skill.bind_staged(&task(), Scope::Window, params).unwrap();
    let mut replay = Window::default();
    assert!(run(&task(), &mut player, &mut replay, &|| false).ok);
    assert_eq!(w.actions, replay.actions);
    assert_eq!(replay.actions.len(), 3);
}
#[test]
fn malformed_or_incomplete_stream_never_submits() {
    for (tail, finish) in [
        (BUTTONS, "length"),
        ("not JSON", "stop"),
        (r#"["Finish"]"#, "stop"),
        (r#"["Preview","Finish"] extra"#, "stop"),
    ] {
        let (mut planner, tx, handle) = provider(tail, finish);
        let mut w = Window {
            notify: Some(tx),
            ..Default::default()
        };
        assert!(!run(&task(), &mut planner, &mut w, &|| false).ok);
        handle.join().unwrap();
        assert_eq!(w.actions.len(), 1);
    }
}
#[test]
fn changed_form_and_ambiguous_next_step_stop() {
    for changed in [true, false] {
        let (mut planner, tx, handle) = provider(BUTTONS, "stop");
        let mut w = Window {
            notify: Some(tx),
            changed,
            ambiguous: !changed,
            ..Default::default()
        };
        let r = run(&task(), &mut planner, &mut w, &|| false);
        handle.join().unwrap();
        assert_eq!(
            r.error,
            Some(if changed {
                "form_changed"
            } else {
                "ambiguous_control"
            })
        );
        assert_eq!(w.actions.len(), if changed { 1 } else { 2 });
    }
}

fn discover(replies: Vec<&'static str>) -> (Provider, thread::JoinHandle<()>) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        for (step, text) in replies.into_iter().enumerate() {
            let (mut conn, _) = socket.accept().unwrap();
            let mut reader = BufReader::new(&conn);
            let mut len = 0;
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if let Some(n) = line.to_lowercase().strip_prefix("content-length: ") {
                    len = n.trim().parse().unwrap()
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut bytes = vec![0; len];
            reader.read_exact(&mut bytes).unwrap();
            let request: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let prompt: serde_json::Value =
                serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
            assert_eq!(
                prompt["visible_buttons"],
                json!([if step == 0 { "Preview" } else { "Finish" }])
            );
            assert_eq!(
                prompt["visible_fields"],
                if step == 0 {
                    json!(["Query"])
                } else {
                    json!([])
                }
            );
            if step > 0 {
                assert_eq!(prompt["already_pressed"], json!(["Preview"]));
                assert!(prompt.get("completed").is_none());
            }
            let data = json!({"choices":[{"delta":{"content":text},"finish_reason":"stop"}]});
            write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {data}\n\ndata: [DONE]\n\n").unwrap();
        }
    });
    let p =
        serde_json::from_value(json!({"provider":"discover","model":"test","port":port})).unwrap();
    (p, handle)
}

#[test]
fn discovery_uses_live_controls_not_permission_order() {
    let mut t = task();
    t.allow.invoke = vec!["Finish".into(), "Other".into(), "Preview".into()];
    t.allow.set_text.insert(0, "Not visible".into());
    let (mut model, server) = discover(vec![
        "{\"field\":\"Query\",\"value\":\"tea\"}\n{\"button\":\"Preview\"}",
        "{\"button\":\"Finish\"}",
    ]);
    let mut w = Window::default();
    let mut skill = Skill::new(&t, Scope::Window, "label".into(), "Page".into()).unwrap();
    let result = skill.learn(&t, &mut model, None, &mut w, &|| false);
    assert!(result.ok, "{:?}", result.error);
    server.join().unwrap();
    assert_eq!(json!(skill)["version"], 3);
    t.allow.invoke.reverse();
    let mut player = skill
        .bind_staged(
            &t,
            Scope::Window,
            std::collections::BTreeMap::from([("Query".into(), "tea".into())]),
        )
        .unwrap();
    let mut replay = Window::default();
    assert!(run(&t, &mut player, &mut replay, &|| false).ok);
    assert_eq!(w.actions, replay.actions);
}

#[test]
fn discovery_refuses_invisible_targets_and_extra_buttons() {
    for proposal in [
        "{\"button\":\"Finish\"}",
        "{\"button\":\"Preview\"}\n{\"button\":\"Finish\"}",
        "{\"field\":\"Query\",\"value\":\"invented\"}\n{\"button\":\"Preview\"}",
    ] {
        let (mut model, server) = discover(vec![proposal]);
        let mut w = Window::default();
        assert!(!run(&task(), &mut model, &mut w, &|| false).ok);
        assert!(w.actions.is_empty());
        server.join().unwrap();
    }
}

#[test]
fn discovery_rejects_refill_after_navigation() {
    let (mut model, server) = discover(vec![
        "{\"field\":\"Query\",\"value\":\"tea\"}\n{\"button\":\"Preview\"}",
        "{\"field\":\"Query\",\"value\":\"tea\"}\n{\"button\":\"Finish\"}",
    ]);
    let mut window = Window::default();
    let result = run(&task(), &mut model, &mut window, &|| false);
    server.join().unwrap();
    assert_eq!(result.error, Some("invalid_field"));
    assert_eq!(window.actions.len(), 2);
}

#[test]
fn catalog_discovers_replays_and_repairs_only_before_dispatch() {
    use pilot_agent::skill::catalog::{Options, execute};
    let dir = std::env::temp_dir().join(format!(
        "dp-form-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut t = task();
    let auto = |t: &Task, value: &str, provider: Option<Provider>, w: &mut Window| {
        execute(
            &dir,
            t,
            std::collections::BTreeMap::from([("Query".into(), value.to_owned())]),
            Options {
                anchor: Some(("label".into(), "Page".into())),
                repair: true,
                ..Default::default()
            },
            || Ok(provider.expect("must not contact model")),
            w,
            &|| false,
        )
        .unwrap()
    };
    let bad: Provider = serde_json::from_value(json!({"provider":"replay","actions":[{"op":"set_text","name":"Query","value":"tea"},{"op":"invoke","name":"Finish"}]})).unwrap();
    let mut wrong = Window::default();
    let r = auto(&t, "tea", Some(bad), &mut wrong);
    assert_eq!(r["error"], "skill_sequence_changed", "{r}");
    assert_eq!(wrong.actions.len(), 1);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let proposal = "{\"field\":\"Query\",\"value\":\"tea\"}\n{\"button\":\"Preview\"}";
    let (model, server) = discover(vec![proposal, "{\"button\":\"Finish\"}"]);
    let r = auto(&t, "tea", Some(model), &mut Window::default());
    server.join().unwrap();
    assert_eq!(r["skill_saved"], true, "{r}");
    assert_eq!(r["requests"], 2);
    t.allow.invoke.reverse();
    t.goal = "请把Query填为coffee，然后点击Preview，再点击Finish。".into();
    let mut replay = Window::default();
    let r = auto(&t, "coffee", None, &mut replay);
    assert_eq!(r["skill_mode"], "replay");
    assert_eq!(r["skill_match"], "form");
    assert_eq!(r["ok"], true);
    assert_eq!(r["requests"], 0);
    assert!(matches!(&replay.actions[0],Action::SetText{value,..} if value=="coffee"));
    let mut reversed = task();
    reversed.goal = "Fill Query with tea then Finish then Preview".into();
    let mut window = Window::default();
    let err = execute(
        &dir,
        &reversed,
        std::collections::BTreeMap::from([("Query".into(), "tea".into())]),
        Options {
            anchor: Some(("label".into(), "Page".into())),
            ..Default::default()
        },
        || Err::<Provider, _>("no_model"),
        &mut window,
        &|| false,
    )
    .unwrap_err();
    assert_eq!(err, "no_model");
    assert!(window.actions.is_empty());
    let mut ambiguous = Window {
        ambiguous: true,
        ..Default::default()
    };
    let r = auto(&t, "coffee", None, &mut ambiguous);
    assert_eq!(r["error"], "ambiguous_control");
    assert_eq!(ambiguous.actions.len(), 2);
    t.goal = t.goal.replace("coffee", "tea");
    let mut wrong = Window {
        changed_role: true,
        ..Default::default()
    };
    let bad: Provider = serde_json::from_value(json!({"provider":"replay","actions":[{"op":"set_text","name":"Query","value":"tea"},{"op":"invoke","name":"Finish"}]})).unwrap();
    let r = auto(&t, "tea", Some(bad), &mut wrong);
    assert_eq!(r["error"], "repair_action_changed", "{r}");
    assert_eq!(wrong.actions.len(), 1);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let mut changed = Window {
        changed_role: true,
        ..Default::default()
    };
    let (model, server) = discover(vec![proposal, "{\"button\":\"Finish\"}"]);
    let r = auto(&t, "tea", Some(model), &mut changed);
    server.join().unwrap();
    assert_eq!(r["skill_mode"], "repair");
    assert_eq!(r["skill_revision"], 2, "{r}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn delivery_reordering_duplicates_conflicts_and_gaps() {
    for (order, expected) in [
        (vec![1, 0, 0, 1, 2], None),
        (vec![0, 3, 1, 2], Some("conflicting_chunk")),
        (vec![0, 2], Some("incomplete_response")),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut r = BufReader::new(&conn);
            let mut n = 0;
            loop {
                let mut line = String::new();
                assert!(r.read_line(&mut line).unwrap() > 0);
                if let Some(v) = line.to_lowercase().strip_prefix("content-length: ") {
                    n = v.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            r.read_exact(&mut vec![0; n]).unwrap();
            let mut response = String::from(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for id in order {
                let text = match id {
                    0 => "{\"field\":\"Query\",\"value\":\"tea\"}\n",
                    1 => "{\"button\":\"Preview\"}\n",
                    2 => "",
                    _ => "changed",
                };
                let chunk = json!({"sequence_number":id%3,"choices":[{"delta":{"content":text},"finish_reason":if id==2{Some("stop")}else{None}}]});
                response.push_str(&format!("data: {chunk}\n\n"));
            }
            response.push_str("data: [DONE]\n\n");
            conn.write_all(response.as_bytes()).unwrap();
        });
        let mut model: Provider =
            serde_json::from_value(json!({"provider":"discover","model":"test","port":port}))
                .unwrap();
        let mut w = Window::default();
        let mut t = task();
        t.expect = Receipt::Control {
            name: "Finish".into(),
            role: Some("button".into()),
        };
        let r = run(&t, &mut model, &mut w, &|| false);
        server.join().unwrap();
        assert_eq!(r.error, expected);
        assert_eq!(w.actions.len(), if expected.is_none() { 2 } else { 1 });
    }
}
