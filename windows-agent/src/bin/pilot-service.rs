#[cfg(windows)]
fn main() -> std::io::Result<()> {
    pilot_windows::resident::run()
}
#[cfg(not(windows))]
fn main() {}
