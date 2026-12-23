// The app already ships the signed Swift host. Load only that binary, relative
// to this executable, so local mode uses the same AX / ScreenCaptureKit path.
use super::*;
use libloading::Library;
use std::ffi::{CStr, CString, c_char};
use std::sync::OnceLock;

pub(crate) fn call(msg: Value) -> io::Result<Value> {
    static HOST: OnceLock<Library> = OnceLock::new();
    if HOST.get().is_none() {
        let exe = std::env::current_exe()?;
        let dir = exe
            .parent()
            .ok_or_else(|| io::Error::other("missing executable directory"))?;
        let path = if dir.ends_with("Contents/MacOS") {
            dir.join("../Frameworks/libpilot_host.dylib")
        } else {
            dir.join("libpilot_host.dylib")
        };
        // SAFETY: the library belongs to the installation. Keep Swift types
        // registered until process exit, even after the session is stopped.
        let _ = HOST.set(unsafe { Library::new(path) }.map_err(io::Error::other)?);
    }
    let lib = HOST.get().unwrap();
    type Request = unsafe extern "C" fn(*const c_char) -> *mut c_char;
    type Free = unsafe extern "C" fn(*mut c_char);
    let request = CString::new(msg.to_string())?;
    // SAFETY: Local.swift exports these signatures. The returned C string
    // belongs to the caller and must be released by the same library.
    unsafe {
        let run = lib
            .get::<Request>(b"dp_local_request")
            .map_err(io::Error::other)?;
        let free = lib
            .get::<Free>(b"dp_local_free")
            .map_err(io::Error::other)?;
        let ptr = run(request.as_ptr());
        if ptr.is_null() {
            return Err(io::Error::other("local host failed"));
        }
        let result = serde_json::from_slice(CStr::from_ptr(ptr).to_bytes());
        free(ptr);
        Ok(result?)
    }
}

pub fn list() -> io::Result<Value> {
    call(json!({"op":"discover"}))
}

struct Session;
impl Drop for Session {
    fn drop(&mut self) {
        let _ = call(json!({"op":"close"}));
    }
}

pub fn open(xid: u32, write: bool) -> io::Result<Host> {
    let result = call(json!({"op":"open","xid":xid,"write":write}))?;
    if result["ok"] != true {
        return Err(io::Error::other(
            result["error"]
                .as_str()
                .unwrap_or("local host failed")
                .to_owned(),
        ));
    }
    let session = Session;
    Ok(Box::new(move |request| {
        let _keep_alive = &session;
        call(request)
    }))
}
