//! Optional LocalSystem desktop host. Installed only by explicit opt-in.
//!
//! The LocalService broker keeps TLS, passwords and the network. This service
//! opens no socket. It starts one worker in the active console session, and the
//! worker follows the input desktop (UAC, lock screen, protected prompts).
use std::{
    cell::Cell,
    io,
    marker::PhantomData,
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Security::*,
        System::{
            JobObjects::*, RemoteDesktop::WTSGetActiveConsoleSessionId, StationsAndDesktops::*,
            Threading::*,
        },
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

/// The local stop hotkey. The service must not bring sharing back after it.
pub(crate) const STOPPED_LOCALLY: u32 = 23;
/// Present only in an administrator-owned directory of a system-mode install.
pub(crate) const MARKER: &str = "system-desktop";

const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
static ENABLED: AtomicBool = AtomicBool::new(false);
pub(crate) fn enable() {
    ENABLED.store(true, Ordering::Release);
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned, valid handle.
        unsafe { CloseHandle(self.0) };
    }
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Name of the desktop currently receiving input, if this process may open it.
pub(crate) fn input_desktop() -> Option<String> {
    // SAFETY: the buffer length is passed in bytes, and the handle is closed.
    unsafe {
        let desk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desk.is_null() {
            return None;
        }
        let mut name = [0u16; 128];
        let mut len = 0;
        let ok = GetUserObjectInformationW(
            desk,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of_val(&name) as _,
            &mut len,
        );
        CloseDesktop(desk);
        (ok != 0).then(|| {
            String::from_utf16_lossy(&name[..name.iter().position(|v| *v == 0).unwrap_or(128)])
        })
    }
}

/// Keeps one capture or input thread on the desktop that was receiving input
/// when the thread started. A later switch ends the stream, never retargets it.
pub(crate) struct Attached {
    desk: HDESK,
    previous: HDESK,
    _thread: PhantomData<Cell<()>>,
}
impl Drop for Attached {
    fn drop(&mut self) {
        // SAFETY: a desktop still in use by this thread can't be closed. In that
        // case the handle is released with the process.
        unsafe {
            if SetThreadDesktop(self.previous) != 0 {
                CloseDesktop(self.desk);
            }
        }
    }
}
/// Does nothing outside of the opt-in system worker.
pub(crate) fn attach() -> io::Result<Option<Attached>> {
    if !ENABLED.load(Ordering::Acquire) {
        return Ok(None);
    }
    // SAFETY: called at thread start, before any window or hook is created.
    unsafe {
        let desk = OpenInputDesktop(0, 0, MAXIMUM_ALLOWED);
        if desk.is_null() {
            return Err(io::Error::last_os_error());
        }
        let previous = GetThreadDesktop(GetCurrentThreadId());
        if SetThreadDesktop(desk) == 0 {
            let error = io::Error::last_os_error();
            CloseDesktop(desk);
            return Err(error);
        }
        Ok(Some(Attached {
            desk,
            previous,
            _thread: PhantomData,
        }))
    }
}

/// Click-through label, so that someone at the computer can see the connection.
pub(crate) struct Notice(HWND);
impl Notice {
    pub(crate) fn new(writable: bool) -> io::Result<Self> {
        let text = if writable {
            w!("DesktopPilot 系统模式：正在被远程控制　Ctrl+Alt+F11 停止")
        } else {
            w!("DesktopPilot 系统模式：正在被远程查看　Ctrl+Alt+F11 停止")
        };
        // SAFETY: a system window class and static strings.
        unsafe {
            let width = 520;
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                w!("STATIC"),
                text,
                WS_POPUP | WS_BORDER | 0x201, // SS_CENTER | SS_CENTERIMAGE
                (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
                0,
                width,
                28,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            check(SetLayeredWindowAttributes(hwnd, 0, 230, LWA_ALPHA))?;
            Ok(Self(hwnd))
        }
    }
    pub(crate) fn show(&self, visible: bool) {
        // SAFETY: owned by the calling thread.
        unsafe {
            if (IsWindowVisible(self.0) != 0) != visible {
                ShowWindow(self.0, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }
}

struct Worker {
    process: Handle,
    session: u32,
    started: Instant,
}
impl Worker {
    fn start(session: u32, job: &Handle) -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        let path: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
        let mut command: Vec<u16> = "\""
            .encode_utf16()
            .chain(exe.as_os_str().encode_wide())
            .chain("\" --system-desktop\0".encode_utf16())
            .collect();
        let mut desktop: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();
        // SAFETY: all buffers outlive the call, and every handle is owned.
        unsafe {
            let mut raw = null_mut();
            check(OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY,
                &mut raw,
            ))?;
            let own = Handle(raw);
            // The worker needs the system identity to open protected desktops,
            // but none of its privileges (debug, impersonate, load driver...).
            let mut raw = null_mut();
            check(CreateRestrictedToken(
                own.0,
                DISABLE_MAX_PRIVILEGE,
                0,
                null(),
                0,
                null(),
                0,
                null(),
                &mut raw,
            ))?;
            let reduced = Handle(raw);
            let mut raw = null_mut();
            check(DuplicateTokenEx(
                reduced.0,
                TOKEN_ALL_ACCESS,
                null(),
                SecurityImpersonation,
                TokenPrimary,
                &mut raw,
            ))?;
            let token = Handle(raw);
            check(SetTokenInformation(
                token.0,
                TokenSessionId,
                (&raw const session).cast(),
                size_of::<u32>() as _,
            ))?;
            let startup = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as _,
                lpDesktop: desktop.as_mut_ptr(),
                ..Default::default()
            };
            let mut info = PROCESS_INFORMATION::default();
            check(CreateProcessAsUserW(
                token.0,
                path.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW | CREATE_SUSPENDED,
                null(),
                null(),
                &startup,
                &mut info,
            ))?;
            let process = Handle(info.hProcess);
            let main = Handle(info.hThread);
            // Never leave a system worker behind if this service exits.
            if AssignProcessToJobObject(job.0, process.0) == 0 || ResumeThread(main.0) == u32::MAX {
                let error = io::Error::last_os_error();
                TerminateProcess(process.0, 1);
                return Err(error);
            }
            Ok(Self {
                process,
                session,
                started: Instant::now(),
            })
        }
    }
    fn exit_code(&self) -> Option<u32> {
        // SAFETY: owned process handle.
        unsafe {
            if WaitForSingleObject(self.process.0, 0) != WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 0;
            GetExitCodeProcess(self.process.0, &mut code);
            Some(code)
        }
    }
    fn stop(self) {
        // SAFETY: owned process handle.
        unsafe {
            TerminateProcess(self.process.0, 1);
            WaitForSingleObject(self.process.0, 3000);
        }
    }
}

fn job() -> io::Result<Handle> {
    // SAFETY: plain structure and an owned handle.
    unsafe {
        let raw = CreateJobObjectW(null(), null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        check(SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as _,
        ))?;
        Ok(job)
    }
}

/// Delay before the next start after consecutive short-lived workers.
fn backoff(failures: u32) -> Duration {
    Duration::from_secs([0, 2, 5, 15, 60][failures.min(4) as usize])
}

/// Runs until the service stops. Returns early only if no job can be created.
pub(crate) fn supervise(stop: &AtomicBool, report: impl Fn(&str)) -> io::Result<()> {
    let job = job()?;
    let mut worker: Option<Worker> = None;
    let mut failures = 0;
    let mut next = Instant::now();
    let mut stopped = false;
    while !stop.load(Ordering::Acquire) {
        // SAFETY: no arguments. MAX means that the console is being switched.
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        if let Some(active) = &worker {
            if let Some(code) = active.exit_code() {
                if code == STOPPED_LOCALLY {
                    stopped = true;
                    report("stopped");
                } else {
                    failures = if active.started.elapsed() > Duration::from_secs(60) {
                        1
                    } else {
                        failures + 1
                    };
                    next = Instant::now() + backoff(failures);
                    report(&format!("exited {code:#x}"));
                }
                worker = None;
            } else if active.session != session {
                worker.take().unwrap().stop();
            }
        }
        if worker.is_none()
            && !stopped
            && session != 0
            && session != u32::MAX
            && Instant::now() >= next
        {
            match Worker::start(session, &job) {
                Ok(started) => {
                    worker = Some(started);
                    report("running");
                }
                Err(error) => {
                    failures += 1;
                    next = Instant::now() + backoff(failures);
                    report(&format!("start failed: {error}"));
                }
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
    if let Some(active) = worker {
        active.stop();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restarts_back_off_and_stay_bounded() {
        assert_eq!(backoff(0), Duration::ZERO);
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(4), backoff(u32::MAX));
    }
    #[test]
    fn ordinary_processes_never_change_desktop() {
        assert!(attach().unwrap().is_none());
    }
}
