use crate::protocol::*;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
pub trait Backend {
    fn find(&mut self, title: &str) -> Result<Option<u64>>;
    fn closed(&mut self, target: &Target) -> Result<bool>;
    fn click(
        &mut self,
        target: &Target,
        x: i16,
        y: i16,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Option<u64>>;
    fn wait(&mut self, duration: Duration) -> Result<()>;
}
fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.
}
pub fn run<B: Backend>(
    req: Request,
    cancel: &AtomicBool,
    connect: impl FnOnce() -> Result<B>,
) -> Report {
    let start = Instant::now();
    let mut report = Report::default();
    let result = (|| {
        req.validate()?;
        let end = start + Duration::from_millis(req.timeout_ms);
        let mut b = connect()?;
        let mut target = req.target;
        report.window_id = target.as_ref().map(|t| t.id);
        for (i, action) in req.actions.iter().enumerate() {
            let now = Instant::now();
            let (op, limit) = match action {
                Action::WaitWindow { timeout_ms, .. } => ("wait_window", *timeout_ms),
                Action::Click { .. } => ("click", 1000),
                Action::WaitClosed { timeout_ms } => ("wait_closed", *timeout_ms),
            };
            let deadline = end.min(now + Duration::from_millis(limit));
            let check = || {
                if cancel.load(Ordering::Relaxed) {
                    Err("cancelled")
                } else if Instant::now() >= deadline {
                    Err(if end == deadline {
                        "total_timeout"
                    } else {
                        "step_timeout"
                    })
                } else {
                    Ok(())
                }
            };
            let mut input_ns = None;
            let r = (|| {
                loop {
                    check()?;
                    match action {
                        Action::WaitWindow { title, .. } => {
                            if let Some(id) = b.find(title)? {
                                target = Some(Target {
                                    id,
                                    title: title.clone(),
                                });
                                report.window_id = Some(id);
                                break;
                            }
                        }
                        Action::Click { x, y, .. } => {
                            input_ns =
                                b.click(target.as_ref().ok_or("no_target")?, *x, *y, &check)?;
                            break;
                        }
                        Action::WaitClosed { .. } => {
                            if b.closed(target.as_ref().ok_or("no_target")?)? {
                                target = None;
                                break;
                            }
                        }
                    }
                    b.wait(
                        deadline
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(10)),
                    )?;
                }
                check()
            })();
            report.steps.push(Step {
                op,
                elapsed_ms: ms(now),
                ok: r.is_ok(),
                input_ns,
            });
            if let Err(e) = r {
                report.failed_index = Some(i);
                return Err(e);
            }
        }
        Ok(())
    })();
    report.elapsed_ms = ms(start);
    report.ok = result.is_ok();
    report.error = result.err();
    report
}
