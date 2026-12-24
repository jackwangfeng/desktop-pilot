//! Tesseract 5 C API. Keep one recognizer per stream, never share it across threads.
use libloading::Library;
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    io, ptr,
};
type Handle = *mut c_void;
type Delete = unsafe extern "C" fn(Handle);
type SetImage = unsafe extern "C" fn(Handle, *const u8, c_int, c_int, c_int, c_int);
type GetText = unsafe extern "C" fn(Handle, c_int) -> *mut c_char;
type Free = unsafe extern "C" fn(*mut c_char);
pub struct Engine {
    api: Handle,
    delete: Delete,
    set_image: SetImage,
    get_text: GetText,
    free: Free,
    _library: Library,
}

impl Engine {
    pub fn open(lang: &std::ffi::CStr) -> io::Result<Self> {
        let path = std::env::var_os("PILOT_TESSERACT_LIB").map(std::path::PathBuf::from);
        let name = match path {
            Some(p) if p.is_absolute() => p,
            None if cfg!(target_os = "linux") => "libtesseract.so.5".into(),
            _ => {
                return Err(io::Error::other(
                    "set PILOT_TESSERACT_LIB to the absolute path of a trusted Tesseract 5 library",
                ));
            }
        };
        // SAFETY: the signatures below follow the Tesseract 5 capi.h ABI.
        // Keep the library loaded until after the handle has been deleted.
        unsafe {
            let lib = Library::new(name).map_err(io::Error::other)?;
            let create = *lib
                .get::<unsafe extern "C" fn() -> Handle>(b"TessBaseAPICreate")
                .map_err(io::Error::other)?;
            let init = *lib
                .get::<unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int>(
                    b"TessBaseAPIInit3",
                )
                .map_err(io::Error::other)?;
            let psm = *lib
                .get::<unsafe extern "C" fn(Handle, c_int)>(b"TessBaseAPISetPageSegMode")
                .map_err(io::Error::other)?;
            let delete = *lib
                .get::<Delete>(b"TessBaseAPIDelete")
                .map_err(io::Error::other)?;
            let set_image = *lib
                .get::<SetImage>(b"TessBaseAPISetImage")
                .map_err(io::Error::other)?;
            let get_text = *lib
                .get::<GetText>(b"TessBaseAPIGetTsvText")
                .map_err(io::Error::other)?;
            let free = *lib
                .get::<Free>(b"TessDeleteText")
                .map_err(io::Error::other)?;
            let api = create();
            if api.is_null() {
                return Err(io::Error::other("Tesseract allocation failed"));
            }
            let engine = Self {
                api,
                delete,
                set_image,
                get_text,
                free,
                _library: lib,
            };
            if init(api, ptr::null(), lang.as_ptr()) != 0 {
                return Err(io::Error::other("missing traineddata for OCR language"));
            }
            psm(api, 6);
            Ok(engine)
        }
    }
    pub fn read(&mut self, gray: &[u8], width: usize, height: usize) -> io::Result<String> {
        if !(1..=3072).contains(&width)
            || !(1..=3072).contains(&height)
            || gray.len() != width * height
        {
            return Err(io::Error::other("invalid grayscale crop"));
        }
        // SAFETY: SetImage copies this packed grayscale buffer. GetTsvText
        // returns a new null-terminated buffer to release with TessDeleteText.
        unsafe {
            (self.set_image)(
                self.api,
                gray.as_ptr(),
                width as i32,
                height as i32,
                1,
                width as i32,
            );
            let text = (self.get_text)(self.api, 0);
            if text.is_null() {
                return Err(io::Error::other("OCR failed"));
            }
            let result = CStr::from_ptr(text).to_string_lossy().into_owned();
            (self.free)(text);
            Ok(result)
        }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: created once by TessBaseAPICreate, owned by this instance.
        unsafe { (self.delete)(self.api) }
    }
}
