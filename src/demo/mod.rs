#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod native;
#[cfg(windows)]
#[path = "windows.rs"]
mod native;

use desktop_pilot::protocol::Report;
use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    time::Duration,
};
trait Canvas {
    fn rect(&self, x: i16, y: i16, w: u16, h: u16, color: u32);
    fn text(&self, x: i16, y: i16, s: &str, color: u32, big: bool);
}
fn draw(c: &impl Canvas, done: bool) {
    let ink = 0x162640;
    let muted = 0x526580;
    let accent = if done { 0x087657 } else { 0x305ae8 };
    c.rect(0, 0, 480, 280, 0xf4f7fc);
    c.rect(0, 0, 480, 58, ink);
    for (i, h) in [10, 22, 16].into_iter().enumerate() {
        c.rect(28 + i as i16 * 7, 40 - h, 4, h as u16, 0x65ebce);
    }
    c.text(66, 36, "DesktopPilot", 0xffffff, true);
    c.text(
        368,
        34,
        if cfg!(windows) { "WIN32" } else { "X11" },
        0x65ebce,
        false,
    );
    c.text(
        30,
        105,
        if done {
            "Click received"
        } else {
            "Confirm test run"
        },
        ink,
        true,
    );
    c.text(
        30,
        136,
        if done {
            if interactive() {
                "Select Reset to start another run."
            } else {
                "Button released. Closing window..."
            }
        } else {
            "Waiting for a click inside the button."
        },
        muted,
        false,
    );
    for i in 0..3 {
        c.rect(
            30 + 142 * i,
            165,
            136,
            4,
            if i == 0 || done { accent } else { 0xd6dfef },
        );
    }
    let (left, width) = button(done);
    c.rect(left, 195, width as u16, 56, accent);
    c.text(
        left + width / 2 - 48,
        231,
        match (interactive(), done) {
            (true, true) => "Reset",
            (false, true) => "Success",
            _ => "Confirm",
        },
        0xffffff,
        true,
    );
}
// Only the private MCP fixture alternates the button between two positions.
#[cfg(windows)]
pub use native::start_window;
static SIDE: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
fn layout() -> Option<bool> {
    *SIDE.get_or_init(|| {
        std::env::var("DESKTOP_PILOT_LAYOUT")
            .ok()
            .map(|v| v == "right")
    })
}
fn interactive() -> bool {
    layout().is_some()
}
fn button(done: bool) -> (i16, i16) {
    match layout() {
        None => (30, 420),
        Some(right) => (if right ^ done { 272 } else { 30 }, 178),
    }
}
fn hit(x: i16, y: i16, done: bool) -> bool {
    let (left, width) = button(done);
    (left..left + width).contains(&x) && (195..251).contains(&y)
}
pub fn fixture(title: &str, slow: bool) -> bool {
    native::window(title, slow).unwrap_or_else(|e| {
        eprintln!("{e:?}");
        false
    })
}
pub fn run() -> std::io::Result<Report> {
    let exe = std::env::current_exe()?;
    let title = format!("Pilot Demo {}", std::process::id());
    let mut child = Command::new(&exe)
        .args(["--fixture", &title, "slow"])
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| {
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
        if !line.starts_with("ready ") {
            return Err(std::io::Error::other("fixture unavailable"));
        }
        std::thread::sleep(Duration::from_millis(1000));
        let mut req: serde_json::Value =
            serde_json::from_str(include_str!("../../examples/demo.json"))?;
        req["actions"][0]["title"] = title.into();
        let mut r =
            super::execute(Some(req.to_string().into_bytes())).unwrap_or_else(super::failure);
        if r.ok && !child.wait()?.success() {
            r.ok = false;
            r.error = Some("click_unverified");
        }
        Ok(r)
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}
