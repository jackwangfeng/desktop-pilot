//! No display, input, permissions or network needed. Exercise both ends of
//! the actual native wire format, including the direct server's allowlist.
use super::*;
use pilot_web::Decoder;

fn exercise(w: usize, h: usize, hd6: bool, case: &str, round: usize) {
    let mut seed = 42u32;
    let mut noise = || {
        (0..w * h * 3)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect::<Vec<_>>()
    };
    let mut background = noise();
    let overlay = noise();
    let mut enc = Encoder::default();
    let mut dec = Decoder::default();
    let mut preview = None;
    for stage in ["initial", "open", "duplicate", "close", "repair", "next"] {
        if stage == "duplicate" || stage == "close" {
            enc.large_at = Some(Instant::now());
        }
        if stage == "close" {
            match case {
                "tile" => background[0] ^= 1,
                "different" => background = noise(),
                "original" => (),
                _ => unreachable!(),
            }
        }
        if stage == "repair" {
            enc.large_at = Some(Instant::now() - Duration::from_secs(2));
        }
        if stage == "next" {
            *background.last_mut().unwrap() ^= 1;
        }
        let rgb = if matches!(stage, "open" | "duplicate") {
            &overlay
        } else {
            &background
        };
        let start = Instant::now();
        let packet = enc
            .encode_motion(rgb, w, h, Some(enc.seq), true, true, true, hd6, None, None)
            .unwrap();
        let mut reply = json!({"ok":true,"desktop":true,"controls":[]});
        reply["video"] = packet;
        let mut msg = crate::direct::sanitize(&reply).unwrap();
        let wire = msg.to_string();
        let encoded = start.elapsed().as_micros();
        let video = &mut msg["video"];
        if stage == "repair" && hd6 && case == "tile" && round == 0 {
            let digest = video["blake3"].take();
            video["blake3"] = json!("bad");
            assert_eq!(dec.decode(&msg.to_string()).unwrap_err(), "corrupt_frame");
            msg["video"]["blake3"] = digest;
            msg["video"].as_object_mut().unwrap().remove("repair");
            assert_eq!(dec.decode(&msg.to_string()).unwrap_err(), "resync_required");
        }
        let start = Instant::now();
        let frame = dec.decode(&wire).unwrap();
        let decoded = start.elapsed().as_micros();
        if matches!(stage, "duplicate" | "repair") {
            println!(
                "PILOT,{round},{case},{},{stage},{},{encoded},{decoded}",
                if hd6 { "hd6" } else { "hd5" },
                wire.len()
            );
        }
        match stage {
            "open" => {
                assert_eq!(frame.kind, "mjpeg");
                preview = Some(frame.rgba);
                continue;
            }
            "duplicate" => {
                assert_eq!(frame.kind, if hd6 { "same" } else { "mjpeg" });
                assert!(frame.rgba == preview.take().unwrap());
                if hd6 {
                    assert!(wire.len() < 1024);
                }
                continue;
            }
            "close" => {
                assert_eq!(frame.kind, "mjpeg");
                continue;
            }
            "repair" => {
                assert_eq!(frame.kind, "patch");
                assert_eq!(reply["video"]["repair"] == true, hd6);
                if hd6 && case != "different" {
                    assert!(wire.len() < 8192);
                }
                assert!(enc.repair_base.is_empty());
            }
            _ => (),
        }
        assert_eq!(frame.rgba.len(), w * h * 4);
        assert!(
            frame
                .rgba
                .chunks_exact(4)
                .zip(rgb.chunks_exact(3))
                .all(|(a, b)| &a[..3] == b && a[3] == 255),
            "{case}/{stage}"
        );
    }
}

#[test]
fn preview_roundtrip() {
    for hd6 in [false, true] {
        exercise(800, 512, hd6, "tile", 0);
    }
}

#[test]
#[ignore = "1080p synthetic replay, run with scripts/bench-preview.sh"]
fn preview_bench() {
    for round in 0..7 {
        for case in ["original", "tile", "different"] {
            for hd6 in [round % 2 == 0, round % 2 != 0] {
                exercise(1920, 1080, hd6, case, round);
            }
        }
    }
}

#[test]
fn resync_drops_preview_reference() {
    let mut enc = Encoder::default();
    let pixels = vec![5; 800 * 512 * 3];
    enc.encode_fast(&pixels, 800, 512, None).unwrap();
    enc.begin_preview(&pixels, true, "test");
    assert_eq!(enc.repair_base.len(), pixels.len());
    let full = enc
        .encode_motion(&pixels, 512, 800, None, true, true, true, true, None, None)
        .unwrap();
    assert_eq!(full["kind"], "full");
    assert!(enc.repair_base.is_empty());
    assert!(!enc.preview);
}

#[test]
fn compact_preview_cost_and_repair() {
    let (w, h) = (1920, 1080);
    let mut seed = 42u32;
    let mut pixels = vec![0; w * h * 3];
    let mut encoder = Encoder::default();
    let mut decoder = Decoder::default();
    let mut send = |encoder: &mut Encoder, pixels: &[u8]| {
        let packet = encoder
            .encode_motion(
                pixels,
                w,
                h,
                Some(encoder.seq),
                false,
                true,
                true,
                true,
                None,
                None,
            )
            .unwrap();
        let msg = crate::direct::sanitize(
            &json!({"ok":true,"desktop":true,"controls":[],"video":packet}),
        )
        .unwrap()
        .to_string();
        let frame = decoder.decode(&msg).unwrap();
        (frame, msg.len())
    };
    send(&mut encoder, &pixels);
    let mut costs = Vec::new();
    let mut sample = Vec::new();
    for b in &mut pixels {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *b = (seed >> 24) as u8;
    }
    for compact in [false, true] {
        encoder.compact_preview = compact;
        encoder.large_at = Some(Instant::now());
        for b in &mut pixels {
            *b = 255 - *b;
        }
        let (frame, n) = send(&mut encoder, &pixels);
        assert_eq!(frame.kind, "mjpeg");
        costs.push(n);
        sample = frame.rgba;
    }
    println!("noise 1080p, normal={} compact={}", costs[0], costs[1]);
    assert!(costs[1] < costs[0]);
    encoder.large_at = None;
    let (frame, _) = send(&mut encoder, &pixels);
    assert_eq!(frame.kind, "patch");
    assert!(frame.rgba != sample);
    assert!(
        frame
            .rgba
            .chunks_exact(4)
            .zip(pixels.chunks_exact(3))
            .all(|(a, b)| &a[..3] == b)
    );
}

#[cfg(windows)]
#[test]
fn avc_hold_preserves_reference_and_repairs() {
    use openh264::{
        encoder::Encoder as Avc,
        formats::{RgbSliceU8, YUVBuffer},
    };
    let mut encoder = Encoder::default();
    let mut avc = Avc::new().unwrap();
    let mut decoder = Decoder::default();
    let (w, h) = (320, 240);
    for (i, shade) in [0, 50, 100, 100, 150, 150].into_iter().enumerate() {
        let pixels = vec![shade; w * h * 3];
        let mut encode = |_: &str, _: bool| {
            let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&pixels, (w, h)));
            Some(STANDARD.encode(avc.encode(&yuv).unwrap().to_vec()))
        };
        if i == 3 {
            encoder.sampled = Some(Instant::now());
        }
        if i == 5 {
            encoder.sampled = None;
        }
        let packet = encoder
            .encode_motion(
                &pixels,
                w,
                h,
                Some(encoder.seq),
                false,
                true,
                true,
                true,
                None,
                Some(&mut encode),
            )
            .unwrap();
        assert_eq!(
            packet["kind"],
            ["full", "patch", "h264", "same", "h264", "patch"][i]
        );
        let msg = crate::direct::sanitize(
            &json!({"ok":true,"desktop":true,"controls":[],"video":packet}),
        )
        .unwrap();
        let frame = decoder.decode(&msg.to_string()).unwrap();
        if i == 5 {
            assert!(
                frame
                    .rgba
                    .chunks_exact(4)
                    .all(|p| p == [150, 150, 150, 255])
            );
        }
    }
}
