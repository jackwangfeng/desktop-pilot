//! WASAPI output loopback and playback. Both open a render endpoint only.
//! Keep every COM interface on its own worker and join before releasing the DLL.
use pilot_core::direct::AudioSink;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::{
    Win32::{Media::Audio::*, System::Com::*},
    core::Result,
};

const RATE: u32 = 24_000;
const POLL: Duration = Duration::from_millis(5);

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Mix {
    rate: u32,
    stride: usize,
    float: bool,
}

impl Mix {
    unsafe fn read(p: *const WAVEFORMATEX) -> Option<Self> {
        let f = unsafe { *p };
        let format = match f.wFormatTag {
            1 => 1,
            3 => 3,
            0xfffe if f.cbSize >= 22 => {
                let sub = unsafe { (*p.cast::<WAVEFORMATEXTENSIBLE>()).SubFormat };
                match sub.to_u128() {
                    0x00000001_0000_0010_8000_00aa00389b71 => 1,
                    0x00000003_0000_0010_8000_00aa00389b71 => 3,
                    _ => return None,
                }
            }
            _ => return None,
        };
        let float = match (format, f.wBitsPerSample) {
            (1, 16) => false,
            (3, 32) => true,
            _ => return None,
        };
        let stride = usize::from(f.nBlockAlign);
        let (rate, channels) = (f.nSamplesPerSec, f.nChannels);
        if !(8000..=384000).contains(&rate)
            || !(1..=32).contains(&channels)
            || stride != usize::from(f.nChannels) * if float { 4 } else { 2 }
        {
            return None;
        }
        Some(Self {
            rate: f.nSamplesPerSec,
            stride,
            float,
        })
    }

    fn mono(&self, frame: &[u8]) -> f32 {
        if self.float {
            frame
                .chunks_exact(4)
                .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
                .sum::<f32>()
                * 32768.0
                / (self.stride / 4) as f32
        } else {
            frame
                .chunks_exact(2)
                .map(|v| i16::from_le_bytes([v[0], v[1]]) as f32)
                .sum::<f32>()
                / (self.stride / 2) as f32
        }
    }

    fn write(&self, frame: &mut [u8], sample: f32) {
        if self.float {
            let v = (sample / 32768.0).to_le_bytes();
            for dst in frame.chunks_exact_mut(4) {
                dst.copy_from_slice(&v);
            }
        } else {
            let v = (sample as i16).to_le_bytes();
            for dst in frame.chunks_exact_mut(2) {
                dst.copy_from_slice(&v);
            }
        }
    }
}

fn with_client(loopback: bool, run: impl FnOnce(&IAudioClient, Mix) -> Result<()>) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apt = Apartment;
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let p = client.GetMixFormat()?;
        let mix = Mix::read(p);
        let flags = if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        };
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 800_000, 0, p, None);
        CoTaskMemFree(Some(p.cast()));
        init?;
        if let Some(mix) = mix {
            run(&client, mix)?;
        }
        Ok(())
    }
}

// Integrate samples over each output interval. Fractional phase spans packets,
// including at nonintegral ratios like 44.1 kHz -> 24 kHz.
#[derive(Default)]
struct Downmix {
    phase: u32,
    sum: f32,
}
impl Downmix {
    fn add(&mut self, rate: u32, sample: f32, out: &mut Vec<u8>) {
        let mut remaining = RATE;
        while remaining != 0 {
            let n = remaining.min(rate - self.phase);
            self.sum += sample * n as f32;
            remaining -= n;
            self.phase += n;
            if self.phase == rate {
                out.extend_from_slice(&((self.sum / rate as f32) as i16).to_le_bytes());
                self.sum = 0.0;
                self.phase = 0;
            }
        }
    }
}

pub struct Capture {
    stop: mpsc::Sender<()>,
    worker: Option<JoinHandle<()>>,
}
impl Capture {
    pub fn start(sink: AudioSink) -> std::result::Result<Self, &'static str> {
        let (stop, wait) = mpsc::channel();
        let (ready, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("pilot-loopback".into())
            .spawn(move || {
                let _ = with_client(true, |client, mix| unsafe {
                    let input: IAudioCaptureClient = client.GetService()?;
                    client.Start()?;
                    sink.push(&[]);
                    let _ = ready.send(());
                    let mut down = Downmix::default();
                    let mut pcm = Vec::new();
                    while matches!(
                        wait.recv_timeout(POLL),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        if input.GetNextPacketSize()? == 0 {
                            continue;
                        }
                        let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                        input.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                        pcm.clear();
                        let silent =
                            flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                        for i in 0..frames as usize {
                            let sample = if silent {
                                0.0
                            } else {
                                mix.mono(std::slice::from_raw_parts(
                                    data.add(i * mix.stride),
                                    mix.stride,
                                ))
                            };
                            down.add(mix.rate, sample, &mut pcm);
                        }
                        input.ReleaseBuffer(frames)?;
                        if !pcm.is_empty() {
                            sink.push(&pcm);
                        }
                    }
                    client.Stop()
                });
                sink.disable();
            })
            .map_err(|_| "audio_unavailable")?;
        let capture = Self {
            stop,
            worker: Some(worker),
        };
        rx.recv_timeout(Duration::from_secs(3))
            .map_err(|_| "audio_unavailable")?;
        Ok(capture)
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
struct Queue {
    samples: VecDeque<i16>,
    stopped: bool,
}
struct Player {
    queue: Arc<Mutex<Queue>>,
    worker: JoinHandle<()>,
}
impl Player {
    fn open() -> Option<Self> {
        let queue = Arc::new(Mutex::new(Queue::default()));
        let pending = queue.clone();
        let worker = thread::Builder::new()
            .name("pilot-playback".into())
            .spawn(move || {
                let _ = with_client(false, |client, mix| unsafe {
                    let output: IAudioRenderClient = client.GetService()?;
                    let capacity = client.GetBufferSize()?;
                    let mut phase = 0;
                    let mut last = 0.0;
                    let mut started = false;
                    loop {
                        let room = capacity.saturating_sub(client.GetCurrentPadding()?);
                        {
                            let mut q = pending.lock().unwrap_or_else(|p| p.into_inner());
                            if q.stopped {
                                break;
                            }
                            let n = room.min((q.samples.len() as u32 * mix.rate - phase) / RATE);
                            if n > 0 {
                                let dst = output.GetBuffer(n)?;
                                for i in 0..n as usize {
                                    let next = *q.samples.front().unwrap() as f32;
                                    let value =
                                        last + (next - last) * phase as f32 / mix.rate as f32;
                                    mix.write(
                                        std::slice::from_raw_parts_mut(
                                            dst.add(i * mix.stride),
                                            mix.stride,
                                        ),
                                        value,
                                    );
                                    phase += RATE;
                                    while phase >= mix.rate {
                                        last = q.samples.pop_front().unwrap() as f32;
                                        phase -= mix.rate;
                                    }
                                }
                                output.ReleaseBuffer(n, 0)?;
                                if !started {
                                    client.Start()?;
                                    started = true;
                                }
                            }
                        }
                        thread::sleep(POLL);
                    }
                    client.Stop()
                });
            })
            .ok()?;
        Some(Self { queue, worker })
    }
    fn stop(self) {
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).stopped = true;
        let _ = self.worker.join();
    }
}
static PLAYER: Mutex<Option<Player>> = Mutex::new(None);

/// # Safety
/// For positive length, data must point to that many readable bytes until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pilot_audio_play(data: *const u8, len: i32) {
    let mut slot = PLAYER.lock().unwrap_or_else(|p| p.into_inner());
    if (len == 0 || slot.as_ref().is_some_and(|p| p.worker.is_finished()))
        && let Some(player) = slot.take()
    {
        player.stop();
    }
    if data.is_null() || !(2..=48000).contains(&len) || len % 2 != 0 {
        return;
    }
    if slot.is_none() {
        *slot = Player::open();
    }
    if let Some(player) = slot.as_ref() {
        let pcm = unsafe { std::slice::from_raw_parts(data, len as usize) };
        let mut q = player.queue.lock().unwrap_or_else(|p| p.into_inner());
        q.samples.extend(
            pcm.chunks_exact(2)
                .map(|p| i16::from_le_bytes([p[0], p[1]])),
        );
        let excess = q.samples.len().saturating_sub((RATE / 5) as usize);
        q.samples.drain(..excess);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_tracks_fractional_phase_across_packets() {
        for rate in [8000, 44100, 48000, 96000] {
            let mut down = Downmix::default();
            let mut count = 0;
            for _ in 0..100 {
                let mut packet = Vec::new();
                for _ in 0..rate / 100 {
                    down.add(rate, 4096.0, &mut packet);
                }
                count += packet.len();
                assert!(packet.chunks_exact(2).all(|v| v == 4096_i16.to_le_bytes()));
            }
            assert_eq!(count, RATE as usize * 2);
            assert_eq!(down.phase, 0);
        }
    }

    #[test]
    fn mix_handles_stereo_and_saturates_full_scale() {
        for float in [true, false] {
            let mix = Mix {
                rate: 48000,
                stride: if float { 8 } else { 4 },
                float,
            };
            let mut stereo = vec![0; mix.stride];
            mix.write(&mut stereo, 16384.0);
            assert_eq!(mix.mono(&stereo), 16384.0);
            stereo[..mix.stride / 2].fill(0);
            assert_eq!(mix.mono(&stereo), 8192.0);
        }
        let mut down = Downmix::default();
        let mut pcm = Vec::new();
        for sample in [32768.0, -32768.0] {
            down.add(RATE, sample, &mut pcm);
        }
        assert_eq!(pcm, [0xff, 0x7f, 0, 0x80]);
    }
}
