// Fixed policies for two isolated windows. The model never supplies commands.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::atomic::AtomicUsize;
use std::{
    io::{BufRead as _, BufReader as Reader, Write},
    process::{Child as Process, Command as Cmd, Stdio as Pipe},
    sync::{
        Mutex,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
};

const fn rect(x: u32, y: u32, width: u32, height: u32) -> Region {
    Region {
        x,
        y,
        width,
        height,
    }
}
const FIELD: Region = rect(0, 74, 403, 31);
const TOTAL: Region = rect(0, 285, 716, 73);
const BUTTON: Region = rect(0, 180, 480, 90);
const SHEET: Region = rect(32, 109, 676, 243);
const NAME: &str = "What is the exact text in the leftmost name box? It is one of A1, D6, B6 or SUM. Output only that text.";
const VALUES: &str = "Read only the bottom mint green TOTAL row. What numeric values are shown for Units and Amount? Use 0 for blank. No currency symbols, decimals or words. Reply as array [units,amount].";
const SIDE: &str = "Is the single colored rectangular button on the left or right half of this image? Reply only LEFT or RIGHT.";

#[derive(Clone, Copy)]
struct View {
    area: Region,
    scale: u32,
    prompt: &'static str,
}
fn view(calc: bool, index: usize) -> View {
    if !calc {
        View {
            area: BUTTON,
            scale: 1,
            prompt: SIDE,
        }
    } else if matches!(index, 3 | 6) {
        View {
            area: TOTAL,
            scale: 2,
            prompt: VALUES,
        }
    } else {
        View {
            area: FIELD,
            scale: 3,
            prompt: NAME,
        }
    }
}

fn decision(calc: bool, index: usize, output: &str) -> Result<(i16, i16)> {
    let text = output.trim();
    if !calc {
        return match text {
            "LEFT" => Ok((119, 223)),
            "RIGHT" => Ok((361, 223)),
            _ => Err("bw_unrecognized"),
        };
    }
    let totals = serde_json::from_str::<[u32; 2]>(text).ok();
    match (index, text) {
        (0, "A1") => Ok((626, 332)),
        (1, "D6") | (4, "B6") => Ok((174, 89)),
        (2 | 5, "SUM") => Ok((198, 89)),
        (3, _) if totals == Some([0, 808]) => Ok((363, 331)),
        (6, _) if totals == Some([60, 808]) => Ok((82, 32)),
        _ => Err("bw_unexpected_state"),
    }
}
fn effect(calc: bool, index: usize) -> Watch {
    let area = if !calc {
        BUTTON
    } else {
        match index {
            0 | 2 => rect(554, 313, 153, 38),
            1 | 4 => rect(163, 78, 46, 23),
            3 | 5 => rect(309, 313, 106, 38),
            _ => rect(83, 23, 10, 10),
        }
    };
    Watch {
        region: area,
        min_pixels: Some(if index == 6 { 15 } else { 100 }),
    }
}

struct Phase {
    index: usize,
    after: Instant,
    before: Option<Arc<Frame>>,
}
struct Prediction {
    index: usize,
    frame: Arc<Frame>,
    at: Instant,
    sent: Instant,
    received: Instant,
    text: String,
    tokens: Value,
}
struct Stream {
    child: Process,
    phase: Arc<Mutex<Phase>>,
    rx: Receiver<Result<Prediction>>,
    requests: Arc<AtomicUsize>,
    refresh: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Stream {
    fn start(monitor: Arc<Monitor>, calc: bool, end: Instant, model: &'static str) -> Result<Self> {
        // Only constant source is passed to the remote shell. Frames travel on stdin.
        let source = STANDARD.encode(include_bytes!("../bw_bridge.py"));
        let remote = format!("python3 -u -c 'import base64;exec(base64.b64decode(\"{source}\"))'");
        let mut child = Cmd::new("ssh")
            .args(["-T", "-oBatchMode=yes", "-oConnectTimeout=5", "bw", &remote])
            .stdin(Pipe::piped())
            .stdout(Pipe::piped())
            .spawn()
            .map_err(|_| "bw_ssh_failed")?;
        let mut input = child.stdin.take().unwrap();
        let mut output = Reader::new(child.stdout.take().unwrap());
        let phase = Arc::new(Mutex::new(Phase {
            index: 0,
            after: Instant::now(),
            before: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(AtomicUsize::new(0));
        let submitted = requests.clone();
        let refresh = Arc::new(AtomicBool::new(false));
        let retry = refresh.clone();
        let stages = phase.clone();
        let shutdown = stop.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            let result = (|| -> Result<()> {
                let mut last = None;
                let mut cursor = Instant::now();
                let limit = if calc { 7 } else { 2 };
                let mut pending = None;
                let mut repeats = 0;
                loop {
                    let (at, frame) = monitor.next(cursor, false, end, &shutdown)?;
                    cursor = at;
                    let index = {
                        let phase = stages.lock().unwrap();
                        if phase.index == limit {
                            return Ok(());
                        }
                        if at <= phase.after {
                            continue;
                        }
                        if (frame.width, frame.height)
                            != if calc { (1024, 768) } else { (480, 280) }
                        {
                            return Err("unsupported_layout");
                        }
                        if let Some(previous) = &phase.before {
                            let gate = effect(calc, phase.index - 1);
                            if !gate
                                .region
                                .differs(previous, &frame, gate.min_pixels.unwrap())?
                            {
                                continue;
                            }
                        }
                        phase.index
                    };
                    let task = view(calc, index);
                    let image = frame.crop(task.area)?;
                    // AutoSum briefly displays the edit selection before repainting totals.
                    if calc && matches!(index, 3 | 6) {
                        if !pending
                            .as_ref()
                            .is_some_and(|(i, old)| *i == index && *old == image)
                        {
                            pending = Some((index, image));
                            repeats = 0;
                            continue;
                        }
                        if repeats == 0 {
                            repeats += 1;
                            continue;
                        }
                    }
                    if retry.swap(false, Ordering::Relaxed) {
                        last = None;
                    }
                    if last
                        .as_ref()
                        .is_some_and(|(i, old)| *i == index && *old == image)
                    {
                        continue;
                    }
                    if submitted.load(Ordering::Relaxed) >= limit * 4 {
                        return Err("bw_frame_limit");
                    }
                    let png = if task.scale == 1 {
                        image.png()?
                    } else {
                        image.enlarged(task.scale)?.png()?
                    };
                    last = Some((index, image));
                    submitted.fetch_add(1, Ordering::Relaxed);
                    let sent = Instant::now();
                    // At most one inference in flight. On return we read the newest sample.
                    writeln!(
                        input,
                        "{}",
                        json!({"png":png,"prompt":task.prompt,"model":model})
                    )
                    .map_err(|_| "bw_disconnected")?;
                    let mut line = String::new();
                    if output.read_line(&mut line).map_err(|_| "bw_disconnected")? == 0 {
                        return Err("bw_disconnected");
                    }
                    let received = Instant::now();
                    let message: Value = serde_json::from_str(&line).map_err(|_| "bw_bad_reply")?;
                    let text = message["text"].as_str().ok_or("bw_bad_reply")?.to_owned();
                    let prediction = Prediction {
                        index,
                        frame,
                        at,
                        sent,
                        received,
                        text,
                        tokens: message["tokens"].clone(),
                    };
                    if tx.try_send(Ok(prediction)).is_err() {
                        last = None;
                    }
                }
            })();
            if let Err(e) = result {
                let _ = tx.try_send(Err(e));
            }
        });
        Ok(Self {
            child,
            requests,
            refresh,
            phase,
            rx,
            stop,
            worker: Some(worker),
        })
    }
    fn next(&self, index: usize, wait: &Wait) -> Result<Prediction> {
        loop {
            check(wait.cancel, wait.end)?;
            match self.rx.recv_timeout(Duration::from_millis(10)) {
                Ok(Ok(p)) if p.index == index => return Ok(p),
                Ok(Err(e)) => return Err(e),
                Err(RecvTimeoutError::Disconnected) => return Err("bw_disconnected"),
                _ => {}
            }
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    model: Option<String>,
    timeout_ms: Option<u64>,
    pipeline: Option<bool>,
}

impl Session {
    pub(super) fn bw_run(
        &mut self,
        args: Value,
        cancel: &AtomicBool,
        steps: &mut Vec<Value>,
    ) -> Result<Value> {
        let options: Options = serde_json::from_value(args).map_err(|_| "invalid_arguments")?;
        let model = match options.model.as_deref() {
            None | Some("qwen3-vl-8b") => "qwen3-vl-8b",
            Some("coder390") => "coder390",
            _ => return Err("invalid_model"),
        };
        let limit = options.timeout_ms.unwrap_or(15000);
        if !(100..=30000).contains(&limit) {
            return Err("invalid_limits");
        }
        let start = Instant::now();
        let wait = Wait {
            cancel,
            end: start + Duration::from_millis(limit),
            stable: Duration::from_millis(35),
        };
        check(cancel, wait.end)?;
        let calc = self.fixture.is_none();
        let original = self.monitor.take();
        let monitor = if let Some(m) = &original
            && !m.stopped()
        {
            m.clone()
        } else {
            Arc::new(Monitor::start(self.target.clone(), 60)?)
        };
        self.monitor = Some(monitor.clone());
        self.last = None;
        let result = self.drive(
            monitor,
            calc,
            &wait,
            steps,
            start,
            (options.pipeline.unwrap_or(true), model),
        );
        self.monitor = original;
        result
    }
    fn drive(
        &mut self,
        monitor: Arc<Monitor>,
        calc: bool,
        wait: &Wait,
        steps: &mut Vec<Value>,
        start: Instant,
        settings: (bool, &'static str),
    ) -> Result<Value> {
        let (pipeline, model) = settings;
        let stream = Stream::start(monitor.clone(), calc, wait.end, model)?;
        let mut ready = start;
        let mut discarded = 0;
        let count = if calc { 7 } else { 2 };
        let mut final_frame = None;
        for i in 0..count {
            let task = view(calc, i);
            let (p, current, x, y) = loop {
                let p = stream.next(i, wait)?;
                let current = Arc::new(self.capture()?);
                if !p.frame.same_size(&current) {
                    return Err("window_resized");
                }
                if task.area.differs(&p.frame, &current, 1)? {
                    stream.refresh.store(true, Ordering::Relaxed);
                    discarded += 1;
                    continue;
                }
                let (x, y) = decision(calc, i, &p.text)?;
                if !calc && i == 1 && steps[0]["click"][0] == x {
                    return Err("bw_unexpected_state");
                }
                if !p
                    .frame
                    .allows_click(&current, x as u32, y as u32, calc.then_some(SHEET))?
                {
                    // Speculative sample taken during the preceding repaint.
                    // Require a fresh prediction after stabilization, never replay a click.
                    if p.at < ready {
                        stream.refresh.store(true, Ordering::Relaxed);
                        discarded += 1;
                        continue;
                    }
                    return Err("stale_frame");
                }
                break (p, current, x, y);
            };
            let dispatch = Instant::now();
            self.backend
                .click(&self.target, x, y, &|| check(wait.cancel, wait.end))?;
            *stream.phase.lock().unwrap() = Phase {
                index: i + 1,
                after: if pipeline { Instant::now() } else { wait.end },
                before: Some(current.clone()),
            };
            steps.push(json!({"index":i,"prediction":p.text,"tokens":p.tokens,"click":[x,y],
                "inference_ms":(p.received-p.sent).as_secs_f64()*1000.,
                "sample_to_click_ms":(dispatch-p.at).as_secs_f64()*1000.,
                "overlap_ms":ready.saturating_duration_since(p.sent).min(p.received-p.sent).as_secs_f64()*1000.,
                "verified":false}));
            let frame = self.changed(&current, Some(effect(calc, i)), wait)?;
            ready = Instant::now();
            if !pipeline {
                stream.phase.lock().unwrap().after = ready;
            }
            steps.last_mut().unwrap()["settle_ms"] = ms(dispatch).into();
            steps.last_mut().unwrap()["verified"] = true.into();
            final_frame = Some(frame);
        }
        let frame = final_frame.unwrap();
        let png = frame.png()?;
        check(wait.cancel, wait.end)?;
        self.sequence += 1;
        let meta = json!({"model":model,"frame_id":self.sequence,"width":frame.width,"height":frame.height,
            "pipeline":pipeline,"requests":stream.requests.load(Ordering::Relaxed),"steps":steps,"discarded":discarded,"monitor":monitor.stats(),"elapsed_ms":ms(start)});
        self.last = Some(frame);
        Ok(
            json!({"isError":false,"structuredContent":meta,"content":[{"type":"text","text":meta.to_string()},
            {"type":"image","mimeType":"image/png","data":png}]}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_requires_final_verified_totals() {
        assert_eq!(decision(true, 6, "[60, 808]\n"), Ok((82, 32)));
        for msg in [
            "[61,808]",
            "[60,808,0]",
            "[60,807]",
            "Save",
            "[60,808] click",
        ] {
            assert!(decision(true, 6, msg).is_err());
        }
        for step in 0..6 {
            assert!(decision(true, step, "[60,808]").is_err());
        }
        assert!(decision(false, 0, "RIGHT click").is_err());
    }
}
