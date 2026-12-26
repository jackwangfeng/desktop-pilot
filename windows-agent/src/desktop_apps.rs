//! Fixed user-desktop launch targets. No caller-supplied paths, arguments or shell strings.
use std::{
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND},
    Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_STATISTICS, TokenElevation,
        TokenStatistics,
    },
    System::{
        SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW},
        Threading::{
            CREATE_NEW_CONSOLE, GetCurrentProcess, OpenProcess, OpenProcessToken,
            PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    },
    UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetShellWindow, GetWindowTextW,
        GetWindowThreadProcessId,
    },
};

// Match the interactive shell's logon session and elevation. Never grant
// app launches to a service or to an elevated host over a normal desktop.
fn identity(process: HANDLE) -> Option<(i32, u32, u32)> {
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut stats = TOKEN_STATISTICS::default();
        let mut len = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            ptr::from_mut(&mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        ) != 0
            && GetTokenInformation(
                token,
                TokenStatistics,
                ptr::from_mut(&mut stats).cast(),
                size_of::<TOKEN_STATISTICS>() as u32,
                &mut len,
            ) != 0;
        CloseHandle(token);
        let id = stats.AuthenticationId;
        (ok && !(id.HighPart == 0 && matches!(id.LowPart, 0x3e5..=0x3e7))).then_some((
            id.HighPart,
            id.LowPart,
            elevation.TokenIsElevated,
        ))
    }
}

pub fn available() -> bool {
    unsafe {
        let mut pid = 0;
        let shell = GetShellWindow();
        if shell.is_null() || GetWindowThreadProcessId(shell, &mut pid) == 0 {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let desktop = identity(process);
        CloseHandle(process);
        desktop.is_some() && desktop == identity(GetCurrentProcess())
    }
}

fn program(app: &str) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let n = unsafe {
        if app == "explorer" {
            GetWindowsDirectoryW(buf.as_mut_ptr(), 1024)
        } else {
            GetSystemDirectoryW(buf.as_mut_ptr(), 1024)
        }
    } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let dir = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    Some(dir.join(match app {
        "powershell" => r"WindowsPowerShell\v1.0\powershell.exe",
        "notepad" => "notepad.exe",
        "explorer" => "explorer.exe",
        _ => return None,
    }))
}

pub fn open(app: &str) -> bool {
    let Some(exe) = program(app) else {
        return false;
    };
    if !available() {
        return false;
    }
    let mut cmd = Command::new(exe);
    if app == "powershell" {
        cmd.args(["-NoLogo", "-NoProfile"])
            .creation_flags(CREATE_NEW_CONSOLE);
    } else {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        cmd.current_dir(home);
    }
    cmd.spawn().is_ok()
}

// Chromium window classes are also used by Electron. Require the expected
// foreground process too. Never export a path, tab title or URL.
fn browser(handle: HWND, firefox: bool) -> bool {
    unsafe {
        let mut pid = 0;
        if GetWindowThreadProcessId(handle, &mut pid) == 0 {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut path = [0u16; 4096];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&path[..len as usize]).to_ascii_lowercase();
        let name = path.rsplit('\\').next().unwrap_or_default();
        if firefox {
            name == "firefox.exe"
        } else {
            matches!(
                name,
                "msedge.exe" | "chrome.exe" | "brave.exe" | "chromium.exe"
            )
        }
    }
}

// These labels are visual hints only, never evidence of permission or identity.
fn label(handle: HWND) -> &'static str {
    let mut buf = [0u16; 512];
    let n = unsafe { GetClassNameW(handle, buf.as_mut_ptr(), 512) } as usize;
    match String::from_utf16_lossy(&buf[..n]).as_str() {
        "CabinetWClass" | "ExploreWClass" => "explorer",
        "Notepad" => "notepad",
        "Chrome_WidgetWin_1" if browser(handle, false) => "browser",
        "MozillaWindowClass" if browser(handle, true) => "browser",
        "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS" => {
            let len = unsafe { GetWindowTextW(handle, buf.as_mut_ptr(), 512) } as usize;
            let title = String::from_utf16_lossy(&buf[..len]).to_ascii_lowercase();
            if title.contains("powershell") {
                "powershell"
            } else {
                "other"
            }
        }
        _ => "other",
    }
}

pub fn foreground() -> &'static str {
    label(unsafe { GetForegroundWindow() })
}

pub fn focus(app: &str) -> Result<(), &'static str> {
    if (app != "browser" && program(app).is_none()) || !available() {
        return Err("unsupported_input");
    }
    if foreground() == app {
        return Ok(());
    }
    let windows = crate::window::list()?;
    let mut candidates = windows
        .iter()
        .filter_map(|v| v["xid"].as_u64())
        .filter(|id| label(*id as usize as HWND) == app);
    let id = candidates.next().ok_or("window_not_found")?;
    if candidates.next().is_some() {
        return Err("ambiguous_window");
    }
    match crate::window::focus(id as u32) {
        Ok(()) | Err("focus_denied") => (),
        Err(e) => return Err(e),
    }
    // Foreground activation can complete just after SetForegroundWindow.
    // Observe the same handle without issuing another activation request.
    for _ in 0..10 {
        if unsafe { GetForegroundWindow() } as usize == id as usize && foreground() == app {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    Err("focus_denied")
}
