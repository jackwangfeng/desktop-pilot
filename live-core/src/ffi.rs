//! C ABI. See include/pilot.h. All buffers are borrowed during dp_process only.
use super::Session;
use serde_json::{Value, json};
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

type Callback = unsafe extern "C" fn(*mut c_void, u32, u32) -> *const c_char;

#[unsafe(no_mangle)]
extern "C" fn dp_new(write: i32) -> *mut Session {
    Box::into_raw(Box::new(Session::new(write == 1)))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_free(core: *mut Session) {
    if !core.is_null() {
        drop(unsafe { Box::from_raw(core) })
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dp_reset(core: *mut Session) {
    if let Some(s) = unsafe { core.as_mut() } {
        s.reset()
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dp_release(reply: *mut c_char) {
    if !reply.is_null() {
        drop(unsafe { CString::from_raw(reply) })
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dp_process(
    core: *mut Session,
    input: *const c_char,
    rgb: *const u8,
    len: usize,
    ctx: *mut c_void,
    cb: Option<Callback>,
) -> *mut c_char {
    let Some(s) = (unsafe { core.as_mut() }) else {
        return std::ptr::null_mut();
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        if input.is_null() || len > 3840 * 2160 * 3 || (len != 0 && rgb.is_null()) {
            return Err("invalid_input");
        }
        let raw = unsafe { CStr::from_ptr(input) }.to_bytes();
        if raw.len() > 4 * 1024 * 1024 {
            return Err("request_too_large");
        }
        let input: Value = serde_json::from_slice(raw).map_err(|_| "bad_request")?;
        let pixels = if len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(rgb, len) }
        };
        let mut callback = |name: &str, first: bool| {
            let codec = match name {
                "h264" => 1,
                "hevc" => 2,
                _ => return None,
            };
            let ptr = unsafe { cb?(ctx, codec, u32::from(first)) };
            if ptr.is_null() {
                return None;
            }
            let data = unsafe { CStr::from_ptr(ptr) }.to_str().ok()?;
            (!data.is_empty()).then(|| data.to_owned())
        };
        s.process(&input, pixels, &mut callback)
    }))
    .unwrap_or(Err("internal_error"));
    let value = result.unwrap_or_else(|error| {
        s.reset();
        json!({"ok":false,"error":error})
    });
    CString::new(value.to_string()).map_or(std::ptr::null_mut(), CString::into_raw)
}
