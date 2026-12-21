//! Repeatable 1080p window movement, no screen access or input injection.
use pilot_core::Encoder;
use std::time::Instant;
fn main() {
    let mut encoder = Encoder::default();
    let mut desktop = vec![0u8; 1920 * 1080 * 3];
    for (i, p) in desktop.chunks_exact_mut(3).enumerate() {
        let (x, y) = (i % 1920, i / 1920);
        p.copy_from_slice(&[(x / 8) as u8, (y / 5) as u8, ((x + y) / 12) as u8]);
    }
    let mut elapsed = vec![];
    let mut bytes = 0;
    for n in 0..31 {
        let mut rgb = desktop.clone();
        for y in 0..700 {
            let start = ((y + 100) * 1920 + 150 + n * 13) * 3;
            for (x, p) in rgb[start..start + 3000].chunks_exact_mut(3).enumerate() {
                p.fill(if y < 32 {
                    80
                } else if y % 20 < 11 && x % 9 < 5 && x < 775 {
                    30
                } else {
                    240
                });
            }
        }
        let before = Instant::now();
        let packet = encoder
            .encode(&rgb, 1920, 1080, Some(encoder.seq()), &[], &mut |_, _| None)
            .unwrap();
        if n > 0 {
            elapsed.push(before.elapsed().as_micros());
            bytes += packet.to_string().len();
        }
    }
    elapsed.sort();
    println!(
        "1080p 30 updates p50={}us p95={}us mean={} bytes",
        elapsed[15],
        elapsed[28],
        bytes / 30
    );
}
