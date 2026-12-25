// A single outstanding capture overlaps encoding the preceding frame. Native
// graphics objects remain on their owning thread. Only CPU pixels cross it.
use super::{Capture, Display, Result, Sample};
use serde_json::Value;
#[path = "screen_snapshot.rs"]
mod snapshot;
use snapshot::{History, Snapshot};
use std::{
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Format {
    display: Display,
    generation: u64,
    quality: Option<u64>,
    cursor: bool,
}
struct Frame {
    revision: u64,
    key: Format,
    ready: Instant,
    width: usize,
    height: usize,
    rgb: Snapshot,
    cursor: Value,
    damage: Option<[i32; 4]>,
}

// There is only one consumer. A delayed reader may take the newest raw
// sample, but an encoded frame must never be skipped. Taking closes the slot.
struct Latest<T>(Mutex<Option<T>>);
impl<T> Latest<T> {
    fn take(&self) -> Result<T> {
        self.0
            .lock()
            .map_err(|_| "capture_failed")?
            .take()
            .ok_or("capture_failed")
    }
    fn replace(&self, value: T) -> Option<T> {
        let mut slot = self.0.lock().ok()?;
        slot.as_ref()?;
        slot.replace(value)
    }
}

struct Worker {
    tx: SyncSender<(Format, Snapshot, bool, u64)>,
    rx: Receiver<Arc<Latest<Result<Frame>>>>,
    pending: bool,
    revision: u64,
    pixels: Snapshot,
    free: Snapshot,
}
impl Worker {
    fn new() -> Result<Self> {
        let (tx, jobs) = sync_channel::<(Format, Snapshot, bool, u64)>(1);
        let (frames, rx) = sync_channel(1);
        thread::Builder::new()
            .name("pilot-capture".into())
            .spawn(move || {
                // In system mode, capture the same desktop as the input thread.
                let Ok(_desktop) = crate::system::attach() else {
                    return;
                };
                let mut source = Capture::default();
                let mut stamp = super::stamp::Stamp::default();
                let local_cursor = std::env::var_os("PILOT_CURSOR_TILE").as_deref()
                    != Some(std::ffi::OsStr::new("0"));
                let keep_fresh =
                    std::env::var_os("PILOT_LATEST").as_deref() == Some(std::ffi::OsStr::new("1"));
                let mut history = History::default();
                let mut task = None;
                let mut scratch = Snapshot::default();
                let mut job = jobs.recv().ok();
                while let Some((key, rgb, wait, revision)) = job.take() {
                    if !matches!(task,Some((display,_)) if display==key.display) {
                        drop(task.take());
                        task = Some((key.display, super::power::CaptureTask::join(key.display)));
                    }
                    let overlay = key.cursor
                        && local_cursor
                        && super::stream_size(key.display.size, true, key.quality)
                            == key.display.size;
                    let mut capture = |mut rgb: Snapshot| {
                        source.wait = wait;
                        source
                            .capture(key.display, true, key.quality, key.cursor && !overlay)
                            .map(|(w, h, _, cursor, damage)| (w, h, cursor, damage))
                            .and_then(|(width, height, cursor, damage)| {
                                history.record(source.revision, damage);
                                history.refresh(
                                    &mut rgb,
                                    &source.state.as_ref().ok_or("capture_failed")?.rgb,
                                    width,
                                );
                                let cursor = if overlay {
                                    rgb.cursor = stamp.paint(key.display, &mut rgb.bytes)?;
                                    serde_json::json!([])
                                } else {
                                    cursor
                                };
                                Ok(Frame {
                                    revision: source.revision,
                                    key,
                                    ready: Instant::now(),
                                    width,
                                    height,
                                    rgb,
                                    cursor,
                                    damage,
                                })
                            })
                    };
                    let result = capture(rgb);
                    let refresh =
                        wait && keep_fresh && result.as_ref().is_ok_and(|f| f.revision != revision);
                    let latest = Arc::new(Latest(Mutex::new(Some(result))));
                    if frames.send(latest.clone()).is_err() {
                        break;
                    }
                    if refresh {
                        // If the encoder has not consumed the pending capture
                        // after 6 ms, refresh for at most two additional samples.
                        // Stop on consumption, idle, disconnect or capture error.
                        for _ in 0..2 {
                            match jobs.recv_timeout(Duration::from_millis(6)) {
                                Ok(next) => {
                                    job = Some(next);
                                    break;
                                }
                                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                                Err(_) => {}
                            }
                            if Arc::strong_count(&latest) == 1 {
                                break;
                            }
                            let mut replacement = capture(std::mem::take(&mut scratch));
                            if let Ok(f) = &mut replacement {
                                f.damage = None;
                            }
                            let failed = replacement.is_err();
                            let Some(Ok(old)) = latest.replace(replacement) else {
                                break;
                            };
                            scratch = old.rgb;
                            if failed {
                                break;
                            }
                        }
                    }
                    if job.is_none() {
                        job = jobs.recv().ok();
                    }
                }
            })
            .map_err(|_| "capture_failed")?;
        Ok(Self {
            tx,
            rx,
            revision: 0,
            pending: false,
            pixels: Snapshot::default(),
            free: Snapshot::default(),
        })
    }
    fn start(&mut self, key: Format, wait: bool) -> Result<()> {
        self.tx
            .send((key, std::mem::take(&mut self.free), wait, self.revision))
            .map_err(|_| "capture_failed")?;
        self.pending = true;
        Ok(())
    }
    fn receive(&mut self) -> Result<Frame> {
        let frame = self
            .rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|_| "capture_failed")?;
        self.pending = false;
        frame.take()?
    }
    fn sample(&mut self, key: Format, barrier: bool, active: bool) -> Result<Frame> {
        let queued = if self.pending {
            let f = self.receive()?;
            if !barrier && f.key == key && f.ready.elapsed() < Duration::from_millis(28) {
                Some(f)
            } else {
                self.free = f.rgb;
                None
            }
        } else {
            None
        };
        let mut frame = if let Some(f) = queued {
            f
        } else {
            self.start(key, false)?;
            self.receive()?
        };
        std::mem::swap(&mut self.pixels, &mut frame.rgb);
        self.free = std::mem::take(&mut frame.rgb);
        self.revision = frame.revision;
        if active && !barrier {
            self.start(key, true)?;
        }
        Ok(frame)
    }
}

#[derive(Default)]
pub struct Stream {
    capture: Capture,
    worker: Option<Worker>,
    pub active: bool,
}

impl Stream {
    #[allow(clippy::too_many_arguments)]
    pub fn read(
        &mut self,
        display: Display,
        hd: bool,
        quality: Option<u64>,
        cursor: bool,
        generation: u64,
        fast: bool,
        barrier: bool,
    ) -> Result<Sample<'_>> {
        if hd
            && fast
            && std::env::var_os("PILOT_PIPELINE").as_deref() != Some(std::ffi::OsStr::new("0"))
        {
            if self.worker.is_none() {
                self.capture = Capture::default();
                self.worker = Some(Worker::new()?);
            }
            let key = Format {
                display,
                generation,
                quality,
                cursor,
            };
            match self
                .worker
                .as_mut()
                .unwrap()
                .sample(key, barrier, self.active)
            {
                Ok(frame) => {
                    return Ok((
                        frame.width,
                        frame.height,
                        &self.worker.as_ref().unwrap().pixels.bytes,
                        frame.cursor,
                        frame.damage,
                    ));
                }
                Err(error) => {
                    self.worker = None;
                    return Err(error);
                }
            }
        }
        self.worker = None;
        self.capture.capture(display, hd, quality, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_slot_only_keeps_latest_and_cannot_reopen() {
        let slot = Latest(Mutex::new(Some(1)));
        assert_eq!(slot.replace(2), Some(1));
        assert_eq!(slot.replace(3), Some(2));
        assert_eq!(slot.take(), Ok(3));
        assert_eq!(slot.replace(4), None);
        assert!(slot.take().is_err());
    }
}
