//! One local test window. Read a single authorized task after warm-up.
use pilot_agent::{
    cli::Cli,
    model::{Provider, form::FormPlanner},
    *,
};
use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
struct Timed {
    cli: Cli,
    dispatch_us: Vec<u128>,
}
impl Executor for Timed {
    fn capabilities(&self) -> Capabilities {
        self.cli.capabilities()
    }
    fn observe(&mut self, t: u32) -> Result<Observation> {
        self.cli.observe(t)
    }
    fn observe_receipt(&mut self, t: u32) -> Result<Observation> {
        self.cli.observe_receipt(t)
    }
    fn dispatch(&mut self, t: u32, a: &Action) -> Result<()> {
        let start = std::time::Instant::now();
        let sent = self.cli.dispatch(t, a);
        self.dispatch_us.push(start.elapsed().as_micros());
        sent
    }
    fn handoff(&mut self) {
        self.cli.handoff()
    }
}
fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let id = args.next().ok_or("window id")?.parse()?;
    let mode = args.next().ok_or("mode")?;
    let write = args.next().as_deref() == Some("--write");
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Release))?;
    let mut cli = Cli::form_lab(id, write)?;
    let mut ready = false;
    for _ in 0..3 {
        match cli.observe(0) {
            Ok(_) => {
                ready = true;
                break;
            }
            Err("unstable_window") => continue,
            Err(e) => return Err(e.into()),
        }
    }
    if !ready {
        return Err("unstable_window".into());
    }
    println!("READY");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let req: serde_json::Value = serde_json::from_str(&line)?;
    let task: Task = serde_json::from_value(req["task"].clone())?;
    let mut model: Box<dyn ModelProvider> = match mode.as_str() {
        "skill" => {
            let skill: skill::Skill = serde_json::from_value(req["skill"].clone())?;
            let params = serde_json::from_value(req["values"].clone())?;
            Box::new(skill.bind(&task, Scope::Window, params)?)
        }
        "form" | "learn" => Box::new(FormPlanner::new(
            serde_json::from_value(req["port"].clone())?,
            serde_json::from_value(req["model"].clone())?,
        )),
        "fixed" => Box::new(Provider::Replay {
            actions: serde_json::from_value(req["actions"].clone())?,
        }),
        _ => return Err("mode".into()),
    };
    let mut timed = Timed {
        cli,
        dispatch_us: Vec::new(),
    };
    let cancelled = || stop.load(Ordering::Acquire);
    let mut saved = None;
    let result = if mode == "learn" {
        let anchor = &req["anchor"];
        let mut plan = skill::Skill::new(
            &task,
            Scope::Window,
            serde_json::from_value(anchor["role"].clone())?,
            serde_json::from_value(anchor["name"].clone())?,
        )?;
        let result = plan.learn(&task, &mut *model, None, &mut timed, &cancelled);
        if result.ok
            && serde_json::to_value(&plan)?["steps"]
                .as_array()
                .is_some_and(|steps| steps.len() == 2)
        {
            saved = Some(plan);
        }
        result
    } else {
        run(&task, &mut *model, &mut timed, &cancelled)
    };
    let mut report = serde_json::to_value(result)?;
    if let Some(plan) = saved {
        report["skill"] = serde_json::to_value(plan)?;
    }
    report["dispatch_us"] = serde_json::json!(timed.dispatch_us);
    println!("{}", report);
    Ok(())
}
