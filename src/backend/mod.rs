#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub use x11::*;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
