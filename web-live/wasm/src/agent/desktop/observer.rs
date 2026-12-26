//! Independent seat with no input grant. Only the latest frame crosses threads.
//! Never use this decoder's sequence or controls to authorize a write.
use super::*;
use std::sync::{Arc, Mutex};

pub(super) struct Image {
    pub seq: u64,
    pub width: usize,
    pub height: usize,
    pub rgb: Arc<Vec<u8>>,
    pub digest: String,
    pub at: Instant,
    pub history: Value,
    pub alert: bool,
}

type Latest = Mutex<Result<Arc<Image>, &'static str>>;
type Slot = Arc<Latest>;
type Reader = (std::sync::Weak<Latest>, u64);

// Weak references let the foreground protocol poll while a native input is blocked.
// Closing a subscription revokes access even if a caller keeps this handle.
#[derive(Default, Clone)]
pub(super) struct Tap(Arc<Mutex<Option<Reader>>>);
impl Tap {
    pub fn bind(&self, observer: Option<(&Observer, u64)>) {
        *self.0.lock().unwrap() = observer.map(|(o, fps)| (Arc::downgrade(&o.slot), fps));
    }
    pub fn read(&self) -> Result<(Arc<Image>, u64), &'static str> {
        let (slot, fps) = self
            .0
            .lock()
            .unwrap()
            .clone()
            .ok_or("parallel_images_required")?;
        let slot = slot.upgrade().ok_or("observer_closed")?;
        Ok((latest(&slot)?, fps))
    }
}

pub(super) struct Observer {
    slot: Slot,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for Observer {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
impl Observer {
    pub fn new(viewer: &super::super::lan::Viewer, fps: u64) -> Result<Self, &'static str> {
        let mut reader = State::new(Agent::default(), false);
        reader.viewer = Some(viewer.clone());
        Self::spawn(reader, fps)
    }
    fn spawn(mut reader: State, fps: u64) -> Result<Self, &'static str> {
        let slot: Slot = Arc::new(Mutex::new(Err("observer_starting")));
        let latest = slot.clone();
        let (stop, rx) = mpsc::channel();
        let (signal, ready) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("desktop-observer".into())
            .spawn(move || {
                let mut monitor = perception::Monitor::default();
                let mut first = true;
                let mut pixels = Arc::new(vec![]);
                let mut digest = String::new();
                let tick = Duration::from_millis(1000u64.div_ceil(fps));
                loop {
                    let at = Instant::now();
                    let result = reader.read_observation(false).and_then(|(_, frame)| {
                        if frame.control {
                            return Err("unexpected_observer_grant");
                        }
                        let d = &reader.client.decoder;
                        monitor.frame(d.seq, (d.width, d.height), &d.rgb, false);
                        if digest != d.digest || pixels.len() != d.rgb.len() {
                            pixels = Arc::new(d.rgb.clone());
                            digest.clone_from(&d.digest);
                        }
                        let mut history = json!({});
                        monitor.report(&mut history);
                        Ok(Arc::new(Image {
                            seq: d.seq,
                            width: d.width,
                            height: d.height,
                            rgb: pixels.clone(),
                            digest: digest.clone(),
                            at: Instant::now(),
                            history,
                            alert: monitor.interrupted(),
                        }))
                    });
                    let status = result.as_ref().map(|_| ()).map_err(|e| *e);
                    *latest.lock().unwrap() = result;
                    if first {
                        let _ = signal.send(status);
                        first = false;
                    }
                    if status.is_err()
                        || !matches!(
                            rx.recv_timeout(tick.saturating_sub(at.elapsed())),
                            Err(RecvTimeoutError::Timeout)
                        )
                    {
                        break;
                    }
                }
            })
            .map_err(|_| "observer_unavailable")?;
        let observer = Self {
            slot,
            stop,
            worker: Some(worker),
        };
        ready.recv().map_err(|_| "observer_unavailable")??;
        Ok(observer)
    }
    pub fn latest(&self) -> Result<Arc<Image>, &'static str> {
        latest(&self.slot)
    }
}
fn latest(slot: &Slot) -> Result<Arc<Image>, &'static str> {
    let image = slot.lock().map_err(|_| "observer_failed")?.clone()?;
    if image.at.elapsed() > Duration::from_secs(4) {
        return Err("observer_stale");
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(control: bool) -> State {
        let mut seq = 0;
        let agent = Agent::local(move |q| {
            assert!(q.get("input").is_none() && q.get("guidedControls").is_none());
            seq += 1;
            let mut bytes = vec![];
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let pixel = [seq as u8, 0, 0];
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&pixel)
                .unwrap();
            Ok(json!({"ok":true,"desktop":true,"control":control,
                "window":{"title":"test","xid":0,"rect":[0,0,1,1]},"controls":[],
                "video":{"seq":seq,"kind":"full","base":null,"size":[1,1],"sha256":crate::frame_digest(&pixel),
                "blocks":[[0,0,STANDARD.encode(bytes)]]}}))
        });
        State::new(agent, false)
    }
    #[test]
    fn passive_lane_advances_without_controller_and_revokes_tap() {
        let o = Observer::spawn(fixture(false), 15).unwrap();
        let tap = Tap::default();
        tap.bind(Some((&o, 15)));
        let mut at = None;
        let first = streams::peek(&tap, &mut at).unwrap();
        assert!(first["view"].is_null() && first["frame"].is_null());
        assert_eq!(streams::peek(&tap, &mut at).unwrap()["ready"], false);
        let deadline = Instant::now() + Duration::from_secs(2);
        while o.latest().unwrap().seq <= first["seq"].as_u64().unwrap() && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(10));
        }
        let next = streams::peek(&tap, &mut None).unwrap();
        assert_ne!(first["png_base64"], next["png_base64"]);
        drop(o);
        assert!(tap.read().is_err());
    }
    #[test]
    fn refuses_input_grant_on_observer() {
        assert!(matches!(
            Observer::spawn(fixture(true), 4),
            Err("unexpected_observer_grant")
        ));
    }
}
