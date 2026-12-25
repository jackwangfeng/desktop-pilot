use pilot_agent::{model::Provider, skill::Skill, *};
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Default)]
struct Lab {
    scope: Option<Scope>,
    fields: Vec<&'static str>,
    writes: Vec<Action>,
    changed: bool,
    duplicate: bool,
    same_name: bool,
    preexisting: bool,
    failed: bool,
    alternate: bool,
    both: bool,
    dispatches: usize,
    early: bool,
}
impl Executor for Lab {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            scope: self.scope.unwrap_or(Scope::Socket),
            writable: true,
            images: false,
        }
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        let mut controls = vec![
            Control {
                name: if self.alternate { "Office" } else { "Room" }.into(),
                role: "heading".into(),
                ..Default::default()
            },
            Control {
                name: "Draft".into(),
                role: if self.changed { "other" } else { "entry" }.into(),
                enabled: true,
                actions: vec!["set_text".into()],
            },
            Control {
                name: "Preview".into(),
                role: "button".into(),
                enabled: true,
                actions: vec!["invoke".into()],
            },
        ];
        if self.same_name {
            controls[2].name = "Draft".into();
        }
        if self.both {
            controls.push(Control {
                name: "Office".into(),
                role: "heading".into(),
                ..Default::default()
            });
        }
        if self.duplicate {
            controls.push(controls[1].clone());
        }
        if !self.fields.is_empty() {
            let template = controls.remove(1);
            controls.extend(self.fields.iter().map(|name| Control {
                name: (*name).into(),
                ..template.clone()
            }));
        }
        if self.preexisting
            || self.writes.len() == self.fields.len().max(1) + 1
            || (self.early && self.writes.len() == 1)
        {
            controls.push(Control {
                name: "OK".into(),
                role: "status".into(),
                ..Default::default()
            });
        }
        Ok(Observation {
            turn,
            controls,
            ..Default::default()
        })
    }
    fn dispatch(&mut self, _: u32, action: &Action) -> Result<()> {
        self.dispatches += 1;
        if self.failed {
            return Err("outcome_unknown");
        }
        self.writes.push(action.clone());
        Ok(())
    }
    fn handoff(&mut self) {}
}
fn task() -> Task {
    serde_json::from_value(json!({"goal":"Draft private text","allow":{"set_text":["Draft"],"invoke":["Preview"]},"expect":{"name":"OK","role":"status"}})).unwrap()
}
fn teacher() -> Provider {
    serde_json::from_value(json!({"provider":"replay","actions":[{"op":"set_text","name":"Draft","value":"private text"},{"op":"invoke","name":"Preview"}]})).unwrap()
}
fn skill() -> Skill {
    Skill::new(&task(), Scope::Socket, "heading".into(), "Room".into()).unwrap()
}
fn trained() -> Skill {
    let mut learned = skill();
    let result = learned.learn(&task(), &mut teacher(), None, &mut Lab::default(), &|| {
        false
    });
    assert!(result.ok);
    let raw = serde_json::to_string(&learned).unwrap();
    assert!(!raw.contains("private text"));
    serde_json::from_str(&raw).unwrap()
}
fn values() -> BTreeMap<String, String> {
    BTreeMap::from([("Draft".into(), "private text".into())])
}
#[test]
fn failed_dispatch_discards_trace() {
    let mut learned = skill();
    let result = learned.learn(
        &task(),
        &mut teacher(),
        None,
        &mut Lab {
            failed: true,
            ..Default::default()
        },
        &|| false,
    );
    assert_eq!(result.error, Some("outcome_unknown"));
    assert_eq!(serde_json::to_value(&learned).unwrap()["steps"], json!([]));
}
#[test]
fn wrong_value_never_dispatched() {
    let mut lab = Lab::default();
    let wrong = BTreeMap::from([("Draft".into(), "private".into())]);
    let result = skill().learn(&task(), &mut teacher(), Some(&wrong), &mut lab, &|| false);
    assert_eq!(result.error, Some("skill_value_mismatch"));
    assert!(lab.writes.is_empty());
}
#[test]
fn validate_all_bindings_and_grants_before_replay() {
    let mut restricted = task();
    restricted.allow.invoke.clear();
    assert_eq!(
        trained().bind(&restricted, Scope::Socket, values()).err(),
        Some("outside_scope")
    );
    assert!(trained().bind(&task(), Scope::Window, values()).is_err());
    assert!(
        trained()
            .bind(&task(), Scope::Socket, BTreeMap::new())
            .is_err()
    );
    let mut extra = values();
    extra.insert("extra".into(), "private".into());
    assert!(trained().bind(&task(), Scope::Socket, extra).is_err());
    let mut altered = task();
    altered.goal = "different".into();
    assert!(trained().bind(&altered, Scope::Socket, values()).is_err());
    altered = task();
    altered.expect = Receipt::Control {
        name: "changed".into(),
        role: None,
    };
    assert!(trained().bind(&altered, Scope::Socket, values()).is_err());
}
#[test]
fn reject_role_drift_ambiguous_or_old_receipt() {
    for (mut lab, err) in [
        (
            Lab {
                changed: true,
                ..Default::default()
            },
            "skill_role_changed",
        ),
        (
            Lab {
                duplicate: true,
                ..Default::default()
            },
            "ambiguous_control",
        ),
        (
            Lab {
                preexisting: true,
                ..Default::default()
            },
            "unexpected_skill_receipt",
        ),
    ] {
        let mut player = trained().bind(&task(), Scope::Socket, values()).unwrap();
        assert_eq!(
            run(&task(), &mut player, &mut lab, &|| false).error,
            Some(err)
        );
        assert!(lab.writes.is_empty());
    }
}

use skill::catalog::{Options, execute};
use std::{fs, path::PathBuf};

struct Library(PathBuf);
impl Library {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pilot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn count(&self) -> usize {
        fs::read_dir(&self.0).unwrap().count()
    }
    fn train(&self) {
        let result = execute(
            &self.0,
            &task(),
            values(),
            Options::default(),
            || Ok(teacher()),
            &mut Lab::default(),
            &|| false,
        )
        .unwrap();
        assert_eq!(result["skill_saved"], true);
        assert_eq!(self.count(), 1);
    }
}
impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn offline() -> Result<Provider> {
    panic!("unexpected model invocation")
}

#[test]
fn choose_unique_page_and_parameterized_task() {
    let lib = Library::new();
    lib.train();
    let mut other = Lab {
        alternate: true,
        ..Default::default()
    };
    assert_eq!(
        execute(
            &lib.0,
            &task(),
            values(),
            Options::default(),
            offline,
            &mut other,
            &|| false
        )
        .unwrap_err(),
        "skill_anchor_changed"
    );
    assert_eq!(other.dispatches, 0);
    let opts = Options {
        anchor: Some(("heading".into(), "Office".into())),
        ..Default::default()
    };
    let result = execute(
        &lib.0,
        &task(),
        values(),
        opts,
        || Ok(teacher()),
        &mut other,
        &|| false,
    )
    .unwrap();
    assert_eq!(result["skill_saved"], true);
    assert_eq!(lib.count(), 2);
    let mut next = task();
    next.goal = "Draft 换个内容".into();
    let next_values = BTreeMap::from([("Draft".into(), "换个内容".into())]);
    for alternate in [false, true] {
        let mut lab = Lab {
            alternate,
            ..Default::default()
        };
        let out = execute(
            &lib.0,
            &next,
            next_values.clone(),
            Options::default(),
            offline,
            &mut lab,
            &|| false,
        )
        .unwrap();
        assert_eq!(out["skill_mode"], "replay");
        assert_eq!(
            lab.writes[0],
            Action::SetText {
                name: "Draft".into(),
                value: "换个内容".into()
            }
        );
    }
    let mut lab = Lab {
        both: true,
        ..Default::default()
    };
    assert_eq!(
        execute(
            &lib.0,
            &task(),
            values(),
            Options::default(),
            offline,
            &mut lab,
            &|| false
        )
        .unwrap_err(),
        "ambiguous_skill"
    );
    assert_eq!(lab.dispatches, 0);
    next.goal = "Different task 换个内容".into();
    assert_eq!(
        execute::<Provider>(
            &lib.0,
            &next,
            next_values,
            Options::default(),
            || Err("model_required"),
            &mut Lab::default(),
            &|| false
        )
        .unwrap_err(),
        "model_required"
    );
}

#[test]
fn failed_repair_never_replaces_verified_revision_or_retries() {
    let lib = Library::new();
    lib.train();
    let repair = || Options {
        repair: true,
        ..Default::default()
    };
    let mut lab = Lab {
        changed: true,
        ..Default::default()
    };
    assert_eq!(
        execute(
            &lib.0,
            &task(),
            values(),
            Options::default(),
            offline,
            &mut lab,
            &|| false
        )
        .unwrap_err(),
        "skill_layout_changed"
    );
    lab.duplicate = true;
    assert_eq!(
        execute(
            &lib.0,
            &task(),
            values(),
            repair(),
            offline,
            &mut lab,
            &|| false
        )
        .unwrap_err(),
        "ambiguous_control"
    );
    assert_eq!(lab.dispatches, 0);
    for failed in [true, false] {
        let mut lab = Lab {
            changed: true,
            failed,
            early: !failed,
            ..Default::default()
        };
        let out = execute(
            &lib.0,
            &task(),
            values(),
            repair(),
            || Ok(teacher()),
            &mut lab,
            &|| false,
        )
        .unwrap();
        assert_eq!(out["skill_mode"], "repair");
        assert_eq!(
            out["error"],
            if failed {
                "outcome_unknown"
            } else {
                "unexpected_skill_receipt"
            }
        );
        assert_eq!(lab.dispatches, 1);
        assert_eq!(lib.count(), 1);
    }
    let result = execute(
        &lib.0,
        &task(),
        values(),
        repair(),
        offline,
        &mut Lab::default(),
        &|| false,
    )
    .unwrap();
    assert_eq!(result["skill_revision"], 1);
    assert_eq!(result["ok"], true);
}

#[test]
fn same_name_field_and_button_learn_and_replay_by_action() {
    let mut task = task();
    task.allow.invoke = vec!["Draft".into()];
    let mut teacher: Provider = serde_json::from_value(json!({"provider":"replay","actions":[
        {"op":"set_text","name":"Draft","value":"private text"},{"op":"invoke","name":"Draft"}
    ]}))
    .unwrap();
    let mut learned = Skill::new(&task, Scope::Socket, "heading".into(), "Room".into()).unwrap();
    let lab = || Lab {
        same_name: true,
        ..Default::default()
    };
    let mut first = lab();
    assert!(
        learned
            .learn(&task, &mut teacher, None, &mut first, &|| false)
            .ok
    );
    let mut player = learned.bind(&task, Scope::Socket, values()).unwrap();
    let mut next = lab();
    assert!(run(&task, &mut player, &mut next, &|| false).ok);
    assert_eq!(first.writes, next.writes);
}

#[test]
fn translated_form_reuses_only_a_verified_action_with_fresh_bindings() {
    let lib = Library::new();
    let mut t = task();
    t.goal = "Fill Draft with private text then Preview".into();
    let learned = execute(
        &lib.0,
        &t,
        values(),
        Options::default(),
        || Ok(teacher()),
        &mut Lab::default(),
        &|| false,
    )
    .unwrap();
    assert_eq!(learned["skill_saved"], true);
    t.goal = "请把Draft填为全新内容，然后点击Preview。".into();
    let v = BTreeMap::from([("Draft".to_owned(), "全新内容".to_owned())]);
    let mut lab = Lab::default();
    let replay = execute(
        &lib.0,
        &t,
        v.clone(),
        Options::default(),
        offline,
        &mut lab,
        &|| false,
    )
    .unwrap();
    assert_eq!(replay["skill_match"], "form");
    assert_eq!(replay["skill_mode"], "replay");
    assert_eq!(replay["requests"], 0);
    assert_eq!(
        lab.writes,
        vec![
            Action::SetText {
                name: "Draft".into(),
                value: "全新内容".into()
            },
            Action::Invoke {
                name: "Preview".into()
            }
        ]
    );
    for goal in [
        "请把Draft填为全新内容，不要点击Preview。",
        "请把Draft填为全新内容，然后点击Preview两次。",
        "Only if approved, fill Draft with 全新内容 then Preview",
    ] {
        t.goal = goal.into();
        let mut lab = Lab::default();
        let error = execute(
            &lib.0,
            &t,
            v.clone(),
            Options::default(),
            || Err::<Provider, _>("no_model"),
            &mut lab,
            &|| false,
        )
        .unwrap_err();
        assert_eq!(error, "no_model");
        assert!(lab.writes.is_empty());
    }
}

#[test]
fn explicit_transfer_requires_scoped_target_and_checks_before_writing() {
    let lib = Library::new();
    let mut t = task();
    t.goal = "Fill Draft with private text then Preview".into();
    let mut app = Lab {
        scope: Some(Scope::Application([1; 32])),
        ..Default::default()
    };
    let learned = execute(
        &lib.0,
        &t,
        values(),
        Options::default(),
        || Ok(teacher()),
        &mut app,
        &|| false,
    )
    .unwrap();
    assert_eq!(learned["skill_saved"], true);
    let source = fs::read_dir(&lib.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let opts = || Options {
        transfer: Some(skill::catalog::Transfer {
            source: source.clone(),
            fields: vec![("Draft".into(), "Draft".into())],
        }),
        request_id: Some("transfer-test".into()),
        anchor: Some(("heading".into(), "Office".into())),
        ..Default::default()
    };
    let dest = || Lab {
        scope: Some(Scope::Web([2; 32])),
        alternate: true,
        ..Default::default()
    };
    let run =
        |options, lab: &mut Lab| execute(&lib.0, &t, values(), options, offline, lab, &|| false);
    for i in 0..9 {
        let mut lab = dest();
        let mut o = opts();
        match i {
            0 => lab.scope = None,
            1 => lab.changed = true,
            2 => lab.duplicate = true,
            3 => lab.alternate = false,
            4 => o.request_id = None,
            5 => o.repair = true,
            6 => o.transfer.as_mut().unwrap().fields.clear(),
            7 => o.transfer.as_mut().unwrap().fields[0].0 = "Wrong".into(),
            _ => o.anchor = None,
        }
        assert!(run(o, &mut lab).is_err(), "{i}");
        assert_eq!(lab.dispatches, 0);
    }
    let mut lab = dest();
    let result = run(opts(), &mut lab).unwrap();
    assert_eq!(result["skill_mode"], "transfer");
    assert_eq!(result["skill_saved"], true);
    assert_eq!(result["requests"], 0);
    assert_eq!(lab.dispatches, 2);
    assert_eq!(run(opts(), &mut dest()).unwrap_err(), "duplicate_request");
    let mut next = opts();
    next.request_id = Some("transfer-second".into());
    assert_eq!(run(next, &mut dest()).unwrap_err(), "skill_exists");
    assert_eq!(
        run(Options::default(), &mut dest()).unwrap()["skill_mode"],
        "replay"
    );
}

#[test]
fn early_receipt_cannot_seed_form_replay() {
    let lib = Library::new();
    let mut t = task();
    t.goal = "Fill Draft with private text then Preview".into();
    let mut lab = Lab {
        early: true,
        ..Default::default()
    };
    let r = execute(
        &lib.0,
        &t,
        values(),
        Options::default(),
        || Ok(teacher()),
        &mut lab,
        &|| false,
    )
    .unwrap();
    assert_eq!(r["error"], "unexpected_skill_receipt");
    assert_eq!(lab.dispatches, 1);
    assert_eq!(lib.count(), 0);
}

#[test]
fn automatic_transfer_never_guesses_or_falls_back() {
    let lib = Library::new();
    let mut t = task();
    t.goal = "Fill Draft with private text then Preview".into();
    let train = |id| {
        let mut app = Lab {
            scope: Some(Scope::Application([id; 32])),
            ..Default::default()
        };
        let r = execute(
            &lib.0,
            &t,
            values(),
            Options::default(),
            || Ok(teacher()),
            &mut app,
            &|| false,
        )
        .unwrap();
        assert_eq!(r["skill_saved"], true);
    };
    let opts = || Options {
        auto_transfer: true,
        anchor: Some(("heading".into(), "Room".into())),
        request_id: Some("auto-test1".into()),
        ..Default::default()
    };
    let dest = || Lab {
        scope: Some(Scope::Web([9; 32])),
        ..Default::default()
    };
    let run = |o, lab: &mut Lab| execute(&lib.0, &t, values(), o, offline, lab, &|| false);
    assert_eq!(run(opts(), &mut dest()).unwrap_err(), "no_matching_form");
    train(1);
    for i in 0..6 {
        let mut lab = dest();
        let mut o = opts();
        match i {
            0 => lab.changed = true,
            1 => lab.duplicate = true,
            2 => o.request_id = None,
            3 => lab.alternate = true,
            4 => o.repair = true,
            _ => lab.scope = None,
        }
        assert!(run(o, &mut lab).is_err());
        assert_eq!(lab.dispatches, 0);
    }
    train(2);
    let mut lab = dest();
    assert_eq!(run(opts(), &mut lab).unwrap_err(), "ambiguous_transfer");
    assert_eq!(lab.dispatches, 0);
    let file = fs::read_dir(&lib.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(file).unwrap();
    let result = run(opts(), &mut lab).unwrap();
    assert_eq!(result["automatic_transfer"], true);
    assert_eq!(result["skill_saved"], true);
    assert_eq!(lab.dispatches, 2);
    let mut o = opts();
    o.request_id = Some("auto-test2".into());
    assert_eq!(run(o, &mut dest()).unwrap()["skill_mode"], "replay");
}

#[test]
fn automatic_transfer_tracks_field_meaning_across_reordered_controls() {
    transfer_reordered("团队", None);
}

#[test]
fn operator_glossary_maps_nonstandard_labels() {
    transfer_reordered(
        "业务小组",
        Some(vec![vec!["业务小组".into(), "Team".into()]]),
    );
}

fn transfer_reordered(team: &'static str, field_aliases: Option<Vec<Vec<String>>>) {
    let lib = Library::new();
    let mut t = task();
    t.goal = "Team=Blue, Country=France, Preview".into();
    t.allow.set_text = vec!["Team".into(), "Country".into()];
    let v = BTreeMap::from([
        ("Team".into(), "Blue".into()),
        ("Country".into(), "France".into()),
    ]);
    let mut app = Lab {
        scope: Some(Scope::Application([8; 32])),
        fields: vec!["Team", "Country"],
        ..Default::default()
    };
    let model: Provider = serde_json::from_value(json!({"provider":"replay","actions":[
        {"op":"set_text","name":"Team","value":"Blue"},
        {"op":"set_text","name":"Country","value":"France"},
        {"op":"invoke","name":"Preview"}]}))
    .unwrap();
    let r = execute(
        &lib.0,
        &t,
        v,
        Options::default(),
        || Ok(model),
        &mut app,
        &|| false,
    )
    .unwrap();
    assert_eq!(r["skill_saved"], true);
    let mut web = Lab {
        scope: Some(Scope::Web([2; 32])),
        fields: vec!["国家", team],
        ..Default::default()
    };
    t.goal = format!("请把国家填为日本，{team}设为红队，然后点击Preview。");
    t.allow.set_text = vec!["国家".into(), team.into()];
    let v = BTreeMap::from([("国家".into(), "日本".into()), (team.into(), "红队".into())]);
    let opts = Options {
        auto_transfer: true,
        field_aliases,
        anchor: Some(("heading".into(), "Room".into())),
        request_id: Some("two-fields".into()),
        ..Default::default()
    };
    let r = execute(&lib.0, &t, v, opts, offline, &mut web, &|| false).unwrap();
    assert_eq!(r["automatic_transfer"], true);
    assert_eq!(
        web.writes,
        vec![
            Action::SetText {
                name: team.into(),
                value: "红队".into()
            },
            Action::SetText {
                name: "国家".into(),
                value: "日本".into()
            },
            Action::Invoke {
                name: "Preview".into()
            }
        ]
    );
}
