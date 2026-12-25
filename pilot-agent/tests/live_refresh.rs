//! A reply arriving faster than the periodic refresh must still be checked.
use pilot_agent::*;

struct Fast;

impl ModelProvider for Fast {
    fn supports_images(&self) -> bool {
        true
    }
    fn live_vision(&self) -> bool {
        true
    }
    fn decide(&mut self, _: &str, obs: &Observation, _: &Grant, _: &[Action]) -> Result<Decision> {
        Ok(Decision {
            turn: obs.turn,
            action: Action::Invoke {
                name: "Apply".into(),
            },
        })
    }
}

#[derive(Default)]
struct Changing(usize);

impl Executor for Changing {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            scope: Scope::Window,
            writable: true,
            images: true,
        }
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        self.0 += 1;
        Ok(Observation {
            turn,
            controls: vec![Control {
                name: "Apply".into(),
                role: "button".into(),
                enabled: true,
                actions: vec!["invoke".into()],
            }],
            png: Some(self.0.to_string()),
            ..Default::default()
        })
    }
    fn dispatch(&mut self, _: u32, _: &Action) -> Result<()> {
        panic!("stale action reached dispatch")
    }
    fn handoff(&mut self) {}
}

#[test]
fn fast_answer_still_requires_fresh_pixels() {
    let task: Task = serde_json::from_str(
        r#"{"goal":"Apply","allow":{"invoke":["Apply"]},"expect":{"name":"Done"}}"#,
    )
    .unwrap();
    let mut host = Changing::default();
    let result = run(&task, &mut Fast, &mut host, &|| false);
    assert_eq!(result.error, Some("screen_unstable"));
    assert_eq!(host.0, 12);
}

#[derive(Default)]
struct Settles {
    reads: usize,
    writes: usize,
}

impl Executor for Settles {
    fn capabilities(&self) -> Capabilities {
        Changing::default().capabilities()
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        self.reads += 1;
        let mut obs = Changing(self.reads.min(2)).observe(turn)?;
        obs.controls.push(Control {
            name: "Panel".into(),
            role: "label".into(),
            enabled: true,
            ..Default::default()
        });
        if self.writes > 0 {
            obs.controls.push(Control {
                name: "Done".into(),
                role: "label".into(),
                enabled: true,
                ..Default::default()
            });
        }
        Ok(obs)
    }
    fn dispatch(&mut self, turn: u32, _: &Action) -> Result<()> {
        assert_eq!(turn, 2);
        self.writes += 1;
        Ok(())
    }
    fn handoff(&mut self) {}
}

#[test]
fn stale_proposal_never_enters_a_saved_skill() {
    let task: Task = serde_json::from_str(
        r#"{"goal":"Apply","allow":{"invoke":["Apply"]},"expect":{"name":"Done"}}"#,
    )
    .unwrap();
    let mut host = Settles::default();
    let mut skill =
        skill::Skill::new(&task, Scope::Window, "label".into(), "Panel".into()).unwrap();
    let result = skill.learn(&task, &mut Fast, None, &mut host, &|| false);
    assert!(result.ok, "{:?}", result.error);
    assert_eq!(host.writes, 1);
    assert_eq!(
        serde_json::to_value(skill).unwrap()["steps"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn only_pre_action_pixel_rejection_can_replan() {
    struct Stream;
    impl ModelProvider for Stream {
        fn continuous(&self) -> bool {
            true
        }
        fn live_vision(&self) -> bool {
            true
        }
        fn supports_images(&self) -> bool {
            true
        }
        fn decide(
            &mut self,
            goal: &str,
            obs: &Observation,
            grant: &Grant,
            history: &[Action],
        ) -> Result<Decision> {
            assert!(history.is_empty());
            Fast.decide(goal, obs, grant, history)
        }
    }
    struct Reject(&'static str, Vec<u32>);
    impl Executor for Reject {
        fn capabilities(&self) -> Capabilities {
            Changing::default().capabilities()
        }
        fn observe(&mut self, turn: u32) -> Result<Observation> {
            Changing(0).observe(turn)
        }
        fn dispatch(&mut self, turn: u32, _: &Action) -> Result<()> {
            self.1.push(turn);
            Err(self.0)
        }
        fn handoff(&mut self) {}
    }
    let task: Task = serde_json::from_str(
        r#"{"goal":"Apply","allow":{"invoke":["Apply"]},"expect":{"name":"Done"}}"#,
    )
    .unwrap();
    for error in ["stale_image", "outcome_unknown"] {
        let mut host = Reject(error, Vec::new());
        let result = run(&task, &mut Stream, &mut host, &|| false);
        assert_eq!(result.error, Some(error));
        if cfg!(target_os = "macos") && error == "stale_image" {
            assert_eq!(host.1, [1, 2, 3]);
        } else {
            assert_eq!(host.1, [1]);
        }
    }
}

// The second capture replaces an obsolete proposal. Reuse that capture for
// planning, but still require the live provider's pre-dispatch check.
struct Carry {
    host: Settles,
    expired: bool,
    promoted: usize,
}
impl Executor for Carry {
    fn capabilities(&self) -> Capabilities {
        self.host.capabilities()
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        if self.host.reads == 1 {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        self.host.observe(turn)
    }
    fn carry_poll(&mut self, turn: u32) -> bool {
        assert_eq!(turn, 1);
        self.promoted += 1;
        true
    }
    fn lease_started(&self) -> Option<std::time::Instant> {
        self.expired
            .then(|| std::time::Instant::now() - std::time::Duration::from_secs(16))
    }
    fn dispatch(&mut self, turn: u32, a: &Action) -> Result<()> {
        assert_eq!(self.host.reads, 3);
        self.host.dispatch(turn, a)
    }
    fn handoff(&mut self) {}
}
#[test]
fn changed_poll_reuses_only_the_fresh_frame_and_preserves_expiry() {
    let task: Task = serde_json::from_str(
        r#"{"goal":"Apply","allow":{"invoke":["Apply"]},"expect":{"name":"Done"}}"#,
    )
    .unwrap();
    for expired in [false, true] {
        let mut host = Carry {
            host: Default::default(),
            expired,
            promoted: 0,
        };
        let outcome = run(&task, &mut Fast, &mut host, &|| false);
        assert_eq!(outcome.error, expired.then_some("expired_frame"));
        assert_eq!(host.promoted, 1);
        assert_eq!(host.host.writes, usize::from(!expired));
        let steps = serde_json::to_value(outcome.steps).unwrap();
        assert_eq!(steps[0]["carried_poll"], true);
        assert!(steps[0]["poll_ms"].as_u64().unwrap() >= 8);
        assert_eq!(steps[1]["observe_ms"], 0);
        assert_eq!(steps[1]["polls"], 1);
    }
}
