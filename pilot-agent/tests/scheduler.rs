use pilot_agent::*;
use serde_json::json;
use std::{cell::Cell, collections::VecDeque};

fn task() -> Task {
    serde_json::from_str(include_str!("../examples/ticket.json")).unwrap()
}
fn submit() -> Action {
    Action::Invoke {
        name: "Verify".into(),
    }
}
fn fill() -> Action {
    Action::SetText {
        name: "Ticket number".into(),
        value: "827391".into(),
    }
}
fn replay(actions: Vec<Action>) -> model::Provider {
    model::Provider::Replay {
        actions: actions.into(),
    }
}

struct Mock {
    caps: Capabilities,
    writes: Vec<Action>,
    errors: VecDeque<&'static str>,
    reads: u32,
    receipt_reads: u32,
    handoff: bool,
    controls: Vec<Control>,
}
impl Default for Mock {
    fn default() -> Self {
        Self {
            caps: Capabilities {
                scope: Scope::Window,
                writable: true,
                images: false,
            },
            writes: vec![],
            errors: VecDeque::new(),
            reads: 0,
            receipt_reads: 0,
            handoff: false,
            controls: vec![
                Control {
                    name: "827391".into(),
                    role: "label".into(),
                    ..Default::default()
                },
                Control {
                    name: "Ticket number".into(),
                    actions: vec!["set_text".into()],
                    enabled: true,
                    ..Default::default()
                },
                Control {
                    name: "Verify".into(),
                    actions: vec!["invoke".into()],
                    enabled: true,
                    ..Default::default()
                },
            ],
        }
    }
}
impl Executor for Mock {
    fn capabilities(&self) -> Capabilities {
        self.caps
    }
    fn observe_receipt(&mut self, turn: u32) -> Result<Observation> {
        assert_eq!(self.writes.last(), Some(&submit()));
        self.receipt_reads += 1;
        self.observe(turn)
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        self.reads += 1;
        let mut controls = self.controls.clone();
        if self.writes.last() == Some(&submit()) {
            if self.reads == 3 {
                return Err("unstable_window");
            }
            controls.push(Control {
                name: "Verified".into(),
                role: "label".into(),
                ..Default::default()
            });
        }
        Ok(Observation {
            regions: Default::default(),
            turn,
            controls,
            width: 100,
            height: 100,
            png: Some("sensitive_image".into()),
        })
    }
    fn dispatch(&mut self, turn: u32, a: &Action) -> Result<()> {
        assert_eq!(turn, self.reads);
        self.writes.push(a.clone());
        match self.errors.pop_front() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
    fn handoff(&mut self) {
        self.handoff = true;
    }
}
#[test]
fn transient_read_and_independent_receipt() {
    let mut host = Mock::default();
    let result = run(
        &task(),
        &mut replay(vec![fill(), submit(), submit()]),
        &mut host,
        &|| false,
    );
    assert!(result.ok);
    assert_eq!(host.reads, 4);
    assert_eq!(host.receipt_reads, 2);
    assert_eq!(host.writes, [fill(), submit()]);
    let log = serde_json::to_string(&result).unwrap();
    assert!(!log.contains("827391") && !log.contains("sensitive_image") && !log.contains("Verify"));
}
#[test]
fn no_duplicate_writes_on_lost_receipt_or_focus_change() {
    for error in [
        "outcome_unknown",
        "stale_controls",
        "expired_frame",
        "unstable_window",
    ] {
        let mut host = Mock::default();
        host.errors.push_back(error);
        let r = run(
            &task(),
            &mut replay(vec![submit(), submit()]),
            &mut host,
            &|| false,
        );
        assert_eq!(r.error, Some(error));
        assert_eq!(host.writes, [submit()]);
    }
    let mut host = Mock::default();
    let r = run(
        &task(),
        &mut replay(vec![fill(), fill()]),
        &mut host,
        &|| false,
    );
    assert_eq!(r.error, Some("duplicate_action"));
    assert_eq!(host.writes, [fill()]);
}
#[test]
fn invalid_actions_do_not_reach_host() {
    let mut host = Mock::default();
    for a in [
        Action::Invoke {
            name: "Delete".into(),
        },
        Action::Click { x: 1, y: 1 },
        Action::SetText {
            name: "Ticket number".into(),
            value: "guessed".into(),
        },
    ] {
        assert!(!run(&task(), &mut replay(vec![a]), &mut host, &|| false).ok);
    }
    host.caps.writable = false;
    assert_eq!(
        run(&task(), &mut replay(vec![fill()]), &mut host, &|| false).error,
        Some("read_only")
    );
    host.caps.writable = true;
    host.controls.push(host.controls[2].clone());
    assert_eq!(
        run(&task(), &mut replay(vec![submit()]), &mut host, &|| false).error,
        Some("ambiguous_control")
    );
    host.caps.scope = Scope::Desktop;
    assert_eq!(
        run(&task(), &mut replay(vec![submit()]), &mut host, &|| false).error,
        Some("capability_mismatch")
    );
    assert!(host.writes.is_empty());
    for raw in [
        json!({"op":"shell"}),
        json!({"op":"invoke","name":"Verify","id":"secret"}),
    ] {
        assert!(serde_json::from_value::<Action>(raw).is_err());
    }
}
#[test]
fn stale_decisions_and_takeover() {
    struct Late<'a>(&'a Cell<bool>, bool);
    impl ModelProvider for Late<'_> {
        fn supports_images(&self) -> bool {
            false
        }
        fn decide(
            &mut self,
            _: &str,
            o: &Observation,
            _: &Grant,
            _: &[Action],
        ) -> Result<Decision> {
            assert!(o.png.is_none());
            self.0.set(self.1);
            Ok(Decision {
                turn: if self.1 { o.turn } else { o.turn - 1 },
                action: submit(),
            })
        }
    }
    for cancel in [false, true] {
        let mut host = Mock::default();
        let stopped = Cell::new(false);
        let r = run(&task(), &mut Late(&stopped, cancel), &mut host, &|| {
            stopped.get()
        });
        assert_eq!(
            r.error,
            Some(if cancel { "cancelled" } else { "expired_frame" })
        );
        assert_eq!(host.handoff, cancel);
        assert!(host.writes.is_empty());
    }
}
#[test]
fn receipt_role_disambiguates_windows_panes() {
    let mut host = Mock::default();
    for role in ["label", "pane"] {
        host.controls.push(Control {
            name: "Verified".into(),
            role: role.into(),
            ..Default::default()
        });
    }
    let mut task = task();
    assert_eq!(
        run(&task, &mut replay(vec![]), &mut host, &|| false).error,
        Some("ambiguous_receipt")
    );
    task.expect = Receipt::Control {
        name: "Verified".into(),
        role: Some("label".into()),
    };
    assert!(run(&task, &mut replay(vec![]), &mut host, &|| false).ok);
    assert!(host.writes.is_empty());
}

#[test]
fn click_requires_authorized_pixels_and_independent_color_change() {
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
    for (x, error) in [(0, "outside_scope"), (2, "out_of_bounds")] {
        assert_eq!(
            run(
                &t,
                &mut replay(vec![Action::Click { x, y: 0 }]),
                &mut canvas,
                &|| false
            )
            .error,
            Some(error)
        );
    }
    assert!(
        run(
            &t,
            &mut replay(vec![Action::Click { x: 1, y: 0 }]),
            &mut canvas,
            &|| false
        )
        .ok
    );
}

#[test]
fn listening_refreshes_observation_without_input() {
    let mut host = Mock::default();
    let result = run(
        &task(),
        &mut replay(vec![Action::Listen, Action::Listen, fill(), submit()]),
        &mut host,
        &|| false,
    );
    assert!(result.ok);
    assert_eq!(host.reads, 5);
    assert_eq!(host.writes, [fill(), submit()]);
}
