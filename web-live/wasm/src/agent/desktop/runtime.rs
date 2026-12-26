//! Session-local state, bounded control proposals and interruptible dispatch.
//! Only the desktop worker owns the TLS stream. Producers never hold a write grant.
use super::*;
#[cfg(target_os = "linux")]
use pilot_agent::model::action_stream::{self, Proposal};
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Default)]
pub(super) struct Runtime {
    pub cancel: Arc<AtomicU64>,
    pub running: Option<u64>,
    revision: u64,
    context: Value,
    control_hash: Option<u64>,
    controls_seq: u64,
    pub seq: u64,
    pub receipt: Value,
    pub deadline: Option<Instant>,
    pub queue: Option<Queue>,
    last: Value,
}

pub(super) struct Queue {
    id: u64,
    start: Instant,
    view: Value,
    epoch: Option<u64>,
    bounds: Option<[usize; 4]>,
    steps: Vec<Value>,
    expect: Option<String>,
    pending: VecDeque<usize>,
    actions: Vec<Value>,
    next: usize,
    sealed: bool,
    from_model: bool,
    dynamic: bool,
    #[cfg(target_os = "linux")]
    model: Option<action_stream::Stream>,
}

impl Queue {
    fn summary(&self, status: &str) -> Value {
        json!({"queue":format!("{:016x}",self.id),"status":status,"pending":self.pending.len(),
          "accepted":self.next,"completed":self.actions.len(),"actions":self.actions,
          "elapsed_ms":self.start.elapsed().as_millis(),"verified":false})
    }
    fn accept(&mut self, index: usize) -> Result<(), &'static str> {
        if self.sealed || index != self.next || index >= self.steps.len() {
            return Err("invalid_sequence");
        }
        self.pending.push_back(index);
        self.next += 1;
        Ok(())
    }
    fn poll_model(&mut self) -> Result<(), &'static str> {
        #[cfg(target_os = "linux")]
        while let Some(model) = self.model.as_ref() {
            match model.rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => break,
                Ok(Proposal::Select(n)) => self.accept(n)?,
                Ok(Proposal::Done) => {
                    self.sealed = true;
                    self.model = None;
                }
                Ok(Proposal::Pause) => return Err("model_paused"),
                _ => return Err("model_stream_failed"),
            }
        }
        Ok(())
    }
}

impl Runtime {
    pub fn observe(&mut self, f: &Frame, inspect: bool, writable: bool) -> bool {
        use std::hash::{DefaultHasher, Hash, Hasher};
        self.seq = f.seq;
        let context = json!({"size":[f.width,f.height],"writable":writable,"focus_revision":f.focus_epoch,
            "foreground_app":f.mac_app.as_ref().or(f.windows_app.as_ref()),"control_busy":f.control_busy,
            "browser_region":f.browser_rect});
        let changed = self.context != context;
        if changed {
            self.control_hash = None;
            self.controls_seq = 0;
        }
        let mut different = false;
        if inspect && writable && f.focus_epoch.is_some() && f.controls.is_array() {
            let mut h = DefaultHasher::new();
            f.controls.hash(&mut h);
            let hash = h.finish();
            different = self.control_hash.replace(hash) != Some(hash);
            self.controls_seq = f.seq;
        } else if inspect && self.control_hash.take().is_some() {
            self.controls_seq = 0;
            different = true;
        }
        if changed || different {
            self.revision += 1;
        }
        self.context = context;
        changed
    }
    pub fn snapshot(&self) -> Value {
        let mut state = if self.context.is_object() {
            self.context.clone()
        } else {
            json!({"writable":false})
        };
        state["revision"] = json!(self.revision);
        state["seq"] = json!(self.seq);
        state["controls_seq"] = json!(self.controls_seq);
        state["last_input"] = self.receipt.clone();
        state["scheduler"] = self.queue.as_ref().map_or_else(
            || self.last.clone(),
            |q| q.summary(if q.sealed { "draining" } else { "open" }),
        );
        state
    }
    pub fn abort(&mut self, reason: &str) {
        if let Some(q) = self.queue.take() {
            self.last = q.summary("stopped");
            self.last["reason"] = json!(reason);
            // An unknown write might already be on the wire.
            self.last["discarded"] = json!(
                q.pending
                    .len()
                    .saturating_sub(usize::from(reason == "outcome_unknown"))
            );
            if reason == "outcome_unknown" {
                self.last["uncertain_index"] = json!(q.pending.front());
            }
            self.last["pending"] = json!(0);
        }
    }
    pub fn invalidate(&mut self) {
        self.abort("session_changed");
        self.revision += 1;
        self.context = Value::Null;
        self.control_hash = None;
        self.controls_seq = 0;
        self.seq = 0;
        self.receipt = Value::Null;
    }
    pub fn cancelled(&self) -> bool {
        self.running
            .is_some_and(|id| [id, u64::MAX].contains(&self.cancel.load(Ordering::Acquire)))
    }
}

impl State {
    fn start_queue(&mut self, q: &Value) -> Result<Value, &'static str> {
        if self.runtime.queue.is_some() {
            return Err("queue_busy");
        }
        if self.monitor.as_mut().is_some_and(|m| m.interrupted()) {
            return Err("inspect_alert");
        }
        let view = self.view.as_ref().ok_or("observe_first")?;
        if !self.write || !view.writable {
            return Err("read_only");
        }
        if self.retired || self.control_busy {
            return Err("control_lost");
        }
        if view.focus_epoch.is_none() || view.blocked.is_some_and(|e| e != "screen_changed") {
            return Err("focus_changed");
        }
        if !flow::complete_table(&view.controls) {
            return Err("incomplete_controls");
        }
        let mut plan = q.clone();
        let obj = plan.as_object_mut().ok_or("invalid_arguments")?;
        let model = obj.remove("model");
        let goal = obj.remove("goal");
        let dynamic = plan.get("steps").is_none();
        let steps = if dynamic {
            if model.is_some()
                || goal.is_some()
                || plan != json!({"op":"queue_start","view":view.token})
            {
                return Err("invalid_arguments");
            }
            Vec::new()
        } else {
            flow::validate(&plan, view)?;
            plan["steps"].as_array().unwrap().clone()
        };
        let mut nonce = [0u8; 8];
        getrandom::fill(&mut nonce).map_err(|_| "entropy_unavailable")?;
        let id = u64::from_ne_bytes(nonce).clamp(1, u64::MAX - 1);
        let from_model = model.is_some();
        if from_model != goal.is_some() {
            return Err("model_goal_required");
        }
        #[cfg(not(target_os = "linux"))]
        if from_model {
            return Err("unsupported_model");
        }
        #[cfg(target_os = "linux")]
        let model = if let Some(name) = model {
            let goal = goal
                .as_ref()
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty() && s.len() <= 4096)
                .ok_or("invalid_goal")?;
            let choices = steps
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let row = flow::target(&view.controls, s).unwrap();
                    json!({"index":i,"name":row["name"],"action":s["action"]})
                })
                .collect();
            Some(action_stream::start(
                goal,
                choices,
                name.as_str().ok_or("unsupported_model")?,
            )?)
        } else {
            None
        };
        let queue = Queue {
            id,
            start: Instant::now(),
            view: view.controls.clone(),
            epoch: view.focus_epoch,
            bounds: view.browser_rect,
            steps,
            expect: plan["expect"].as_str().map(str::to_owned),
            pending: VecDeque::new(),
            actions: vec![],
            next: 0,
            sealed: false,
            from_model,
            dynamic,
            #[cfg(target_os = "linux")]
            model,
        };
        let mut result = queue.summary("open");
        result["ok"] = json!(true);
        self.runtime.queue = Some(queue);
        Ok(result)
    }
    pub fn queue_command(&mut self, q: &Value) -> Value {
        let op = q["op"].as_str().unwrap_or_default();
        if op == "runtime_state" && q == &json!({"op":"runtime_state"}) {
            let mut result = json!({"ok":true,"state":self.runtime.snapshot()});
            if let Some(m) = self.monitor.as_mut() {
                m.report(&mut result);
            }
            return result;
        }
        if op == "queue_start" {
            return self.start_queue(q).unwrap_or_else(fail);
        }
        let Some(queue) = self.runtime.queue.as_mut() else {
            if op == "queue_cancel"
                && q["queue"].is_string()
                && q["queue"] == self.runtime.last["queue"]
            {
                return json!({"ok":true,"state":self.runtime.snapshot()});
            }
            return fail("no_active_queue");
        };
        if q["queue"] != format!("{:016x}", queue.id) {
            return fail("queue_mismatch");
        }
        let fields = q.as_object().unwrap().len();
        match op {
            "queue_cancel" if fields == 2 => self.runtime.abort("cancelled"),
            "queue_finish" if fields == 2 && !queue.from_model => queue.sealed = true,
            "queue_push" if fields == 3 + usize::from(queue.dynamic) && !queue.from_model => {
                if queue.dynamic {
                    queue.steps.push(q["step"].clone());
                    if let Err(e) = flow::validate_steps(&queue.steps, &queue.view) {
                        self.runtime.abort(e);
                        return fail(e);
                    }
                }
                if let Err(e) = queue.accept(q["index"].as_u64().unwrap_or(u64::MAX) as usize) {
                    self.runtime.abort(e);
                    return fail(e);
                }
            }
            _ => {
                self.runtime.abort("invalid_arguments");
                return fail("invalid_arguments");
            }
        }
        json!({"ok":true,"state":self.runtime.snapshot()})
    }

    pub fn advance_queue(&mut self) {
        let Some(mut queue) = self.runtime.queue.take() else {
            return;
        };
        let result = self.advance_one(&mut queue);
        match result {
            Ok(false) => self.runtime.queue = Some(queue),
            Ok(true) => {
                self.runtime.last = queue.summary("complete");
                self.runtime.last["verified"] = json!(queue.expect.is_some());
            }
            Err(reason) => {
                self.runtime.queue = Some(queue);
                self.runtime.abort(reason);
                if reason == "outcome_unknown" {
                    self.runtime.last["outcome_unknown"] = json!(true);
                }
            }
        }
    }

    fn advance_one(&mut self, q: &mut Queue) -> Result<bool, &'static str> {
        if [q.id, u64::MAX].contains(&self.runtime.cancel.load(Ordering::Acquire)) {
            return Err("cancelled");
        }
        if q.start.elapsed() > Duration::from_secs(30) {
            return Err("queue_expired");
        }
        if let Some(e) = self.observer_error() {
            return Err(e);
        }
        q.poll_model()?;
        let view = self.view.as_ref().ok_or("view_invalidated")?;
        if !view.writable || self.retired || self.control_busy {
            return Err("control_lost");
        }
        if self.monitor.as_mut().is_some_and(|m| m.interrupted()) {
            return Err("inspect_alert");
        }
        if view.blocked.is_some_and(|v| v != "screen_changed") {
            return Err("view_invalidated");
        }
        // Wait for the existing OCR job, never start one just to delay a step.
        if self
            .monitor
            .as_mut()
            .is_some_and(|m| m.checking_since(q.start))
        {
            return Ok(false);
        }
        if q.pending.is_empty() && q.sealed {
            if q.next == 0 || q.next != q.steps.len() {
                return Err("incomplete_plan");
            }
            if let Some(label) = &q.expect
                && (!flow::complete_table(&view.controls)
                    || flow::named(&view.controls, label) != 1)
            {
                return Err("receipt_missing");
            }
            return Ok(true);
        }
        if view.focus_epoch != q.epoch || view.browser_rect != q.bounds {
            return Err("focus_changed");
        }
        let Some(&n) = q.pending.front() else {
            return Ok(false);
        };
        let mut step = q.steps[n].clone();
        if !flow::complete_table(&view.controls)
            || !flow::matches_step(&q.view, &view.controls, &step)
        {
            return Err("stale_controls");
        }
        step["view"] = json!(view.token);
        step["op"] = json!("act");
        self.runtime.running = Some(q.id);
        self.runtime.deadline = Some(q.start + Duration::from_secs(30));
        let reply = self.command(step);
        self.runtime.running = None;
        self.runtime.deadline = None;
        if reply["dispatched"] == true {
            q.pending.pop_front();
            q.actions.push(json!({"index":n,"action":q.steps[n]["action"],"id":q.steps[n]["id"],"seq":reply["seq"]}));
        }
        if reply["outcome_unknown"] == true {
            return Err("outcome_unknown");
        }
        if [q.id, u64::MAX].contains(&self.runtime.cancel.load(Ordering::Acquire)) {
            return Err("cancelled");
        }
        if reply["ok"] != true
            || reply["dispatched"] != true
            || reply["reconnected"] == true
            || reply["writable"] != true
        {
            return Err(match reply["error"].as_str() {
                Some("stale_controls") => "stale_controls",
                Some("focus_changed") => "focus_changed",
                Some("screen_changed") => "screen_changed",
                Some("cancelled") => "cancelled",
                Some("queue_expired") => "queue_expired",
                Some("inspect_alert") => "inspect_alert",
                Some("observer_lost") => "observer_lost",
                _ => "execution_stopped",
            });
        }
        Ok(false)
    }
}
