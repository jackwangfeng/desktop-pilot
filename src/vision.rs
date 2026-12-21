mod bw;
#[cfg(target_os = "linux")]
pub mod office;
use crate::monitor::Monitor;
use desktop_pilot::{backend, frame::*, protocol::*, runner::Backend};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[cfg(windows)]
type Native = backend::Win;
#[cfg(target_os = "linux")]
type Native = backend::X11;

#[cfg(windows)]
struct Fixture(std::thread::JoinHandle<()>, u64);
#[cfg(windows)]
impl Drop for Fixture {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        if !self.0.is_finished() {
            unsafe {
                PostMessageA(self.1 as _, WM_CLOSE, 0, 0);
            }
        }
    }
}
#[cfg(target_os = "linux")]
struct Fixture(Child);
#[cfg(target_os = "linux")]
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub struct Session {
    monitor: Option<Arc<Monitor>>,
    fixture: Option<Fixture>,
    backend: Native,
    target: Target,
    sequence: u64,
    last: Option<Arc<Frame>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    x: i16,
    y: i16,
    guard: Option<Region>,
    watch: Option<Watch>,
    ocr: Option<crate::ocr::Ocr>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Act {
    frame_id: u64,
    clicks: Vec<Point>,
    crop: Option<Region>,
    stable_ms: Option<u64>,
    timeout_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observe {
    after_frame: Option<u64>,
    fps: Option<u32>,
    watch: Option<Watch>,
    ocr: Option<crate::ocr::Ocr>,
    crop: Option<Region>,
    timeout_ms: Option<u64>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Watch {
    region: Region,
    min_pixels: Option<u32>,
}
impl Watch {
    fn validate(self, base: &Frame) -> Result<()> {
        self.region.validate(base)?;
        if !(1..=self.region.width * self.region.height).contains(&self.min_pixels.unwrap_or(1)) {
            return Err("invalid_threshold");
        }
        Ok(())
    }
}

struct Wait<'a> {
    stable: Duration,
    cancel: &'a AtomicBool,
    end: Instant,
}
fn check(cancel: &AtomicBool, end: Instant) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("cancelled")
    } else if Instant::now() >= end {
        Err("total_timeout")
    } else {
        Ok(())
    }
}
fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}
#[cfg(target_os = "linux")]
pub fn calc_window() -> Option<Result<u64>> {
    if std::env::args().nth(1).as_deref() != Some("--mcp-calc") {
        return None;
    }
    Some(
        std::env::args()
            .nth(2)
            .and_then(|v| v.parse::<u32>().ok())
            .map(u64::from)
            .ok_or("invalid_window"),
    )
}
impl Session {
    pub fn new() -> Result<Self> {
        let backend = backend::connect()?;
        #[cfg(target_os = "linux")]
        if office::workspace() {
            let target = office::target(if office::web() { "Web" } else { "Calc" })?;
            let mut backend = backend;
            backend.office_focus(&target)?;
            std::thread::sleep(Duration::from_millis(180));
            return Ok(Self {
                sequence: target.id << 16,
                fixture: None,
                backend,
                target,
                last: None,
                monitor: None,
            });
        }
        #[cfg(target_os = "linux")]
        if let Some(id) = calc_window() {
            let id = id?;
            let target = Target {
                id,
                title: "DesktopPilot Order.ods".into(),
            };
            let mut backend = backend;
            if backend.find(&target.title)? != Some(id) {
                return Err("target_changed");
            }
            return Ok(Self {
                fixture: None,
                backend,
                target,
                sequence: id << 16,
                last: None,
                monitor: None,
            });
        }
        let title = format!("DesktopPilot MCP {}", std::process::id());
        let right = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            % 2
            == 1;
        #[cfg(windows)]
        let (fixture, id) = {
            let (handle, id) = crate::demo::start_window(title.clone(), right)?;
            (Fixture(handle, id), id)
        };
        #[cfg(target_os = "linux")]
        let (fixture, id) = {
            let mut fixture = Fixture(
                Command::new(std::env::current_exe().map_err(|_| "fixture_error")?)
                    .args(["--fixture", &title])
                    .env("DESKTOP_PILOT_LAYOUT", if right { "right" } else { "left" })
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .spawn()
                    .map_err(|_| "fixture_error")?,
            );
            let mut line = String::new();
            BufReader::new(fixture.0.stdout.take().unwrap())
                .read_line(&mut line)
                .map_err(|_| "fixture_error")?;
            let id = line
                .strip_prefix("ready ")
                .and_then(|s| s.split_whitespace().next()?.parse().ok())
                .ok_or("fixture_error")?;
            (fixture, id)
        };
        Ok(Self {
            fixture: Some(fixture),
            backend,
            target: Target { id, title },
            // Keep IDs within the exact integer range used by JSON clients.
            sequence: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_micros() as u64,
            last: None,
            monitor: None,
        })
    }
    fn capture(&mut self) -> Result<Frame> {
        #[cfg(windows)]
        if self.fixture.as_ref().is_some_and(|f| f.0.is_finished()) {
            return Err("target_gone");
        }
        #[cfg(target_os = "linux")]
        if let Some(fixture) = self.fixture.as_mut()
            && fixture.0.try_wait().map_err(|_| "fixture_error")?.is_some()
        {
            return Err("target_gone");
        }
        self.backend.capture(&self.target)
    }
    fn changed(&mut self, before: &Frame, watch: Option<Watch>, wait: &Wait) -> Result<Arc<Frame>> {
        let mut candidate: Option<Arc<Frame>> = None;
        let mut since = Instant::now();
        let mut after = since;
        let mut first = true;
        let mut poll = Duration::from_millis(1);
        let region = watch.map_or_else(|| before.bounds(), |w| w.region);
        let minimum = watch.and_then(|w| w.min_pixels).unwrap_or(1);
        loop {
            check(wait.cancel, wait.end)?;
            let (at, frame) = if let Some(stream) = &self.monitor {
                stream.next(after, first, wait.end, wait.cancel)?
            } else {
                (Instant::now(), Arc::new(self.capture()?))
            };
            first = false;
            after = at;
            if !before.same_size(&frame) {
                return Err("window_resized");
            }
            if !region.differs(before, &frame, minimum)? {
                candidate = None;
            } else {
                if match &candidate {
                    None => true,
                    Some(prev) => region.differs(prev, &frame, 1)?,
                } {
                    since = at;
                }
                if at.duration_since(since) >= wait.stable {
                    return Ok(frame);
                }
                candidate = Some(frame);
            }
            if self.monitor.is_none() {
                let remaining = wait.end.saturating_duration_since(Instant::now());
                let sleep = if candidate.is_some() {
                    wait.stable
                        .saturating_sub(since.elapsed())
                        .min(Duration::from_millis(8))
                } else {
                    poll
                };
                self.backend.wait(sleep.min(remaining))?;
                poll = (poll * 2).min(Duration::from_millis(16));
            }
        }
    }

    fn previous(&self, id: u64) -> Result<&Frame> {
        if id != self.sequence {
            return Err("stale_frame");
        }
        self.last.as_deref().ok_or("stale_frame")
    }

    fn observe(&mut self, a: &Observe, wait: &Wait) -> Result<Arc<Frame>> {
        if let Some(id) = a.after_frame {
            let frame = self.previous(id)?;
            if let Some(watch) = a.watch {
                watch.validate(frame)?
            }
            if let Some(area) = a.crop {
                area.validate(frame)?
            }
        } else if a.watch.is_some() {
            return Err("after_frame_required");
        }
        // Validate bounded image requests before changing the sampling rate.
        if a.fps.is_some() && (a.ocr.is_some() || a.crop.is_some()) {
            let current = self.capture()?;
            if let Some(area) = a.crop {
                area.validate(&current)?;
            }
            if let Some(ocr) = &a.ocr {
                ocr.validate(&current)?;
            }
        }
        if let Some(fps) = a.fps {
            if fps == 0 {
                self.monitor = None
            } else if self
                .monitor
                .as_ref()
                .is_none_or(|m| m.fps != fps || m.stopped())
            {
                self.monitor = Some(Arc::new(Monitor::start(self.target.clone(), fps)?));
            }
        }
        if a.after_frame.is_some() {
            let before = self.last.as_ref().unwrap().clone();
            self.changed(&before, a.watch, wait)
        } else if let Some(m) = &self.monitor {
            m.next(Instant::now(), true, wait.end, wait.cancel)
                .map(|(_, image)| image)
        } else {
            Ok(Arc::new(self.capture()?))
        }
    }

    fn act(&mut self, a: Act, wait: &Wait, steps: &mut Vec<Value>) -> Result<Arc<Frame>> {
        let base = self.previous(a.frame_id)?;
        if let Some(area) = a.crop {
            area.validate(base)?
        }
        if !(1..=16).contains(&a.clicks.len()) {
            return Err("invalid_clicks");
        }
        for p in &a.clicks {
            if !(0..base.width as i16).contains(&p.x) || !(0..base.height as i16).contains(&p.y) {
                return Err("invalid_clicks");
            }
            if let Some(ocr) = &p.ocr {
                ocr.validate(base)?;
            }
            if let Some(guard) = p.guard {
                guard.validate(base)?
            }
            if let Some(watch) = p.watch {
                watch.validate(base)?
            }
        }
        let mut frame = self.last.take().unwrap();
        for point in a.clicks {
            let t = Instant::now();
            check(wait.cancel, wait.end)?;
            let current = self.capture()?;
            if !frame.allows_click(&current, point.x as u32, point.y as u32, point.guard)? {
                return Err("stale_frame");
            }
            let ignored = point.guard.is_some() && current != *frame;
            self.backend.click(&self.target, point.x, point.y, &|| {
                check(wait.cancel, wait.end)
            })?;
            steps.push(
                json!({"dispatch_ms":ms(t),"verified":false,"ignored_outside_guard":ignored}),
            );
            // The baseline must include any accepted out-of-region changes.
            frame = self.changed(&current, point.watch, wait)?;
            let step = steps.last_mut().unwrap();
            if let Some(ocr) = point.ocr {
                let started = Instant::now();
                step["text"] = ocr.read(&frame, || check(wait.cancel, wait.end))?.into();
                step["ocr_ms"] = ms(started).into();
            }
            step["verified"] = true.into();
            step["elapsed_ms"] = ms(t).into();
        }
        Ok(frame)
    }

    pub fn call(
        &mut self,
        name: &str,
        args: Value,
        cancel: &AtomicBool,
        steps: &mut Vec<Value>,
    ) -> Result<Value> {
        if name == "bw_run" && crate::mcp::bw_enabled() {
            return self.bw_run(args, cancel, steps);
        }
        let start = Instant::now();
        let options = |timeout: Option<u64>, stable: Option<u64>| {
            let timeout = timeout.unwrap_or(3000);
            let stable = stable.unwrap_or(0);
            if !(1..=10000).contains(&timeout) || stable > 1000 || stable >= timeout {
                return Err("invalid_limits");
            }
            let end = start + Duration::from_millis(timeout);
            check(cancel, end)?;
            Ok(Wait {
                stable: Duration::from_millis(stable),
                end,
                cancel,
            })
        };
        let (frame, crop, end, ocr) = match name {
            #[cfg(target_os = "linux")]
            "office_input" if office::workspace() => {
                let wait = options(None, None)?;
                (self.office(args, &wait)?, None, wait.end, None)
            }
            "observe" => {
                let a: Observe = serde_json::from_value(args).map_err(|_| "invalid_arguments")?;
                let wait = options(a.timeout_ms, None)?;
                (self.observe(&a, &wait)?, a.crop, wait.end, a.ocr)
            }
            "act" => {
                #[cfg(target_os = "linux")]
                office::writable(&self.target)?;
                let a: Act = serde_json::from_value(args).map_err(|_| "invalid_arguments")?;
                let wait = options(a.timeout_ms, a.stable_ms)?;
                let crop = a.crop;
                (self.act(a, &wait, steps)?, crop, wait.end, None)
            }
            _ => return Err("unknown_tool"),
        };
        check(cancel, end)?;
        let text = ocr
            .map(|o| o.read(&frame, || check(cancel, end)))
            .transpose()?;
        let encoded = match crop {
            Some(area) => frame.crop(area)?.png()?,
            None => frame.png()?,
        };
        check(cancel, end)?;
        self.sequence += 1;
        let meta = json!({"window":self.target.title,"frame_id":self.sequence,"width":frame.width,"height":frame.height,
            "text":text,"image_region":crop.unwrap_or_else(||frame.bounds()),
            "monitor":self.monitor.as_deref().map(Monitor::stats),
            "steps":steps,"elapsed_ms":ms(start)});
        self.last = Some(frame);
        Ok(json!({"content":[{"type":"text","text":meta.to_string()},
            {"type":"image","mimeType":"image/png","data":encoded}],
            "structuredContent":meta,"isError":false}))
    }
}
