//! Local JSONL worker. One prepared, explicitly scoped window per task.
//! Opt in on prepare/auto/learn/replay with a strictly increasing positive
//! task_id (JSON-safe integer, local to this process). Send {"op":"cancel",
//! "task_id":N} on its own line. Replies stay in input order. accepted means
//! the stop request was delivered, not that earlier writes were undone.
//! The durable auto request_id is independent of the transient task_id.
use pilot_agent::{cli::Cli, model::Provider, skill::Skill, *};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, Read, Write},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(try_from = "u64")]
struct TaskId(u64);
impl TryFrom<u64> for TaskId {
    type Error = &'static str;
    fn try_from(id: u64) -> Result<Self> {
        (1..=(1 << 53) - 1)
            .contains(&id)
            .then_some(Self(id))
            .ok_or("invalid_task_id")
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    #[serde(rename = "request_status")]
    Checkpoint {
        request_id: String,
    },
    Memory {
        command: memory::Command,
    },
    Prepare {
        #[serde(default)]
        task_id: TaskId,
        window: u32,
    },
    Auto {
        #[serde(default)]
        task_id: TaskId,
        window: u32,
        task: Task,
        memory_title: Option<String>,
        values: BTreeMap<String, String>,
        #[serde(default)]
        resume: BTreeMap<String, Vec<String>>,
        request_id: Option<String>,
        #[serde(default)]
        recover_fields: bool,
        role: Option<String>,
        anchor: Option<String>,
        #[serde(default)]
        repair: bool,
    },
    Learn {
        #[serde(default)]
        task_id: TaskId,
        #[serde(default)]
        discover: bool,
        values: Option<BTreeMap<String, String>>,
        window: u32,
        task: Task,
        memory_title: Option<String>,
        role: String,
        anchor: String,
    },
    Replay {
        #[serde(default)]
        task_id: TaskId,
        window: u32,
        task: Task,
        memory_title: Option<String>,
        skill: Skill,
        values: BTreeMap<String, String>,
    },
    Cancel {
        task_id: TaskId,
    },
    Close,
}

const PENDING: u8 = 0;
const CANCELLED: u8 = 1;
const FINISHED: u8 = 2;

enum Message {
    Run(Box<Request>, u64, Arc<AtomicU8>),
    Reply(Value),
}

// Only the input thread accesses the index. Weak references keep its size
// bounded by the work queue. A delayed cancel can never reach another task.
#[derive(Default)]
struct Inbox {
    last_id: u64,
    pending: BTreeMap<u64, Weak<AtomicU8>>,
}

impl Inbox {
    fn receive(&mut self, bytes: &[u8]) -> Result<Message> {
        let request = serde_json::from_slice(bytes).map_err(|_| "bad_request")?;
        let id = match &request {
            Request::Cancel {
                task_id: TaskId(id),
            } => {
                let accepted = self
                    .pending
                    .get(id)
                    .and_then(Weak::upgrade)
                    .is_some_and(|state| {
                        state
                            .compare_exchange(
                                PENDING,
                                CANCELLED,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                    });
                return Ok(Message::Reply(
                    json!({"op":"cancel","task_id":id,"ok":true,"accepted":accepted}),
                ));
            }
            Request::Prepare { task_id, .. }
            | Request::Learn { task_id, .. }
            | Request::Replay { task_id, .. }
            | Request::Auto { task_id, .. } => task_id.0,
            _ => 0,
        };
        let state = Arc::new(AtomicU8::new(PENDING));
        if id != 0 {
            if id <= self.last_id {
                return Ok(Message::Reply(
                    json!({"ok":false,"task_id":id,"error":"stale_task_id"}),
                ));
            }
            self.last_id = id;
            self.pending.retain(|_, state| state.strong_count() != 0);
            self.pending.insert(id, Arc::downgrade(&state));
        }
        Ok(Message::Run(Box::new(request), id, state))
    }
}

struct Worker {
    memory: Option<memory::Memory>,
    cli: Option<(u32, Cli)>,
    port: u16,
    model: String,
    write: bool,
    background: bool,
    adaptive: bool,
    review: Option<(u16, String)>,
    skills: Option<std::path::PathBuf>,
}
impl Worker {
    fn discover(&self) -> Result<Provider> {
        if self.adaptive {
            let mut planner = model::adaptive::Planner::default();
            if let Some((port, model)) = &self.review {
                planner.set_review_model(*port, model.clone())?;
            }
            return Ok(Provider::Adaptive {
                port: self.port,
                model: self.model.clone(),
                planner: Box::new(planner),
            });
        }
        Ok(Provider::Discover {
            port: self.port,
            model: self.model.clone(),
            planner: Box::default(),
        })
    }

    fn handle(&mut self, request: Request, cancel: &dyn Fn() -> bool) -> Result<Value> {
        if let Request::Checkpoint { request_id } = request {
            return skill::catalog::request_status(
                self.skills.as_deref().ok_or("skills_disabled")?,
                &request_id,
            );
        }
        if let Request::Memory { command } = request {
            return self
                .memory
                .as_ref()
                .ok_or("memory_disabled")?
                .command(command);
        }
        let context = match &request {
            Request::Learn {
                task,
                values,
                memory_title,
                ..
            } => Some((task, values.as_ref(), memory_title)),
            Request::Replay {
                task,
                values,
                memory_title,
                ..
            }
            | Request::Auto {
                task,
                values,
                memory_title,
                ..
            } => Some((task, Some(values), memory_title)),
            _ => None,
        };
        let session = match (&self.memory, context) {
            (Some(m), Some((task, values, title))) => {
                Some(m.begin(task, Scope::Window, values, title.as_deref())?)
            }
            _ => None,
        };
        let mut report = self.task(request, cancel, session.as_ref())?;
        if let (Some(m), Some(s)) = (&self.memory, &session) {
            m.record(s, &mut report);
        }
        Ok(report)
    }
    fn task(
        &mut self,
        request: Request,
        cancel: &dyn Fn() -> bool,
        session: Option<&memory::Session>,
    ) -> Result<Value> {
        let prepared = self.cli.take();
        let provider = || match session {
            Some(s) => self.discover().map(|p| s.attach(p)),
            None => self.discover(),
        };
        match request {
            Request::Memory { .. } | Request::Checkpoint { .. } | Request::Cancel { .. } => {
                unreachable!()
            }
            Request::Prepare { window, .. } => {
                drop(prepared);
                let mut cli = Cli::window_controls(window, self.write, self.background)?;
                let check = || if cancel() { Err("cancelled") } else { Ok(()) };
                let mut obs = cli.observe_checked(0, false, &check);
                for _ in 0..2 {
                    if !matches!(obs, Err("unstable_window")) {
                        break;
                    }
                    obs = cli.observe_checked(0, false, &check);
                }
                obs?;
                self.cli = Some((window, cli));
                Ok(json!({"ready":true,"window":window}))
            }
            Request::Close => Ok(json!({"closed":true})),
            Request::Auto {
                window,
                task_id: _,
                memory_title: _,
                task,
                values,
                recover_fields,
                request_id,
                resume,
                role,
                anchor,
                repair,
            } => {
                let dir = self.skills.as_deref().ok_or("skills_disabled")?;
                let anchor = match (role, anchor) {
                    (Some(r), Some(n)) => Some((r, n)),
                    (None, None) => None,
                    _ => return Err("skill_anchor_required"),
                };
                let mut cli = match prepared {
                    Some((id, cli)) if id == window => cli,
                    Some(_) => return Err("not_prepared"),
                    None => Cli::window_controls(window, self.write, self.background)?,
                };
                skill::catalog::execute(
                    dir,
                    &task,
                    values,
                    skill::catalog::Options {
                        anchor,
                        repair,
                        resume,
                        recover_fields,
                        request_id,
                        ..Default::default()
                    },
                    provider,
                    &mut cli,
                    cancel,
                )
            }
            Request::Learn {
                discover,
                values,
                window,
                task_id: _,
                memory_title: _,
                task,
                role,
                anchor,
            } => {
                let (_, mut cli) = prepared
                    .filter(|(id, _)| *id == window)
                    .ok_or("not_prepared")?;
                let mut provider = if discover || self.adaptive {
                    provider()?
                } else {
                    Provider::StreamForm {
                        port: self.port,
                        model: self.model.clone(),
                        batch: Box::default(),
                    }
                };
                let mut skill = Skill::new(&task, Scope::Window, role, anchor)?;
                let outcome = skill.learn(&task, &mut provider, values.as_ref(), &mut cli, cancel);
                let mut report = json!(outcome);
                report["skill_mode"] = "learn".into();
                if let Some((requests, fields)) = provider.form_stats() {
                    report["requests"] = json!(requests);
                    report["streamed_fields"] = json!(fields);
                }
                report["field_bindings_checked"] = json!(values.is_some());
                if let Provider::Adaptive { planner, .. } = &provider {
                    report["fast_requests"] = json!(planner.stats.fast_requests);
                    report["reviews"] = json!(planner.stats.reviews);
                    report["adaptive"] = json!(planner.stats);
                }
                if outcome.ok {
                    report["skill"] = json!(skill)
                }
                Ok(report)
            }
            Request::Replay {
                window,
                task_id: _,
                memory_title: _,
                task,
                skill,
                values,
            } => {
                let (_, mut cli) = prepared
                    .filter(|(id, _)| *id == window)
                    .ok_or("not_prepared")?;
                let mut player = skill.bind_staged(&task, Scope::Window, values)?;
                let mut report = json!(run(&task, &mut player, &mut cli, cancel));
                report["skill_mode"] = "replay".into();
                report["requests"] = json!(0);
                Ok(report)
            }
        }
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let usage = "usage: pilot-resident LOOPBACK_PORT MODEL [--write] [--background] [--skills DIR] [--adaptive [--review PORT MODEL]] [--memory DIR]";
    let [port, model, tail @ ..] = args.as_slice() else {
        return Err(usage.into());
    };
    let mut flags = tail;
    let mut write = false;
    let mut skills = None;
    let mut memory = None;
    let mut background = false;
    let mut adaptive = false;
    let mut review = None;
    while let [flag, rest @ ..] = flags {
        match flag.as_str() {
            "--write" if !write => write = true,
            "--adaptive" if !adaptive => adaptive = true,
            "--review" if review.is_none() => {
                let [port, name, tail @ ..] = rest else {
                    return Err(usage.into());
                };
                if name.starts_with("--") {
                    return Err(usage.into());
                }
                review = Some((port.parse()?, name.clone()));
                flags = tail;
                continue;
            }
            "--background" if !background => background = true,
            "--memory" if memory.is_none() => {
                let [dir, tail @ ..] = rest else {
                    return Err(usage.into());
                };
                if dir.starts_with("--") {
                    return Err(usage.into());
                }
                memory = Some(memory::Memory::open(std::path::Path::new(dir))?);
                flags = tail;
                continue;
            }
            "--skills" if skills.is_none() => {
                let [dir, tail @ ..] = rest else {
                    return Err(usage.into());
                };
                if dir.is_empty() || dir.starts_with("--") {
                    return Err(usage.into());
                }
                skills = Some(dir.into());
                flags = tail;
                continue;
            }
            _ => return Err(usage.into()),
        }
        flags = rest;
    }
    if review.is_some() && !adaptive {
        return Err(usage.into());
    }
    let mut worker = Worker {
        memory,
        port: port.parse()?,
        model: model.clone(),
        write,
        background,
        adaptive,
        review,
        skills,
        cli: None,
    };
    if worker.review.is_some() {
        worker.discover()?;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let sig = stop.clone();
    ctrlc::set_handler(move || sig.store(true, Ordering::Release))?;
    let cancel = || stop.load(Ordering::Acquire);
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    // Read ahead so cancel can reach a worker blocked in a model or CLI
    // call. The queue is bounded; dispatch remains strictly sequential.
    let (tx, rx) = sync_channel(32);
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut inbox = Inbox::default();
        loop {
            let mut bytes = Vec::new();
            match input.by_ref().take(65536).read_until(b'\n', &mut bytes) {
                Ok(0) => break,
                Ok(_) => {
                    if !bytes.ends_with(b"\n") {
                        let _ = tx.send(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "invalid line",
                        )));
                        break;
                    }
                    if tx.send(Ok(inbox.receive(&bytes))).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        }
    });
    while !cancel() {
        let message = match rx.recv_timeout(std::time::Duration::from_millis(25)) {
            Ok(result) => result?,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if cancel() {
            break;
        }
        let mut id = 0;
        let result = match message {
            Ok(Message::Reply(reply)) => Ok(reply),
            Ok(Message::Run(request, task_id, state)) => {
                id = task_id;
                let interrupted = || cancel() || state.load(Ordering::Acquire) == CANCELLED;
                let result = if interrupted() {
                    Err("cancelled")
                } else {
                    worker.handle(*request, &interrupted)
                };
                if state.swap(FINISHED, Ordering::AcqRel) == CANCELLED
                    && worker.cli.take().is_some()
                {
                    // A prepare can race a cancel after the final read.
                    Err("cancelled")
                } else {
                    result
                }
            }
            Err(e) => Err(e),
        };
        let mut response = result.unwrap_or_else(|e| {
            worker.cli = None;
            json!({"ok":false,"error":e})
        });
        if id != 0 {
            response["task_id"] = json!(id);
        }
        println!("{response}");
        std::io::stdout().flush()?;
    }
    Ok(())
}
