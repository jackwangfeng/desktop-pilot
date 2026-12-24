//! Local JSONL worker. One prepared, explicitly scoped window per task.
use pilot_agent::{cli::Cli, model::Provider, skill::Skill, *};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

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
        window: u32,
    },
    Auto {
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
        discover: bool,
        values: Option<BTreeMap<String, String>>,
        window: u32,
        task: Task,
        memory_title: Option<String>,
        role: String,
        anchor: String,
    },
    Replay {
        window: u32,
        task: Task,
        memory_title: Option<String>,
        skill: Skill,
        values: BTreeMap<String, String>,
    },
    Close,
}

struct Worker {
    memory: Option<memory::Memory>,
    cli: Option<(u32, Cli)>,
    port: u16,
    model: String,
    write: bool,
    background: bool,
    adaptive: bool,
    skills: Option<std::path::PathBuf>,
}
impl Worker {
    fn discover(&self) -> Provider {
        if self.adaptive {
            return Provider::Adaptive {
                port: self.port,
                model: self.model.clone(),
                planner: Box::default(),
            };
        }
        Provider::Discover {
            port: self.port,
            model: self.model.clone(),
            planner: Box::default(),
        }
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
            Some(s) => s.attach(self.discover()),
            None => self.discover(),
        };
        match request {
            Request::Memory { .. } | Request::Checkpoint { .. } => unreachable!(),
            Request::Prepare { window } => {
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
                    || Ok(provider()),
                    &mut cli,
                    cancel,
                )
            }
            Request::Learn {
                discover,
                values,
                window,
                memory_title: _,
                task,
                role,
                anchor,
            } => {
                let (_, mut cli) = prepared
                    .filter(|(id, _)| *id == window)
                    .ok_or("not_prepared")?;
                let mut provider = if discover || self.adaptive {
                    provider()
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
                    report["adaptive"] = json!(planner.stats);
                }
                if outcome.ok {
                    report["skill"] = json!(skill)
                }
                Ok(report)
            }
            Request::Replay {
                window,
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
    let usage = "usage: pilot-resident LOOPBACK_PORT MODEL [--write] [--background] [--skills DIR] [--adaptive] [--memory DIR]";
    let [port, model, tail @ ..] = args.as_slice() else {
        return Err(usage.into());
    };
    let mut flags = tail;
    let mut write = false;
    let mut skills = None;
    let mut memory = None;
    let mut background = false;
    let mut adaptive = false;
    while let [flag, rest @ ..] = flags {
        match flag.as_str() {
            "--write" if !write => write = true,
            "--adaptive" if !adaptive => adaptive = true,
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
    let mut worker = Worker {
        memory,
        port: port.parse()?,
        model: model.clone(),
        write,
        background,
        adaptive,
        skills,
        cli: None,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let sig = stop.clone();
    ctrlc::set_handler(move || sig.store(true, Ordering::Release))?;
    let cancel = || stop.load(Ordering::Acquire);
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    let (tx, rx) = sync_channel(0);
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            let mut bytes = Vec::new();
            match input.by_ref().take(65536).read_until(b'\n', &mut bytes) {
                Ok(0) => break,
                Ok(_) => {
                    if tx.send(Ok(bytes)).is_err() {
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
        let bytes = match rx.recv_timeout(std::time::Duration::from_millis(25)) {
            Ok(result) => result?,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if cancel() {
            break;
        }
        if !bytes.ends_with(b"\n") {
            return Err("invalid line".into());
        }
        let result = serde_json::from_slice(&bytes)
            .map_err(|_| "bad_request")
            .and_then(|request| worker.handle(request, &cancel));
        let response = result.unwrap_or_else(|e| {
            worker.cli = None;
            json!({"ok":false,"error":e})
        });
        println!("{response}");
        std::io::stdout().flush()?;
    }
    Ok(())
}
