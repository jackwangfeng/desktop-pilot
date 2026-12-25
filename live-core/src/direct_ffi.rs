//! Explicit LAN sharing for the macOS host. String results use dp_release.
use crate::direct::{self, Direct};
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

fn owned(value: String) -> *mut c_char {
    CString::new(value).map_or(ptr::null_mut(), CString::into_raw)
}

#[unsafe(no_mangle)]
extern "C" fn dp_direct_addresses() -> *mut c_char {
    catch_unwind(|| owned(serde_json::json!(direct::addresses()).to_string()))
        .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_start(endpoint: *const c_char, bind: *const c_char) -> *mut c_void {
    unsafe { start(endpoint, bind, Direct::start) }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_start_configured(
    endpoint: *const c_char,
    bind: *const c_char,
) -> *mut c_void {
    unsafe { start(endpoint, bind, Direct::start_configured) }
}
unsafe fn start(
    endpoint: *const c_char,
    bind: *const c_char,
    open: fn(&str, &str) -> Result<Direct, &'static str>,
) -> *mut c_void {
    if endpoint.is_null() || bind.is_null() {
        return ptr::null_mut();
    }
    catch_unwind(|| {
        // SAFETY: The caller supplies two valid, borrowed NUL-terminated strings.
        let endpoint = unsafe { CStr::from_ptr(endpoint) }.to_str().ok()?;
        let bind = unsafe { CStr::from_ptr(bind) }.to_str().ok()?;
        let direct = open(endpoint, bind).ok()?;
        Some(Box::into_raw(Box::new(direct)).cast::<c_void>())
    })
    .ok()
    .flatten()
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_uri(handle: *mut c_void) -> *mut c_char {
    // SAFETY: Caller retains the handle for the duration of this call.
    let Some(direct) = (unsafe { handle.cast::<Direct>().as_ref() }) else {
        return ptr::null_mut();
    };
    catch_unwind(AssertUnwindSafe(|| owned(direct.uri().to_owned()))).unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_stop(handle: *mut c_void) {
    if !handle.is_null() {
        // SAFETY: The caller transfers a unique handle back exactly once.
        let _ = catch_unwind(|| drop(unsafe { Box::from_raw(handle.cast::<Direct>()) }));
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_audio(handle: *mut c_void, pcm: *const u8, length: usize) {
    // SAFETY: the owner serializes audio callbacks with dp_direct_stop.
    let Some(direct) = (unsafe { handle.cast::<Direct>().as_ref() }) else {
        return;
    };
    let audio = direct.audio_sink();
    if length == 0 {
        audio.push(&[]);
    } else if pcm.is_null() {
        if length == 1 {
            audio.disable();
        }
    } else if length <= 48000 {
        // SAFETY: caller lends a PCM buffer for this call only.
        audio.push(unsafe { std::slice::from_raw_parts(pcm, length) });
    }
}

type ReadText = unsafe extern "C" fn(u64) -> *mut c_char;
type WriteText = unsafe extern "C" fn(u64, *const c_char) -> i32;

struct PlatformClipboard {
    generation: u64,
    read_text: ReadText,
    write_text: WriteText,
}

impl direct::Clipboard for PlatformClipboard {
    fn read(&self) -> Result<String, &'static str> {
        unsafe extern "C" {
            fn free(p: *mut c_void);
        }
        // SAFETY: the host supplies process-lifetime callbacks. A non-null
        // result is a NUL-terminated strdup allocation transferred to us.
        let data = unsafe { (self.read_text)(self.generation) };
        if data.is_null() {
            return Err("unavailable");
        }
        let text = unsafe { CStr::from_ptr(data) }.to_str().map(str::to_owned);
        unsafe { free(data.cast()) };
        text.map_err(|_| "invalid_text")
    }
    fn write(&self, text: &str) -> Result<(), &'static str> {
        let value = CString::new(text).map_err(|_| "invalid_text")?;
        // SAFETY: value stays alive until the synchronous callback returns.
        if unsafe { (self.write_text)(self.generation, value.as_ptr()) } == 1 {
            Ok(())
        } else {
            Err("unavailable")
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_clipboard(
    handle: *mut c_void,
    generation: u64,
    read_text: Option<ReadText>,
    write_text: Option<WriteText>,
) {
    // SAFETY: the caller owns the invitation throughout registration.
    if let (Some(direct), Some(read_text), Some(write_text)) = (
        unsafe { handle.cast::<Direct>().as_ref() },
        read_text,
        write_text,
    ) {
        direct.enable_clipboard(std::sync::Arc::new(PlatformClipboard {
            generation,
            read_text,
            write_text,
        }));
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_start_ai(
    endpoint: *const c_char,
    bind: *const c_char,
    writable: i32,
) -> *mut c_void {
    unsafe { start_ai_scope(endpoint, bind, writable, Direct::start_ai) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_start_ai_desktop(
    endpoint: *const c_char,
    bind: *const c_char,
    writable: i32,
) -> *mut c_void {
    unsafe { start_ai_scope(endpoint, bind, writable, Direct::start_ai_desktop) }
}

unsafe fn start_ai_scope(
    endpoint: *const c_char,
    bind: *const c_char,
    writable: i32,
    start: fn(&str, &str, bool) -> Result<Direct, &'static str>,
) -> *mut c_void {
    if endpoint.is_null() || bind.is_null() || !matches!(writable, 0 | 1) {
        return ptr::null_mut();
    }
    catch_unwind(|| {
        // SAFETY: the host lends two NUL terminated strings for this call.
        let endpoint = unsafe { CStr::from_ptr(endpoint) }.to_str().ok()?;
        let bind = unsafe { CStr::from_ptr(bind) }.to_str().ok()?;
        let direct = start(endpoint, bind, writable == 1).ok()?;
        Some(Box::into_raw(Box::new(direct)).cast::<c_void>())
    })
    .ok()
    .flatten()
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_active(handle: *mut c_void) -> i32 {
    // SAFETY: the host serializes handle access with dp_direct_stop.
    unsafe { handle.cast::<Direct>().as_ref() }.is_some_and(Direct::active) as i32
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_access(handle: *mut c_void, id: u32) -> *mut c_char {
    // SAFETY: same caller-owned handle and serialization as dp_direct_uri.
    let Some(direct) = (unsafe { handle.cast::<Direct>().as_ref() }) else {
        return ptr::null_mut();
    };
    catch_unwind(AssertUnwindSafe(|| {
        owned(
            direct
                .access_info(id)
                .unwrap_or_else(|error| serde_json::json!({"ok":false,"error":error}))
                .to_string(),
        )
    }))
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_relay_status(handle: *mut c_void) -> i32 {
    // SAFETY: same caller-owned handle and serialization as dp_direct_uri.
    let Some(direct) = (unsafe { handle.cast::<Direct>().as_ref() }) else {
        return 0;
    };
    catch_unwind(AssertUnwindSafe(|| direct.relay_status())).unwrap_or(0)
}

type Submit = extern "C" fn(u64, u32, u32, *const c_char) -> i32;

struct PlatformInput {
    submit: Submit,
    active: Option<u64>,
}

impl direct::DesktopInput for PlatformInput {
    fn apply(
        &mut self,
        generation: u64,
        size: (usize, usize),
        events: &[serde_json::Value],
    ) -> bool {
        let Ok(bytes) = serde_json::to_vec(events) else {
            return false;
        };
        let Ok(payload) = CString::new(bytes) else {
            return false;
        };
        self.active = Some(generation);
        (self.submit)(generation, size.0 as u32, size.1 as u32, payload.as_ptr()) == 1
    }
    fn release(&mut self) {
        if let Some(generation) = self.active.take() {
            (self.submit)(generation, 0, 0, ptr::null());
        }
    }
    // DesktopTarget runs its own drag watchdog.
    fn tick(&mut self) {}
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_direct_input(handle: *mut c_void, submit: Option<Submit>) {
    // SAFETY: the host retains its listener for the duration of registration.
    if let (Some(direct), Some(submit)) = (unsafe { handle.cast::<Direct>().as_ref() }, submit) {
        direct.enable_input(Box::new(PlatformInput {
            submit,
            active: None,
        }));
    }
}

#[cfg(test)]
mod input_tests {
    use super::*;
    use direct::DesktopInput;
    use std::sync::Mutex;

    #[test]
    fn callback_preserves_generation_and_releases_once() {
        type Call = (u64, u32, u32, Option<String>);
        static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());
        extern "C" fn collect(g: u64, w: u32, h: u32, p: *const c_char) -> i32 {
            // SAFETY: PlatformInput owns the payload until this callback returns.
            let data =
                (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned());
            CALLS.lock().unwrap().push((g, w, h, data));
            1
        }
        let mut input = PlatformInput {
            submit: collect,
            active: None,
        };
        let events = [serde_json::json!({"kind":"down","x":5,"y":9})];
        input.release();
        assert!(input.apply(u64::MAX, (1920, 1080), &events));
        input.release();
        input.release();
        assert_eq!(
            *CALLS.lock().unwrap(),
            vec![
                (
                    u64::MAX,
                    1920,
                    1080,
                    Some(serde_json::to_string(&events).unwrap())
                ),
                (u64::MAX, 0, 0, None)
            ]
        );
    }
}
