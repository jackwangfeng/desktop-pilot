//! Per-request CF_UNICODETEXT only. No clipboard listener or background polling.
use pilot_core::direct::Clipboard;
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
const MAX_BYTES: usize = 2048;
const UNAVAILABLE: &str = "clipboard_unavailable";
type Result<T> = std::result::Result<T, &'static str>;

pub struct SystemClipboard;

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
    let lower = text.to_ascii_lowercase();
    if [
        "pilot+ai://",
        "pilot+file://",
        "pilot+tls://",
        "pilot+relay://",
        "pilot://",
        "#web=",
    ]
    .iter()
    .any(|key| lower.contains(key))
    {
        return Err("clipboard_sensitive");
    }
    Ok(())
}

impl pilot_core::direct::CopySource for SystemClipboard {
    fn sequence(&self) -> Option<u32> {
        let seq = unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        (seq != 0).then_some(seq)
    }

    fn read_copy(&self) -> Result<String> {
        self.read()
    }
}

impl Clipboard for SystemClipboard {
    fn read(&self) -> Result<String> {
        let _open = Open::acquire()?;
        // The OS owns the handle. Copy at most MAX_BYTES UTF-16 units plus
        // the terminator before unlocking and closing the clipboard.
        let mut units = [0u16; MAX_BYTES + 1];
        let end = unsafe {
            let handle = HGLOBAL(GetClipboardData(TEXT).map_err(|_| UNAVAILABLE)?.0);
            let n = (GlobalSize(handle) / 2).min(units.len());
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
        check(&text)?;
        Ok(text)
    }

    fn write(&self, text: &str) -> Result<()> {
        check(text)?;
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
            let _open = Open::acquire()?;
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
    fn rejects_credentials_and_invalid_text() {
        for text in [
            "",
            "a\0b",
            "Invite PILOT+TLS://example",
            "Invite PILOT+AI://example",
            "Invite pilot+File://example",
            "pilot://local",
            "https://host/#web=test",
        ] {
            assert!(check(text).is_err());
        }
        assert!(check(&"😀".repeat(512)).is_ok());
        assert!(check(&"😀".repeat(513)).is_err());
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
        assert!(
            SystemClipboard
                .write("https://example/#web=example")
                .is_err()
        );
        assert_eq!(SystemClipboard.read().unwrap(), value);
    }
}
