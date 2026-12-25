//! Exercise both skill discovery and dispatch. The planner is unavailable after learning.
use pilot_agent::{
    model::Provider,
    skill::catalog::{Options, execute},
    *,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf};

struct Library(PathBuf);
impl Library {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "dp-semantic-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Form {
    scope: Scope,
    names: [&'static str; 2],
    writes: Vec<Action>,
}

impl Executor for Form {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            scope: self.scope,
            writable: true,
            images: false,
        }
    }
    fn observe(&mut self, turn: u32) -> Result<Observation> {
        let mut controls = vec![
            Control {
                role: "heading".into(),
                name: "Shipping".into(),
                ..Default::default()
            },
            Control {
                role: "button".into(),
                name: "Check".into(),
                enabled: true,
                actions: vec!["invoke".into()],
            },
        ];
        for n in self.names {
            controls.push(Control {
                role: "text".into(),
                name: n.into(),
                enabled: true,
                actions: vec!["set_text".into()],
            });
        }
        if matches!(self.writes.last(), Some(Action::Invoke { .. })) {
            controls.push(Control {
                role: "status".into(),
                name: "Checked".into(),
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
        self.writes.push(action.clone());
        Ok(())
    }
    fn handoff(&mut self) {}
}

type Values = BTreeMap<String, String>;

fn task(goal: &str, values: &Values) -> Task {
    Task {
        goal: format!(
            "{}\nSet fields exactly as specified in {} then invoke \"Check\".",
            goal,
            json!(values)
        ),
        allow: Grant {
            set_text: values.keys().cloned().collect(),
            invoke: vec!["Check".into()],
            click_rect: None,
        },
        expect: Receipt::Control {
            name: "Checked".into(),
            role: Some("status".into()),
        },
    }
}

fn train(lib: &Library) {
    let mut app = Form {
        scope: Scope::Application([5; 32]),
        names: ["Email", "Company"],
        writes: vec![],
    };
    let values = Values::from([
        ("Email".into(), "one@example.com".into()),
        ("Company".into(), "Union".into()),
    ]);
    let t = task(
        "Fill Company with Union and Email=one@example.com, then press Check.",
        &values,
    );
    let provider: Provider = serde_json::from_value(json!({"provider":"replay","actions":[
        {"op":"set_text","name":"Company","value":"Union"},
        {"op":"set_text","name":"Email","value":"one@example.com"},
        {"op":"invoke","name":"Check"}
    ]}))
    .unwrap();
    let r = execute(
        &lib.0,
        &t,
        values,
        Options::default(),
        || Ok(provider),
        &mut app,
        &|| false,
    )
    .unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["skill_saved"], true);
    assert_eq!(r["skill_match"], "form");
}

fn replay(
    lib: &Library,
    t: &Task,
    values: Values,
    form: &mut Form,
    options: Options,
) -> Result<Value> {
    execute::<Provider>(
        &lib.0,
        t,
        values,
        options,
        || Err("no_planner"),
        form,
        &|| false,
    )
}

#[test]
fn delegated_paraphrases_rebind_from_current_task() {
    let lib = Library::new();
    train(&lib);
    let mut app = Form {
        scope: Scope::Application([5; 32]),
        names: ["Company", "Email"],
        writes: vec![],
    };
    let values = Values::from([
        ("Email".into(), "fresh@example.org".into()),
        ("Company".into(), "Fennel, Inc".into()),
    ]);
    for text in [
        r#"Enter "fresh@example.org" into 'Email'; set "Company" to "Fennel, Inc"; then click "Check" once."#,
        "请在「Email」里输入“fresh@example.org”，把Company填成「Fennel, Inc」，最后点击“Check”。",
        "请将Company设为Fennel, Inc；在Email中填入fresh@example.org；然后按下Check。",
    ] {
        app.writes.clear();
        let t = task(text, &values);
        let r = replay(&lib, &t, values.clone(), &mut app, Options::default()).unwrap();
        assert_eq!(r["skill_mode"], "replay", "{text}");
        assert_eq!(r["requests"], 0);
        assert_eq!(
            app.writes,
            vec![
                Action::SetText {
                    name: "Company".into(),
                    value: "Fennel, Inc".into()
                },
                Action::SetText {
                    name: "Email".into(),
                    value: "fresh@example.org".into()
                },
                Action::Invoke {
                    name: "Check".into()
                },
            ]
        );
    }
}

#[test]
fn suffix_is_never_used_as_evidence_of_user_intent() {
    let lib = Library::new();
    train(&lib);
    let mut app = Form {
        scope: Scope::Application([5; 32]),
        names: ["Company", "Email"],
        writes: vec![],
    };
    let values = Values::from([
        ("Email".into(), "two@example.io".into()),
        ("Company".into(), "Aspen".into()),
    ]);
    let goal = "Company=Aspen, Email=two@example.io, Check";
    let good = task(goal, &values);
    let mut rejected = vec![
        good.goal.replace("\"Check\".", "\"Pay\"."),
        good.goal.replace("\"Aspen\"", "\"Pine\""),
        good.goal.replace("Email\":", "Other\":"),
        format!("{} If authorized", good.goal),
        format!("{}\n{}", good.goal, good.goal),
    ];
    for text in [
        "Company=two@example.io, Email=Aspen, Check",
        "Company=Aspen, Email=two@example.io",
        "Company=Aspen, Email=two@example.io, don't Check",
        "Company=Aspen, Email=two@example.io, Check twice",
        "按页面信息填好，如已确认才点击Check。",
        "请在Company中填入Aspen，Email=two@example.io，最后不要点击Check。",
        "Company=‘Aspen”, Email=two@example.io, Check",
        "Company=Aspenand Email=two@example.io, Check",
        "Company=Aspen, Email=two@example.io, Checkonce",
    ] {
        rejected.push(task(text, &values).goal);
    }
    for text in rejected {
        let mut t = task(goal, &values);
        t.goal = text;
        assert_eq!(
            replay(&lib, &t, values.clone(), &mut app, Options::default()).unwrap_err(),
            "no_planner",
            "{}",
            t.goal
        );
        assert!(app.writes.is_empty());
    }
}

#[test]
fn changed_origin_requires_opt_in_and_strict_concept_mapping() {
    let lib = Library::new();
    train(&lib);
    let mut web = Form {
        scope: Scope::Web([7; 32]),
        names: ["邮箱", "公司"],
        writes: vec![],
    };
    let opts = || Options {
        auto_transfer: true,
        anchor: Some(("heading".into(), "Shipping".into())),
        request_id: Some("web-test-123".into()),
        ..Default::default()
    };
    for name in ["Billing Email", "邮箱"] {
        let values = Values::from([
            (name.into(), "new@example.org".into()),
            ("公司".into(), "青禾".into()),
        ]);
        let t = task(
            &format!("请在「{name}」中输入“new@example.org”，将公司填写为青禾，最后点击“Check”。"),
            &values,
        );
        assert_eq!(
            replay(&lib, &t, values.clone(), &mut web, Options::default()).unwrap_err(),
            "no_planner"
        );
        assert!(web.writes.is_empty());
        let r = replay(&lib, &t, values, &mut web, opts());
        if name == "Billing Email" {
            assert_eq!(r.unwrap_err(), "no_matching_form");
            assert!(web.writes.is_empty());
        } else {
            let r = r.unwrap();
            assert_eq!(r["automatic_transfer"], true);
            assert_eq!(r["ok"], true);
            assert_eq!(
                web.writes,
                vec![
                    Action::SetText {
                        name: "公司".into(),
                        value: "青禾".into()
                    },
                    Action::SetText {
                        name: "邮箱".into(),
                        value: "new@example.org".into()
                    },
                    Action::Invoke {
                        name: "Check".into()
                    },
                ]
            );
        }
    }
}
