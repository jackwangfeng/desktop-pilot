// The capture thread never writes to stdout or queues images for an idle client.
use desktop_pilot::{
    backend,
    frame::Frame,
    protocol::{Result, Target},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

type Image = Arc<Frame>;
struct State {
    last: Option<(Instant, Result<Image>)>,
    samples: u64,
    changes: u64,
    stop: bool,
}
struct Shared {
    state: Mutex<State>,
    ready: Condvar,
}

pub struct Monitor {
    shared: Arc<Shared>,
    handle: Option<thread::JoinHandle<()>>,
    started: Instant,
    pub fps: u32,
}

impl Monitor {
    pub fn start(target: Target, fps: u32) -> Result<Self> {
        if !matches!(fps, 30 | 60) {
            return Err("invalid_fps");
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                last: None,
                samples: 0,
                changes: 0,
                stop: false,
            }),
            ready: Condvar::new(),
        });
        let data = shared.clone();
        let started = Instant::now();
        let handle = thread::Builder::new()
            .name("window-capture".into())
            .spawn(move || {
                let mut reader = backend::connect_reader();
                let period = Duration::from_secs_f64(1. / fps as f64);
                loop {
                    if data.state.lock().unwrap().stop {
                        break;
                    }
                    let at = Instant::now();
                    let result = reader
                        .as_mut()
                        .map_err(|e| *e)
                        .and_then(|c| c.capture(&target))
                        .map(Arc::new);
                    let failed = result.is_err();
                    let mut state = data.state.lock().unwrap();
                    if let (Some((_, Ok(old))), Ok(new)) = (&state.last, &result)
                        && old != new
                    {
                        state.changes += 1;
                    }
                    state.samples += 1;
                    state.last = Some((at, result));
                    data.ready.notify_all();
                    drop(state);
                    if failed {
                        break;
                    }
                    thread::park_timeout(period.saturating_sub(at.elapsed()));
                }
            })
            .map_err(|_| "monitor_start_failed")?;
        Ok(Self {
            shared,
            handle: Some(handle),
            started,
            fps,
        })
    }
    // No pre-dispatch frame may satisfy a post-click wait.
    pub fn next(
        &self,
        after: Instant,
        wake: bool,
        end: Instant,
        cancel: &AtomicBool,
    ) -> Result<(Instant, Image)> {
        let mut state = self.shared.state.lock().unwrap();
        if wake {
            self.handle.as_ref().unwrap().thread().unpark()
        }
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled");
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("total_timeout");
            }
            if let Some((at, result)) = &state.last {
                let frame = result.as_ref().map_err(|e| *e)?;
                if *at > after {
                    return Ok((*at, frame.clone()));
                }
            }
            (state, _) = self
                .shared
                .ready
                .wait_timeout(state, left.min(Duration::from_millis(10)))
                .unwrap();
        }
    }
    pub fn stopped(&self) -> bool {
        self.handle.as_ref().is_none_or(|h| h.is_finished())
    }
    pub fn stats(&self) -> Value {
        let state = self.shared.state.lock().unwrap();
        json!({"fps":self.fps,"samples":state.samples,"changes":state.changes,
               "uptime_ms":self.started.elapsed().as_millis(),"age_ms":state.last.as_ref().map(|(at,_)|at.elapsed().as_millis())})
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().stop = true;
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}
