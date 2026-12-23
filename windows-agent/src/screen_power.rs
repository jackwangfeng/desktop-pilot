// QXL can stop presenting altogether after Windows turns the monitor off.
// Keep this limited to a single virtual output during a desktop connection.
use super::{Display, output::is_qxl};
use std::time::{Duration, Instant};
use windows::Win32::System::Power::{ES_DISPLAY_REQUIRED, SetThreadExecutionState};

pub(super) struct Awake {
    next: Instant,
    remaining: u8,
}

impl Awake {
    pub fn tick(&mut self) {
        let now = Instant::now();
        if now < self.next {
            return;
        }
        // Pulse the display timer, without changing persistent thread power
        // flags. Windows may ignore the first wake immediately after power-off.
        unsafe {
            SetThreadExecutionState(ES_DISPLAY_REQUIRED);
        }
        self.next = now + Duration::from_secs(if self.remaining > 0 { 2 } else { 30 });
        self.remaining = self.remaining.saturating_sub(1);
    }

    pub fn for_display(display: Display) -> Option<Self> {
        if super::monitors().ok()?.as_slice() != [display]
            || std::env::var_os("PILOT_QXL_WAKE").as_deref() == Some(std::ffi::OsStr::new("0"))
        {
            return None;
        }
        if !is_qxl(display) {
            return None;
        }
        let mut lease = Self {
            next: Instant::now(),
            remaining: 4,
        };
        lease.tick();
        Some(lease)
    }
}

// Only the dedicated screen worker joins the Windows multimedia capture
// task. The OS controls scheduling and the handle is reverted on this thread.
pub(super) struct CaptureTask(windows::Win32::Foundation::HANDLE);

impl CaptureTask {
    pub fn join(display: Display) -> Option<Self> {
        use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
        let enabled = match std::env::var("PILOT_CAPTURE_MMCSS").as_deref() {
            Ok("0") => false,
            Ok("1") => true,
            _ => is_qxl(display),
        };
        if !enabled {
            return None;
        }
        let mut index = 0;
        // SAFETY: the task name is NUL-terminated and the index starts at zero.
        unsafe {
            AvSetMmThreadCharacteristicsW(windows::core::w!("Capture"), &mut index)
                .ok()
                .map(Self)
        }
    }
}

impl Drop for CaptureTask {
    fn drop(&mut self) {
        // SAFETY: only the worker that joined the task owns this handle.
        unsafe {
            let _ = windows::Win32::System::Threading::AvRevertMmThreadCharacteristics(self.0);
        }
    }
}
