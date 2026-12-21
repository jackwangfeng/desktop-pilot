//! Time UIA and PrintWindow separately. Never persist labels or pixels.
#[cfg(windows)]
fn main() -> Result<(), &'static str> {
    use pilot_windows::{uia::Tree, window};
    use std::time::Instant;
    let id = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or("expected HWND")?;
    let pid = window::info(id)?["pid"].as_u64().ok_or("invalid PID")? as u32;
    let mut tree = Tree::new()?;
    let mut prev = vec![];
    for _ in 0..16 {
        let start = Instant::now();
        let a = tree.snapshot(id as isize, pid)?;
        let one = start.elapsed();
        let (_, _, rgb) = window::capture(id)?;
        let two = start.elapsed();
        let b = tree.snapshot(id as isize, pid)?;
        let three = start.elapsed();
        let changes = rgb
            .chunks_exact(3)
            .zip(prev.chunks_exact(3))
            .filter(|(x, y)| x != y)
            .count();
        prev = rgb;
        println!(
            "UIA {} ms, capture {} ms, UIA {} ms, {} nodes, stable {}, changes {}",
            one.as_millis(),
            (two - one).as_millis(),
            (three - two).as_millis(),
            a.len(),
            a == b,
            changes
        );
    }
    Ok(())
}
#[cfg(not(windows))]
fn main() {}
