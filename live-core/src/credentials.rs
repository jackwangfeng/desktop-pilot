//! Per-user, non-roaming generic credentials. Only reached via the local FFI.
use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, GetLastError},
    Security::Credentials::*,
};

pub(super) fn command(req: &Value) -> Result<Value, &'static str> {
    const ERROR: &str = "credential_store";
    let key = req["target"].as_str().ok_or(ERROR)?;
    if key.is_empty()
        || key.len() > 32
        || !key
            .bytes()
            .all(|x| x.is_ascii_digit() || matches!(x, b'.' | b':'))
    {
        return Err(ERROR);
    }
    let mut name: Vec<u16> = format!("DesktopPilot/Viewer/{key}\0")
        .encode_utf16()
        .collect();
    let kind = CRED_TYPE_GENERIC;
    match req["op"].as_str() {
        Some("read") => {
            let mut ptr = std::ptr::null_mut();
            if unsafe { CredReadW(name.as_ptr(), kind, 0, &mut ptr) } == 0 {
                return if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                    Ok(json!({}))
                } else {
                    Err(ERROR)
                };
            }
            // Parse into owned data before freeing the credential allocation.
            let record = unsafe {
                let cred = &*ptr;
                let len = cred.CredentialBlobSize as usize;
                let data = if cred.CredentialBlob.is_null() || !(1..=2560).contains(&len) {
                    None
                } else {
                    serde_json::from_slice::<Value>(std::slice::from_raw_parts(
                        cred.CredentialBlob,
                        len,
                    ))
                    .ok()
                };
                CredFree(ptr.cast());
                data.ok_or(ERROR)?
            };
            Ok(json!({"record":record}))
        }
        Some("write") if req["record"].is_object() => {
            let mut bytes = serde_json::to_vec(&req["record"]).map_err(|_| ERROR)?;
            if bytes.len() > 2560 {
                return Err(ERROR);
            }
            let mut user: Vec<u16> = "DesktopPilot\0".encode_utf16().collect();
            let cred = CREDENTIALW {
                Type: kind,
                TargetName: name.as_mut_ptr(),
                UserName: user.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                CredentialBlobSize: bytes.len() as u32,
                CredentialBlob: bytes.as_mut_ptr(),
                ..Default::default()
            };
            let ok = unsafe { CredWriteW(&cred, 0) };
            bytes.fill(0);
            if ok == 0 {
                return Err(ERROR);
            }
            Ok(json!({}))
        }
        Some("delete") => {
            if unsafe { CredDeleteW(name.as_ptr(), kind, 0) } == 0
                && unsafe { GetLastError() } != ERROR_NOT_FOUND
            {
                return Err(ERROR);
            }
            Ok(json!({}))
        }
        _ => Err(ERROR),
    }
}
