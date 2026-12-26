//! The caller plans. This worker serializes a bounded set of control actions
//! and reuses the single-action checks without calling a model.
use super::*;

pub(super) fn complete_table(rows: &Value) -> bool {
    rows.as_array()
        .is_some_and(|r| !r.iter().any(|v| v["partial"] == true))
}
pub(super) fn named(rows: &Value, name: &str) -> usize {
    rows.as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["name"] == name)
        .count()
}

pub(super) fn target<'a>(rows: &'a Value, step: &Value) -> Option<&'a Value> {
    let mut hits = rows.as_array()?.iter().filter(|r| r["id"] == step["id"]);
    let row = hits.next()?;
    (hits.next().is_none()
        && row["enabled"] == true
        && row["actions"].as_array()?.contains(&step["action"]))
    .then_some(row)
}

// Ignore only table-wide metadata for a target whose native identity was
// rechecked by the host. In particular keep the slot, rect and action list.
pub(super) fn same_bound_target(before: &Value, after: &Value, step: &Value) -> bool {
    let key = |rows: &Value| -> Option<Value> {
        let mut row = target(rows, step)?.clone();
        if row["web"] != true
            || row["binding"].as_u64()? == 0
            || !row["revision"].is_u64()
            || !row["frame_rect"].is_array()
        {
            return None;
        }
        let fields = row.as_object_mut()?;
        fields.remove("revision");
        fields.remove("control_next");
        Some(row)
    };
    matches!((key(before),key(after)),(Some(a),Some(b)) if a==b)
}

pub(super) fn matches_step(before: &Value, after: &Value, step: &Value) -> bool {
    target(before, step).is_some_and(|old| Some(old) == target(after, step))
        || same_bound_target(before, after, step)
}

// IDs in this summary belong only to the explicitly indicated observation.
// Avoid copying any entered text or removed labels into a receipt.
fn changes(old: &Value, new: &Value) -> Value {
    let before = old.as_array().map_or(&[][..], Vec::as_slice);
    let after = new.as_array().map_or(&[][..], Vec::as_slice);
    let mut added = vec![];
    let mut changed = vec![];
    for row in after {
        match before.iter().find(|r| r["id"] == row["id"]) {
            None => added.push(&row["id"]),
            Some(r) if r != row => changed.push(&row["id"]),
            _ => (),
        }
    }
    let removed = before
        .iter()
        .filter(|r| !after.iter().any(|a| a["id"] == r["id"]))
        .count();
    json!({"added_ids":added,"changed_ids":changed,"removed_count":removed})
}

pub(super) fn validate(q: &Value, prior: &Lease) -> Result<(), &'static str> {
    if !prior.writable {
        return Err("read_only");
    }
    if q["view"] != prior.token {
        return Err("view_mismatch");
    }
    let steps = q["steps"].as_array().ok_or("invalid_flow")?;
    if !(1..=8).contains(&steps.len())
        || q.as_object()
            .unwrap()
            .keys()
            .any(|k| !matches!(k.as_str(), "op" | "view" | "steps" | "expect"))
    {
        return Err("invalid_flow");
    }
    validate_expect(q, prior)?;
    validate_steps(steps, &prior.controls)
}

pub(super) fn validate_expect(q: &Value, prior: &Lease) -> Result<(), &'static str> {
    if let Some(v) = q.get("expect") {
        let name = v
            .as_str()
            .filter(|n| !n.trim().is_empty() && n.chars().count() <= 256)
            .ok_or("invalid_expect")?;
        if !complete_table(&prior.controls) {
            return Err("incomplete_controls");
        }
        if named(&prior.controls, name) != 0 {
            return Err("expect_already_visible");
        }
    }
    Ok(())
}

pub(super) fn validate_steps(steps: &[Value], controls: &Value) -> Result<(), &'static str> {
    if !(1..=8).contains(&steps.len()) {
        return Err("invalid_flow");
    }
    for (idx, step) in steps.iter().enumerate() {
        let id = step["id"].as_str().ok_or("invalid_control")?;
        if steps[..idx].iter().any(|s| s["id"] == id) {
            return Err("repeated_control");
        }
        let fields = step.as_object().ok_or("invalid_flow")?;
        match step["action"].as_str() {
            Some("invoke") if fields.len() == 2 => (),
            Some("set_text")
                if fields.len() == 3
                    && step["value"].as_str().is_some_and(|s| {
                        !s.is_empty()
                            && s.chars().count() <= 256
                            && !s.chars().any(char::is_control)
                    }) =>
            {
                ()
            }
            _ => return Err("invalid_flow"),
        }
        target(controls, step).ok_or("invalid_control")?;
    }
    Ok(())
}

impl State {
    pub(super) fn flow(&mut self, q: Value) -> Value {
        let Some(prior) = self.view.as_ref() else {
            return fail("observe_first");
        };
        if let Err(e) = validate(&q, prior) {
            let rejected = q["steps"]
                .as_array()
                .filter(|_| matches!(e, "invalid_control" | "repeated_control" | "invalid_flow"))
                .and_then(|steps| {
                    steps
                        .iter()
                        .take(8)
                        .enumerate()
                        .find(|(i, _)| validate_steps(&steps[..=*i], &prior.controls) == Err(e))
                })
                .map(|(i, step)| {
                    (
                        i + 1,
                        failure::control_reason(&prior.controls, &step["id"], &step["action"]),
                    )
                });
            // Invalid input must not end a guide or leave an old view live.
            let mut shot = self.command(json!({"op":"look"}));
            shot["ok"] = json!(false);
            shot["error"] = json!(e);
            shot["dispatched"] = json!(false);
            shot["completed"] = json!(0);
            if let Some((step, reason)) = rejected {
                shot["failed_step"] = json!(step);
                if e == "invalid_control" {
                    shot["control_reason"] = json!(reason);
                }
            }
            return shot;
        }
        let original = prior.controls.clone();
        let epoch = prior.focus_epoch;
        let bounds = prior.browser_rect;
        let started = Instant::now();
        let mut shot = Value::Null;
        let mut done = Vec::new();
        let mut error = None;
        for step in q["steps"].as_array().unwrap() {
            let Some(view) = self.view.as_ref() else {
                error = Some("view_invalidated");
                break;
            };
            if started.elapsed() >= Duration::from_secs(20) {
                error = Some("flow_timeout");
                break;
            }
            // A new observation never grants authority over a different row
            // that happens to have the same frame-local alias.
            if view.focus_epoch != epoch
                || view.browser_rect != bounds
                || !view.writable
                || !matches_step(&original, &view.controls, step)
            {
                error = Some("stale_controls");
                break;
            }
            let mut act = step.clone();
            act["op"] = json!("act");
            act["view"] = json!(view.token);
            shot = self.execute_command(act);
            if shot["dispatched"] == true {
                done.push(json!({"action":step["action"],"id":step["id"]}));
            }
            if shot["ok"] != true || shot["dispatched"] != true || shot["outcome_unknown"] == true {
                break;
            }
            if shot["reconnected"] == true || shot["writable"] != true {
                error = Some("session_changed");
                break;
            }
        }
        let complete = done.len() == q["steps"].as_array().unwrap().len();
        if error.is_none()
            && complete
            && shot["ok"] == true
            && let Some(name) = q["expect"].as_str()
        {
            // Only retry observations. A click is never repeated.
            for _ in 0..4 {
                if named(&shot["controls"], name) != 0
                    || started.elapsed() >= Duration::from_secs(20)
                {
                    break;
                }
                thread::sleep(Duration::from_millis(200));
                shot = self.command(json!({"op":"look"}));
                if shot["ok"] != true || shot["reconnected"] == true || shot["writable"] != true {
                    error = Some("session_changed");
                    break;
                }
            }
            if error.is_none()
                && (!complete_table(&shot["controls"]) || named(&shot["controls"], name) != 1)
            {
                shot["receipt_evidence"] = json!(failure::receipt_evidence(&shot, name));
                error = Some("receipt_missing")
            }
        }
        if let Some(e) = error {
            shot["ok"] = json!(false);
            shot["error"] = json!(e);
        }
        if !complete
            && shot["ok"] != true
            && (error.is_some() || shot["dispatched"] != true)
            && error != Some("session_changed")
        {
            shot["failed_step"] = json!(done.len() + 1);
        }
        shot["verified"] = json!(shot["ok"] == true && complete && q["expect"].is_string());
        shot["completed"] = json!(done.len());
        shot["actions"] = json!(done);
        if shot["controls"].is_array() {
            shot["control_changes"] = changes(&original, &shot["controls"]);
        }
        if !done.is_empty() {
            shot["dispatched"] = json!(true);
        }
        if shot["ok"] != true {
            shot["next"] = json!(
                "Stopped. Inspect completed actions and the latest view. Never replay the flow."
            );
        }
        shot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    pub(super) fn fixture(replace: bool) -> (State, Arc<AtomicUsize>) {
        fixture_hook(replace, || {})
    }
    pub(super) fn fixture_hook(
        replace: bool,
        mut hook: impl FnMut() + Send + 'static,
    ) -> (State, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let sent = count.clone();
        let mut seq = 0;
        let agent = Agent::local(move |q| {
            seq += 1;
            hook();
            if let Some(events) = q.get("input") {
                let n = sent.fetch_add(1, Ordering::SeqCst);
                assert_eq!(events.as_array().unwrap().len(), 1);
                assert_eq!(events[0]["id"], format!("c{n}"));
                assert!(n < 2);
            }
            let n = sent.load(Ordering::SeqCst);
            let rgb = [0; 3];
            let mut bytes = Vec::new();
            let mut enc = png::Encoder::new(&mut bytes, 1, 1);
            enc.set_color(png::ColorType::Rgb);
            enc.write_header().unwrap().write_image_data(&rgb).unwrap();
            Ok(
                json!({"ok":true,"desktop":true,"control":true,"focusEpoch":1,"inputOk":true,
              "window":{"title":"fixture","xid":0,"rect":[0,0,1,1]},
              "controls":[{"id":"c0","enabled":true,"actions":["set_text"],"name":"City"},
                          {"id":"c1","enabled":true,"actions":["invoke"],"revision":if replace && n>0 {2}else{1},"name":if n==2 {"Done"}else{"Search"}}],
              "video":{"seq":seq,"kind":"full","base":null,"size":[1,1],"sha256":crate::frame_digest(&rgb),"blocks":[[0,0,STANDARD.encode(bytes)]]}}),
            )
        });
        (State::new(agent, true), count)
    }
    pub(super) fn plan(s: &mut State) -> Value {
        let shot = s.command(json!({"op":"look"}));
        json!({"op":"flow","view":shot["view"],"steps":[{"action":"set_text","id":"c0","value":"example-only"},{"action":"invoke","id":"c1"}],"expect":"Done"})
    }
    #[test]
    fn flow_checks_binding_and_does_not_depend_on_other_rows() {
        let before = json!([{"id":"c0","name":"Next","actions":["invoke"],"enabled":true,
            "web":true,"binding":4,"revision":8,"frame_rect":[20,30,40,20]}]);
        let step = json!({"id":"c0","action":"invoke"});
        let mut after = before.clone();
        after[0]["revision"] = json!(9);
        after[0]["control_next"] = json!(12);
        assert!(matches_step(&before, &after, &step));
        after[0]["binding"] = json!(6);
        assert!(!matches_step(&before, &after, &step));
        after[0]["binding"] = json!(4);
        after[0]["name"] = json!("Delete");
        assert!(!matches_step(&before, &after, &step));
        assert!(!matches_step(&json!([]), &json!([]), &step));
    }

    #[test]
    fn act_receipts_reject_preexisting_names_and_do_not_repeat() {
        for expected in ["Search", "Done", "Missing"] {
            let (mut state, sent) = fixture(false);
            let q = plan(&mut state);
            let first=state.command(json!({"op":"act","action":"set_text","view":q["view"],"id":"c0","value":"example-only"}));
            let result=state.command(json!({"op":"act","view":first["view"],"action":"invoke","id":"c1","expect":expected}));
            assert_eq!(result["verified"], expected == "Done", "{result}");
            assert_eq!(result["dispatched"], expected != "Search");
            assert_eq!(
                sent.load(Ordering::SeqCst),
                if expected == "Search" { 1 } else { 2 }
            );
            if expected == "Missing" {
                assert_eq!(result["error"], "receipt_missing");
                assert_eq!(result["failure"]["execution"], "sent");
                assert_eq!(result["failure"]["evidence"], "no_match");
            }
        }
    }

    #[test]
    fn execute_and_stop_at_replacement() {
        for changed in [true, false] {
            let (mut state, sent) = fixture(changed);
            let q = plan(&mut state);
            let out = state.command(q.clone());
            let expected = if changed { 1 } else { 2 };
            assert_eq!(out["completed"], expected, "{out}");
            assert_eq!(out["verified"], !changed);
            assert_eq!(out["control_changes"]["changed_ids"], json!(["c1"]));
            assert!(!out.to_string().contains("example-only"));
            if changed {
                assert_eq!(out["error"], "stale_controls");
                assert_eq!(out["failure"]["execution"], "partial");
                assert_eq!(out["failure"]["step"], 2);
            }
            assert_eq!(state.command(q)["error"], "view_mismatch");
            assert_eq!(sent.load(Ordering::SeqCst), expected);
        }
    }
    #[test]
    fn explain_invalid_targets_against_original_view() {
        let (mut state, sent) = fixture(false);
        for (id, reason) in [
            ("c0", "action_unavailable"),
            ("c1", "control_disabled"),
            ("c9", "control_not_in_view"),
        ] {
            let q = plan(&mut state);
            state.view.as_mut().unwrap().controls[1]["enabled"] = json!(false);
            let out = state.command(
                json!({"op":"act","action":"invoke","view":q["view"],"id":id,"expect":"Done"}),
            );
            assert_eq!(out["error"], "invalid_control");
            assert_eq!(out["failure"]["reason"], reason);
            assert_eq!(out["failure"]["execution"], "not_sent");
            assert_eq!(out["failure"]["inspect"], "returned_view");
            assert_eq!(out["failure"]["retryable"], false);
        }
        let q = plan(&mut state);
        state.view.as_mut().unwrap().controls[1]["enabled"] = json!(false);
        let out = state.command(q);
        assert_eq!(out["failure"]["reason"], "control_disabled");
        assert_eq!(out["failure"]["step"], 2);
        assert_eq!(out["completed"], 0);
        assert_eq!(sent.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn preflight_whole_flow_before_first_write() {
        let (mut state, sent) = fixture(false);
        for bad in [
            json!({"action":"click","x":1}),
            json!({"action":"invoke","id":"c0"}),
            json!({"action":"invoke","id":"c2"}),
            json!({"action":"invoke","id":"c1","value":"extra"}),
        ] {
            let mut q = plan(&mut state);
            q["steps"][1] = bad;
            assert_eq!(state.command(q)["completed"], 0);
        }
        let mut q = plan(&mut state);
        q["expect"] = json!("Search");
        assert_eq!(state.command(q)["error"], "expect_already_visible");
        assert_eq!(sent.load(Ordering::SeqCst), 0);
    }
}

#[cfg(test)]
mod scheduler_tests {
    use super::*;
    use std::sync::atomic::Ordering;
    #[test]
    fn cancel_during_revalidation_prevents_wire_input() {
        let (entered, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let mut calls = 0;
        let (state, sent) = super::tests::fixture_hook(false, move || {
            calls += 1;
            if calls == 2 {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
            }
        });
        let mut desk = Desktop::spawn(state, HEARTBEAT, IDLE).unwrap();
        let view = desk.command(json!({"op":"look"}));
        let start = desk.command(json!({"op":"queue_start","view":view["view"]}));
        let id = &start["queue"];
        assert_eq!(desk.command(json!({"op":"queue_push","queue":id,"index":0,"step":{"action":"set_text","id":"c0","value":"X"}}))["ok"],true);
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        let cancel = desk.cancel.clone();
        let t = thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(2);
            while cancel.load(Ordering::Acquire) == 0 && Instant::now() < end {
                thread::sleep(Duration::from_millis(2));
            }
            release.send(()).unwrap();
        });
        let stopped = desk.command(json!({"op":"queue_cancel","queue":id}));
        t.join().unwrap();
        assert_eq!(
            stopped["state"]["scheduler"]["reason"], "cancelled",
            "{stopped}"
        );
        assert_eq!(sent.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn incremental_actions_and_cancellation() {
        let (mut state, sent) = super::tests::fixture(false);
        let plan = super::tests::plan(&mut state);
        let start = state.command(json!({"op":"queue_start","view":plan["view"]}));
        assert_eq!(start["ok"], true, "{start}");
        let id = &start["queue"];
        for n in 0..2 {
            assert_eq!(
                state.command(
                    json!({"op":"queue_push","index":n,"queue":id,"step":plan["steps"][n]})
                )["ok"],
                true
            );
            if n == 0 {
                state.advance_queue();
            }
        }
        assert_eq!(sent.load(Ordering::SeqCst), 1);
        let result = state.command(json!({"op":"queue_cancel","queue":id}));
        state.advance_queue();
        assert_eq!(result["state"]["scheduler"]["discarded"], 1);
        assert_eq!(sent.load(Ordering::SeqCst), 1);
        assert!(!result.to_string().contains("example-only"));
    }
    #[test]
    fn queued_replacement_duplicate_and_read_only_stop() {
        for duplicate in [false, true] {
            let (mut state, sent) = super::tests::fixture(true);
            let mut plan = super::tests::plan(&mut state);
            plan["op"] = json!("queue_start");
            let id = state.command(plan)["queue"].clone();
            let add = |n: usize| json!({"op":"queue_push","queue":id,"index":n});
            state.command(add(0));
            state.command(add(if duplicate { 0 } else { 1 }));
            state.advance_queue();
            state.advance_queue();
            let s = state.command(json!({"op":"runtime_state"}));
            assert_eq!(
                s["state"]["scheduler"]["reason"],
                if duplicate {
                    "invalid_sequence"
                } else {
                    "stale_controls"
                },
                "{s}"
            );
            assert_eq!(sent.load(Ordering::SeqCst), usize::from(!duplicate));
        }
        let (mut state, _) = super::tests::fixture(false);
        state.write = false;
        let mut plan = super::tests::plan(&mut state);
        plan["op"] = json!("queue_start");
        assert_eq!(state.command(plan)["error"], "read_only");
    }
    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "local coder390 service"]
    fn live_model_to_fixture() {
        let (state, sent) = super::tests::fixture(false);
        let mut desk = Desktop::spawn(state, HEARTBEAT, IDLE).unwrap();
        let view = desk.command(json!({"op":"look"}));
        let result=desk.command(json!({"op":"queue_start","view":view["view"],"model":"coder390","goal":"Fill City then click Search",
            "steps":[{"action":"set_text","id":"c0","value":"example-only"},{"action":"invoke","id":"c1"}],"expect":"Done"}));
        assert_eq!(result["ok"], true, "{result}");
        let end = Instant::now() + Duration::from_secs(25);
        loop {
            thread::sleep(Duration::from_millis(80));
            let s = desk.command(json!({"op":"runtime_state"}));
            let q = &s["state"]["scheduler"];
            assert!(Instant::now() < end && q["status"] != "stopped", "{s}");
            if q["status"] == "complete" {
                assert_eq!(q["verified"], true);
                assert_eq!(sent.load(Ordering::SeqCst), 2);
                break;
            }
        }
    }
}
