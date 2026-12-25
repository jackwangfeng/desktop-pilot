//! Embedded Windows endpoint for DesktopPilot. No listener until host_start.
#![cfg(windows)]
mod audio;
mod desktop_apps;
mod clipboard;
mod host;
pub use host::LocalWindow;
mod input;
mod local_desktop;
pub mod resident;
pub use local_desktop::LocalDesktop;
mod screen;
mod system;
pub mod uia;
pub mod window;

use pilot_core::direct::{self, Direct};
use serde_json::{Value, json};
use std::{
    ffi::{CString, c_char},
    net::Ipv4Addr,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex},
};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_F10,
};
const STOP_ID: i32 = 0x4450;

struct Active {
    ai: bool,
    display: Option<screen::Display>,
    write: bool,
    server: host::Server,
    endpoint: String,
    direct: Option<Direct>,
    capture: Option<audio::Capture>,
}

impl Active {
    fn refresh_display(&self) -> bool {
        let reason = match self.server.display_state() {
            Ok(reason) => reason,
            Err("probe_busy") => return true,
            Err(_) => return false,
        };
        let available = reason.is_none();
        if available && !self.server.paused() {
            return true;
        }
        // Mark viewers interrupted before releasing capture. On resume the
        // local endpoint must be ready before another request is admitted.
        if available {
            self.server.pause(false);
        }
        if let Some(direct) = &self.direct {
            direct.set_desktop_pause(reason);
        }
        if !available {
            self.server.pause(true);
        }
        true
    }

    fn stop(self) {
        if self.display.is_some() || self.ai {
            // Flutter uses the merged platform thread for start and stop.
            unsafe {
                let _ = UnregisterHotKey(None, STOP_ID);
            }
        }
        drop(self.capture);
        drop(self.direct);
        self.server.stop();
    }
}

static HOST: Mutex<Option<Active>> = Mutex::new(None);

fn exported(f: impl FnOnce() -> Result<Value, &'static str>) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(f)).unwrap_or(Err("host_failure"));
    let reply = result.unwrap_or_else(|error| json!({"ok":false,"error":error}));
    // JSON escapes all embedded NULs.
    CString::new(reply.to_string()).unwrap().into_raw()
}

#[unsafe(no_mangle)]
pub extern "C" fn host_list() -> *mut c_char {
    exported(|| Ok(json!({"ok":true,"windows":window::list()?})))
}

#[unsafe(no_mangle)]
pub extern "C" fn host_start(xid: u32, desktop: u32, write: u32) -> *mut c_char {
    start(xid, desktop, write, None, None)
}

/// Separate invitation class, never converted to a native or browser viewer.
#[unsafe(no_mangle)]
pub extern "C" fn host_start_ai(xid: u32, ip: u32, write: u32) -> *mut c_char {
    start(xid, 0, write, Some(Ipv4Addr::from(ip).to_string()), None)
}

#[unsafe(no_mangle)]
pub extern "C" fn host_start_ai_desktop(xid: u32, ip: u32, write: u32) -> *mut c_char {
    start(xid, 1, write, Some(Ipv4Addr::from(ip).to_string()), None)
}

#[unsafe(no_mangle)]
pub extern "C" fn host_monitors() -> *mut c_char {
    exported(|| Ok(json!({"ok":true,"monitors":screen::options()?})))
}

#[unsafe(no_mangle)]
pub extern "C" fn host_start_monitor(key: u64, write: u32) -> *mut c_char {
    start(0, 2, write, None, Some(key))
}

fn start(
    xid: u32,
    desktop: u32,
    write: u32,
    ai_bind: Option<String>,
    monitor: Option<u64>,
) -> *mut c_char {
    exported(|| {
        let mut slot = HOST.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(previous) = slot.take() {
            previous.stop();
        }
        // Mode 2 is a primary display, never an implicit fallback for a missing HWND.
        let screen = desktop == 2;
        if (xid == 0) != screen || desktop > 2 || write > 1 {
            return Err("invalid_options");
        }
        let display = screen.then(|| screen::select(monitor)).transpose()?;
        let (server, uri) = host::Server::start(xid, desktop == 1, write == 1, display)?;
        // WM_HOTKEY is consumed by the native runner even when minimized.
        if (screen || ai_bind.is_some())
            && unsafe {
                RegisterHotKey(
                    None,
                    STOP_ID,
                    MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    VK_F10.0.into(),
                )
            }
            .is_err()
        {
            server.stop();
            return Err("shortcut_busy");
        }
        let mut active = Active {
            ai: ai_bind.is_some(),
            display,
            write: write == 1,
            server,
            endpoint: uri.clone(),
            direct: None,
            capture: None,
        };
        let invitation = if let Some(bind) = ai_bind {
            let create = if desktop == 1 {
                Direct::start_ai_desktop
            } else {
                Direct::start_ai
            };
            let direct = match create(&uri, &bind, write == 1) {
                Ok(direct) => direct,
                Err(error) => {
                    active.stop();
                    return Err(error);
                }
            };
            let invite = direct.uri().to_owned();
            active.direct = Some(direct);
            invite
        } else {
            uri
        };
        *slot = Some(active);
        Ok(json!({"ok":true,"uri":invitation}))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn host_addresses() -> *mut c_char {
    exported(|| Ok(json!({"ok":true,"addresses":direct::addresses()})))
}

/// Publish with the permissions chosen at start. 0xc0a80001 is 192.168.0.1.
#[unsafe(no_mangle)]
pub extern "C" fn host_direct(ip: u32) -> *mut c_char {
    publish(ip, None)
}

#[unsafe(no_mangle)]
pub extern "C" fn host_invite(ip: u32, prefer_default: u32) -> *mut c_char {
    publish(ip, Some((prefer_default == 1, false)))
}

#[unsafe(no_mangle)]
pub extern "C" fn host_invite_fixed(ip: u32, prefer_default: u32) -> *mut c_char {
    publish(ip, Some((prefer_default == 1, true)))
}

fn publish(ip: u32, invitation: Option<(bool, bool)>) -> *mut c_char {
    exported(|| {
        let mut slot = HOST.lock().unwrap_or_else(|p| p.into_inner());
        let active = slot.as_mut().filter(|a| !a.ai).ok_or("not_sharing")?;
        // Replacing an invite revokes the previous listener even on failure.
        drop(active.capture.take());
        drop(active.direct.take());
        let bind = Ipv4Addr::from(ip).to_string();
        let direct = match invitation {
            Some((prefer_default, true)) => {
                Direct::start_fixed_invitation(&active.endpoint, &bind, prefer_default)?
            }
            Some((prefer_default, false)) => {
                Direct::start_invitation(&active.endpoint, &bind, prefer_default)?
            }
            None => Direct::start_configured(&active.endpoint, &bind)?,
        };
        if active.write && active.display.is_some() {
            active.server.enable_input(&direct);
        }
        let reply = json!({"ok":true,"uri":direct.uri()});
        direct.pause_desktop(active.server.paused());
        active.direct = Some(direct);
        Ok(reply)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn host_access(id: u32) -> *mut c_char {
    exported(|| {
        let slot = HOST.lock().unwrap_or_else(|p| p.into_inner());
        slot.as_ref()
            .filter(|s| !s.ai)
            .and_then(|s| s.direct.as_ref())
            .ok_or("not_sharing")?
            .access_info(id)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn host_relay_status() -> i32 {
    catch_unwind(|| {
        HOST.lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|s| s.direct.as_ref())
            .map_or(0, Direct::relay_status)
    })
    .unwrap_or(0)
}

/// This optional grant belongs to one writable LAN desktop invitation.
#[unsafe(no_mangle)]
pub extern "C" fn host_clipboard() -> *mut c_char {
    grant_clipboard(None)
}

#[unsafe(no_mangle)]
pub extern "C" fn host_copy_out() -> *mut c_char {
    grant_clipboard(Some(true))
}

#[unsafe(no_mangle)]
pub extern "C" fn host_stop_copy_out() -> *mut c_char {
    grant_clipboard(Some(false))
}

fn grant_clipboard(copies_only: Option<bool>) -> *mut c_char {
    exported(|| {
        let mut slot = HOST.lock().unwrap_or_else(|p| p.into_inner());
        let active = slot
            .as_mut()
            .filter(|s| !s.ai && s.display.is_some() && s.write)
            .ok_or("read_only")?;
        let direct = active.direct.as_mut().ok_or("not_sharing")?;
        match copies_only {
            Some(true) => direct.enable_copy_out(Arc::new(clipboard::SystemClipboard)),
            Some(false) => direct.disable_copy_out(),
            None => direct.enable_clipboard(Arc::new(clipboard::SystemClipboard)),
        }
        Ok(json!({"ok":true}))
    })
}

/// System output is a separate opt-in after an explicit desktop LAN share.
/// A replacement invitation never inherits the previous audio grant.
#[unsafe(no_mangle)]
pub extern "C" fn host_audio() -> *mut c_char {
    exported(|| {
        let mut slot = HOST.lock().unwrap_or_else(|p| p.into_inner());
        let active = slot
            .as_mut()
            .filter(|s| s.display.is_some())
            .ok_or("not_sharing")?;
        let sink = active.direct.as_ref().ok_or("not_sharing")?.audio_sink();
        drop(active.capture.take());
        active.capture = Some(audio::Capture::start(sink)?);
        Ok(json!({"ok": true}))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn host_active() -> i32 {
    let mut slot = HOST.lock().unwrap_or_else(|p| p.into_inner());
    if slot.as_ref().is_some_and(|s| {
        (s.ai && !s.direct.as_ref().is_some_and(Direct::active)) || !s.refresh_display()
    }) && let Some(expired) = slot.take()
    {
        expired.stop();
    }
    match slot.as_ref() {
        None => 0,
        Some(active) if active.server.paused() => 2,
        Some(_) => 1,
    }
}

// WM_DISPLAYCHANGE can be generated by ChangeDisplaySettingsExW. Validate
// against the session's active pin, not the startup dimensions.
#[unsafe(no_mangle)]
pub extern "C" fn host_display_changed() {
    let Ok(mut slot) = HOST.try_lock() else {
        return;
    };
    if slot
        .as_ref()
        .is_some_and(|s| s.display.is_none() || !s.refresh_display())
        && let Some(expired) = slot.take()
    {
        expired.stop();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn host_stop() {
    let mut slot = HOST.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(server) = slot.take() {
        server.stop();
    }
}

/// # Safety
/// `ptr` must be null or an unfreed pointer returned by a host_* call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn host_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(unsafe { CString::from_raw(ptr) });
    }
}

#[cfg(test)]
mod recovery_test;
