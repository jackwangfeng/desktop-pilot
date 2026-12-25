//! Per-request CF_UNICODETEXT only. No clipboard listener or background polling.
use pilot_core::direct::{Clipboard, CopySource};
use std::sync::Mutex;
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
            },
            Memory::{
                GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
            },
            Ole::CF_UNICODETEXT,
        },
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE},
    },
    core::w,
};

const TEXT: u32 = CF_UNICODETEXT.0 as u32;
const MAX_BYTES: usize = pilot_core::direct::MAX_CLIPBOARD_BYTES;
const UNAVAILABLE: &str = "clipboard_unavailable";
type Result<T> = std::result::Result<T, &'static str>;

pub struct SystemClipboard;
// Do not send a viewer's explicit paste back as a new remote copy.
static PASTE_SEQUENCE: Mutex<Option<u32>> = Mutex::new(None);

// A write with a null owner can empty the clipboard and then fail to publish.
// Use a message-only window on the calling thread instead of borrowing Flutter's.
struct Owner(HWND);
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

struct Open {
    _owner: Owner,
}
impl Open {
    fn for_write(paste: bool) -> Result<Self> {
        // Clipboard managers can briefly hold the clipboard. Retry only
        // acquisition, never the write or the Ctrl+V after it.
        let mut retries = if paste { 5 } else { 0 };
        loop {
            match Open::acquire() {
                Err(UNAVAILABLE) if retries > 0 => {
                    retries -= 1;
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
                other => return other,
            }
        }
    }

    fn acquire() -> Result<Self> {
        crate::screen::dimensions()?;
        unsafe {
            let owner = Owner(
                CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    w!(""),
                    Default::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
                .map_err(|_| UNAVAILABLE)?,
            );
            OpenClipboard(Some(owner.0)).map_err(|_| UNAVAILABLE)?;
            Ok(Self { _owner: owner })
        }
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

// A successful SetClipboardData transfers the allocation to Windows.
struct Allocation(HGLOBAL);
impl Drop for Allocation {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalFree(Some(self.0));
        }
    }
}

fn check(text: &str) -> Result<()> {
    if text.len() > MAX_BYTES || text.is_empty() || text.contains('\0') {
        return Err("invalid_clipboard");
    }
    Ok(())
}

impl pilot_core::direct::CopySource for SystemClipboard {
    fn sequence(&self) -> Option<u32> {
        let seq = unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        (seq != 0).then_some(seq)
    }

    fn read_copy(&self) -> Result<String> {
        let last = PASTE_SEQUENCE.try_lock().map_err(|_| UNAVAILABLE)?;
        if self.sequence() == *last {
            return Err("local_paste");
        }
        self.read()
    }
}

impl Clipboard for SystemClipboard {
    fn read(&self) -> Result<String> {
        let _open = Open::acquire()?;
        let text = Self::read_open(MAX_BYTES)?;
        check(&text)?;
        Ok(text)
    }

    fn write(&self, text: &str) -> Result<()> {
        check(text)?;
        self.publish(text, false)
    }
}

impl SystemClipboard {
    fn read_open(limit: usize) -> Result<String> {
        // The OS owns the handle. Copy at most the requested number of UTF-16 units plus
        // the terminator before unlocking and closing the clipboard.
        let mut units = Vec::new();
        let end = unsafe {
            let handle = HGLOBAL(GetClipboardData(TEXT).map_err(|_| UNAVAILABLE)?.0);
            let n = (GlobalSize(handle) / 2).min(limit + 1);
            units.resize(n, 0u16);
            let src = GlobalLock(handle).cast::<u16>();
            if src.is_null() {
                return Err(UNAVAILABLE);
            }
            let mut end = None;
            for (i, unit) in units[..n].iter_mut().enumerate() {
                *unit = src.add(i).read();
                if *unit == 0 {
                    end = Some(i);
                    break;
                }
            }
            let _ = GlobalUnlock(handle);
            end.ok_or("invalid_clipboard")?
        };
        let text = String::from_utf16(&units[..end]).map_err(|_| "invalid_clipboard")?;
        Ok(text)
    }

    pub fn prepare_paste(&self, text: &str) -> Result<()> {
        check(text)?;
        let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        let mut last = PASTE_SEQUENCE.lock().map_err(|_| UNAVAILABLE)?;
        self.publish(&text, true)?;
        // Windows can advance the sequence again when CloseClipboard publishes
        // synthesized formats. Verify the final text while holding a new lock.
        let _open = Open::for_write(true)?;
        if Self::read_open(2 * MAX_BYTES)? != text {
            return Err(UNAVAILABLE);
        }
        *last = Some(self.sequence().ok_or(UNAVAILABLE)?);
        Ok(())
    }

    fn publish(&self, text: &str, paste: bool) -> Result<()> {
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        unsafe {
            let block = Allocation(
                GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, units.len() * 2)
                    .map_err(|_| UNAVAILABLE)?,
            );
            let dest = GlobalLock(block.0).cast::<u16>();
            if dest.is_null() {
                return Err(UNAVAILABLE);
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), dest, units.len());
            let _ = GlobalUnlock(block.0);
            // Prepare the entire payload before replacing the previous content.
            let _open = Open::for_write(paste)?;
            EmptyClipboard().map_err(|_| UNAVAILABLE)?;
            SetClipboardData(TEXT, Some(HANDLE(block.0.0))).map_err(|_| UNAVAILABLE)?;
            std::mem::forget(block);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_links_and_rejects_invalid_text() {
        for text in ["", "a\0b"] {
            assert!(check(text).is_err());
        }
        for text in [
            "Invite PILOT+TLS://example",
            "Invite PILOT+AI://example",
            "Invite pilot+File://example",
            "pilot://local",
            "https://host/#web=test",
        ] {
            assert!(check(text).is_ok());
        }
        assert!(check(&"😀".repeat(MAX_BYTES / 4)).is_ok());
        assert!(check(&"😀".repeat(MAX_BYTES / 4 + 1)).is_err());
    }

    #[test]
    #[ignore = "replaces the system clipboard, run only on an isolated test desktop"]
    fn isolated_clipboard_roundtrip() {
        use pilot_core::direct::CopySource;
        SystemClipboard.write("initial").unwrap();
        let before = SystemClipboard.sequence().unwrap();
        let value = "DesktopPilot\r\n中文 😀";
        SystemClipboard.write(value).unwrap();
        let after = SystemClipboard.sequence().unwrap();
        assert_ne!(before, after);
        assert_eq!(SystemClipboard.read_copy().unwrap(), value);
        assert_eq!(SystemClipboard.sequence(), Some(after));
        assert_eq!(SystemClipboard.read().unwrap(), value);
        for link in ["https://example/#web=example", "pilot+tls://private"] {
            SystemClipboard.write(link).unwrap();
            assert_eq!(SystemClipboard.read_copy().unwrap(), link);
        }
    }
}
