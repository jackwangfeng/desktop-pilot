//! Session-local system audio. Only the authenticated viewer can drain samples.
//! PCM16LE mono at 24 kHz, delivered with live replies, never saved to disk.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_BYTES: usize = 24000 * 2 * 120 / 1000;
const MAX_AGE: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Pcm,
    Muted,
    Delta,
}

// Reset the predictor every packet so loss and reconnection can't desync audio.
fn pack(pcm: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    if pcm.len() < 128 {
        return None;
    }
    let mut last = 0i16;
    let mut delta = Vec::with_capacity(pcm.len());
    for b in pcm.chunks_exact(2) {
        let sample = i16::from_le_bytes([b[0], b[1]]);
        delta.extend_from_slice(&sample.wrapping_sub(last).to_le_bytes());
        last = sample;
    }
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(&delta).ok()?;
    enc.finish().ok().filter(|v| v.len() + 32 < pcm.len())
}

#[derive(Default)]
struct Buffer {
    listeners: Vec<std::sync::Weak<Mutex<Buffer>>>,
    enabled: bool,
    last: Option<Instant>,
    bytes: Vec<u8>,
}

#[derive(Clone, Default)]
pub struct AudioSink(Arc<Mutex<Buffer>>);

impl AudioSink {
    // Each viewer drains only its own bounded queue. Late joins never replay audio.
    pub(super) fn subscribe(&self) -> Self {
        let subscriber = Self::default();
        let mut state = self.0.lock().unwrap();
        subscriber.0.lock().unwrap().enabled = state.enabled;
        state.listeners.retain(|p| p.strong_count() > 0);
        state.listeners.push(Arc::downgrade(&subscriber.0));
        subscriber
    }

    /// Empty means the OS stream is ready, even when the device is silent.
    pub fn push(&self, pcm: &[u8]) {
        if !pcm.len().is_multiple_of(2) {
            return;
        }
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.listeners.retain(|p| {
            if let Some(q) = p.upgrade() {
                Self(q).push(pcm);
                true
            } else {
                false
            }
        });
        state.enabled = true;
        if pcm.is_empty() {
            return;
        }
        if state.last.is_some_and(|t| t.elapsed() > MAX_AGE) {
            state.bytes.clear();
        }
        state.last = Some(Instant::now());
        let pcm = &pcm[pcm.len().saturating_sub(MAX_BYTES)..];
        let excess = (state.bytes.len() + pcm.len()).saturating_sub(MAX_BYTES);
        state.bytes.drain(..excess);
        state.bytes.extend_from_slice(pcm);
    }

    pub fn disable(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.enabled = false;
        state.last = None;
        state.bytes.clear();
        for q in state.listeners.iter().filter_map(std::sync::Weak::upgrade) {
            Self(q).disable();
        }
    }

    #[cfg(test)]
    pub(super) fn discard(&self) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bytes
            .clear();
    }

    pub(super) fn attach(&self, reply: &mut Value, mode: Mode) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !state.enabled {
            return;
        }
        if reply["desktop"] == true {
            reply["soundModes"] = Value::Bool(true);
            if mode == Mode::Muted {
                state.bytes.clear();
                reply["audio"] = Value::String(String::new());
                return;
            }
            if state.last.is_some_and(|t| t.elapsed() > MAX_AGE) {
                state.bytes.clear();
            }
            let bytes = std::mem::take(&mut state.bytes);
            drop(state);
            if mode == Mode::Delta
                && let Some(packed) = pack(&bytes)
            {
                reply["audioDelta"] = Value::String(STANDARD.encode(packed));
            } else {
                reply["audio"] = Value::String(STANDARD.encode(bytes));
            }
            return;
        }
        state.bytes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requires_desktop_and_opt_in_and_never_replays() {
        let audio = AudioSink::default();
        let take = || {
            let mut r = json!({"desktop":true});
            audio.attach(&mut r, Mode::Pcm);
            r["audio"].clone()
        };
        assert!(take().is_null());
        audio.push(&[3]);
        assert!(take().is_null());
        audio.push(&[]);
        assert_eq!(take(), "");
        audio.push(&[1, 2]);
        let mut window = json!({});
        audio.attach(&mut window, Mode::Pcm);
        assert!(window.get("audio").is_none());
        assert_eq!(take(), "");
        audio.push(&[3, 4]);
        audio.discard();
        assert_eq!(take(), "");
        audio.push(&[5, 6]);
        assert_eq!(take(), STANDARD.encode([5, 6]));
        assert_eq!(take(), "");
        audio.disable();
        assert!(take().is_null());
    }

    #[test]
    fn drops_backlog_and_stale_sound() {
        let audio = AudioSink::default();
        let mut reply = json!({"desktop":true});
        audio.push(&vec![1; MAX_BYTES + 10]);
        audio.push(&[2, 3]);
        audio.attach(&mut reply, Mode::Pcm);
        let bytes = STANDARD.decode(reply["audio"].as_str().unwrap()).unwrap();
        assert_eq!(bytes.len(), MAX_BYTES);
        assert_eq!(&bytes[MAX_BYTES - 2..], &[2, 3]);
        audio.push(&[4, 5]);
        audio.0.lock().unwrap().last = Some(Instant::now() - Duration::from_secs(2));
        audio.attach(&mut reply, Mode::Pcm);
        assert_eq!(reply["audio"], "");
    }
}

#[test]
fn muted_discards_and_delta_is_lossless() {
    use std::io::Read;
    let a = AudioSink::default();
    let pcm: Vec<u8> = (0..2880)
        .flat_map(|i| {
            ((i as f64 * std::f64::consts::TAU * 440. / 24000.)
                .sin()
                .mul_add(32000., 0.) as i16)
                .to_le_bytes()
        })
        .collect();
    let take = |mode| {
        let mut r = serde_json::json!({"desktop":true});
        a.attach(&mut r, mode);
        r
    };
    a.push(&pcm);
    assert_eq!(take(Mode::Muted)["audio"], "");
    assert_eq!(take(Mode::Delta)["audio"], "");
    a.push(&pcm);
    let packet = take(Mode::Delta);
    let encoded = STANDARD
        .decode(packet["audioDelta"].as_str().unwrap())
        .unwrap();
    println!("audio {} -> {} bytes", pcm.len(), encoded.len());
    let mut delta = vec![];
    flate2::read::ZlibDecoder::new(encoded.as_slice())
        .read_to_end(&mut delta)
        .unwrap();
    let mut last = 0i16;
    for word in delta.chunks_exact_mut(2) {
        last = last.wrapping_add(i16::from_le_bytes([word[0], word[1]]));
        word.copy_from_slice(&last.to_le_bytes());
    }
    assert_eq!(delta, pcm);
}
