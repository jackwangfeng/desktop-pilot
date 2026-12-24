use pilot_agent::{model::Provider, *};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

fn mock(replies: Vec<Value>, delay: Duration) -> (Provider, thread::JoinHandle<usize>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let mut reviews = 0;
        server.set_nonblocking(true).unwrap();
        for reply in replies {
            let start = Instant::now();
            let mut conn = loop {
                if let Ok((c, _)) = server.accept() {
                    break c;
                }
                assert!(start.elapsed() < Duration::from_secs(3), "missing request");
                thread::sleep(Duration::from_millis(1));
            };
            conn.set_nonblocking(false).unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&conn);
            let mut len = 0;
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if let Some(n) = line.to_lowercase().strip_prefix("content-length: ") {
                    len = n.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut bytes = vec![0; len];
            reader.read_exact(&mut bytes).unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["stream"], true);
            if body["chat_template_kwargs"]["enable_thinking"] == true {
                assert_eq!(body["reasoning_effort"], "low");
                reviews += 1;
            }
            let mut output = String::from(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for action in reply.as_array().unwrap() {
                let text = format!("{action}\n");
                for piece in [&text[..2], &text[2..]] {
                    let chunk = json!({"choices":[{"delta":{"content":piece}}]});
                    output += &format!("data: {chunk}\n\n");
                }
            }
            output += "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
            thread::sleep(delay);
            let _ = conn.write_all(output.as_bytes());
        }
        reviews
    });
    (
        serde_json::from_value(json!({"provider":"adaptive","port":port,"model":"test"})).unwrap(),
        handle,
    )
}

#[derive(Default)]
struct Window {
    actions: Vec<Action>,
    reads: usize,
    change: bool,
    handoff: bool,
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
        self.reads += 1;
        let mut controls = vec![];
        for (name, op) in [
            ("City", "set_text"),
            ("Team", "set_text"),
            ("Apply", "invoke"),
        ] {
            controls.push(Control {
                name: name.into(),
                enabled: true,
                role: if op == "invoke" { "button" } else { "text" }.into(),
                actions: vec![op.into()],
            });
        }
        if matches!(self.actions.last(), Some(Action::Invoke { .. }))
            || (self.change && self.reads > 1)
        {
            controls.push(Control {
                name: "Completed".into(),
                role: "label".into(),
                ..Default::default()
            });
        }
        Ok(Observation {
            turn,
            controls,
            ..Default::default()
        })
    }
    fn dispatch(&mut self, _: u32, a: &Action) -> Result<()> {
        self.actions.push(a.clone());
        Ok(())
    }
    fn handoff(&mut self) {
        self.handoff = true
    }
}
fn task() -> Task {
    serde_json::from_value(json!({"goal":"Fill Rome and Hazel then Apply","allow":{"set_text":["City","Team"],"invoke":["Apply"]},"expect":{"name":"Completed","role":"label"}})).unwrap()
}

#[test]
fn independent_cases() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("adaptive_cases.json")).unwrap();
    assert_eq!(cases.len(), 28);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let replies = case["replies"].as_array().unwrap();
        let (mut model, server) = mock(replies.clone(), Duration::ZERO);
        let mut window = Window::default();
        let result = run(&task(), &mut model, &mut window, &|| false);
        assert_eq!(
            json!(window.actions),
            case["expected"],
            "{name}: {:?}",
            result.error
        );
        assert_eq!(result.ok, case["ok"], "{name}: {:?}", result.error);
        assert_eq!(model.form_stats().unwrap().0, replies.len(), "{name}");
        assert_eq!(server.join().unwrap(), case["reviews"], "{name}");
    }
}
#[test]
fn stale_output_is_discarded() {
    let (mut model, server) = mock(
        vec![json!([{"op":"invoke","name":"Apply"}])],
        Duration::from_millis(350),
    );
    let mut window = Window {
        change: true,
        ..Default::default()
    };
    let result = run(&task(), &mut model, &mut window, &|| false);
    assert_eq!(result.error, Some("already_satisfied"));
    assert!(window.actions.is_empty());
    assert!(window.reads >= 3);
    server.join().unwrap();
}
#[test]
fn cancellation_interrupts_blocked_inference() {
    let (mut model, server) = mock(
        vec![json!([{"op":"invoke","name":"Apply"}])],
        Duration::from_secs(1),
    );
    let mut window = Window::default();
    let start = Instant::now();
    let result = run(&task(), &mut model, &mut window, &|| {
        start.elapsed() > Duration::from_millis(100)
    });
    assert_eq!(result.error, Some("cancelled"));
    assert!(start.elapsed() < Duration::from_millis(700));
    assert!(window.handoff && window.actions.is_empty());
    server.join().unwrap();
}

#[test]
fn visual_proposals_respect_rect_and_wait_for_pixel_receipt() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    struct Canvas(bool);
    impl Executor for Canvas {
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                scope: Scope::Desktop,
                writable: true,
                images: true,
            }
        }
        fn observe(&mut self, turn: u32) -> Result<Observation> {
            let mut png = Vec::new();
            let mut encoder = png::Encoder::new(&mut png, 2, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[255, 0, 0, 0, if self.0 { 255 } else { 0 }, 0])
                .unwrap();
            Ok(Observation {
                width: 2,
                height: 1,
                turn,
                png: Some(STANDARD.encode(png)),
                ..Default::default()
            })
        }
        fn dispatch(&mut self, _: u32, a: &Action) -> Result<()> {
            assert_eq!(a, &Action::Click { x: 1, y: 0 });
            assert!(!self.0);
            self.0 = true;
            Ok(())
        }
        fn handoff(&mut self) {}
    }
    let t:Task=serde_json::from_value(json!({"goal":"Click the right pixel","allow":{"click_rect":[1,0,1,1]},"expect":{"x":1,"y":0,"rgb":[0,255,0]}})).unwrap();
    let mut canvas = Canvas(false);

    for x in [0, 1] {
        let (mut model, server) = mock(vec![json!([{"op":"click","x":x,"y":0}])], Duration::ZERO);
        let result = run(&t, &mut model, &mut canvas, &|| false);
        assert_eq!(result.ok, x == 1);
        assert_eq!(canvas.0, x == 1);
        server.join().unwrap();
    }
}
#[test]
fn ignoring_a_failed_poll_cannot_commit_stale_input() {
    struct Stale;
    impl ModelProvider for Stale {
        fn supports_images(&self) -> bool {
            true
        }
        fn decide(
            &mut self,
            _: &str,
            _: &Observation,
            _: &Grant,
            _: &[Action],
        ) -> Result<Decision> {
            unreachable!()
        }
        fn decide_live(
            &mut self,
            _: &str,
            obs: &Observation,
            _: &Grant,
            _: &[Action],
            poll: &mut dyn FnMut() -> Result<()>,
        ) -> Result<Decision> {
            thread::sleep(Duration::from_millis(165));
            let _ = poll();
            Ok(Decision {
                turn: obs.turn,
                action: Action::Invoke {
                    name: "Apply".into(),
                },
            })
        }
    }
    let mut window = Window {
        change: true,
        ..Default::default()
    };
    let result = run(&task(), &mut Stale, &mut window, &|| false);
    assert!(result.ok);
    assert!(window.actions.is_empty());
}
