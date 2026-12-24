//! Read fixed-size RGB8 crops from stdin, one JSON result per frame.
//! Usage: cargo run --release --example ocr_watch -- 145 160 笔记管理
//! Coordinates are relative to the crop. This experiment never dispatches input.
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    time::Instant,
};

fn locate(tsv: &str, label: &str) -> Option<Value> {
    // Tesseract may split Chinese labels into several words on the same line.
    let mut lines: Vec<(String, String, [usize; 4], f32)> = vec![];
    for row in tsv.lines().filter(|l| l.starts_with("5\t")) {
        let c: Vec<_> = row.splitn(12, '\t').collect();
        if c.len() != 12 {
            return None;
        }
        let key = c[1..5].join("/");
        let n = |i: usize| c[i].parse::<usize>().ok();
        let (x, y) = (n(6)?, n(7)?);
        let (r, b) = (x.checked_add(n(8)?)?, y.checked_add(n(9)?)?);
        let conf = c[10].parse::<f32>().ok()?;
        if !(0.0..=100.0).contains(&conf) {
            return None;
        }
        if lines.last().is_none_or(|l| l.0 != key) {
            lines.push((key, String::new(), [x, y, r, b], conf))
        }
        let (_, s, bb, min) = lines.last_mut()?;
        s.extend(c[11].split_whitespace());
        *bb = [bb[0].min(x), bb[1].min(y), bb[2].max(r), bb[3].max(b)];
        *min = min.min(conf);
    }
    let mut matches = lines.iter().filter(|l| l.1 == label);
    let (_, _, [x, y, r, b], score) = *matches.next()?;
    if matches.next().is_some() || score < 80.0 || r <= x || b <= y {
        return None;
    }
    Some(json!({"center":[(x+(r-x)/2)/3,(y+(b-y)/2)/3],"min_conf":score}))
}

#[path = "ocr_watch/engine.rs"]
mod engine;
fn recognize(
    engine: &mut engine::Engine,
    rgb: &[u8],
    w: usize,
    h: usize,
    label: &str,
) -> io::Result<Option<Value>> {
    let mut gray = Vec::with_capacity(w * h * 9);
    for row in rgb.chunks_exact(w * 3) {
        let start = gray.len();
        for p in row.chunks_exact(3) {
            let v = ((77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32) >> 8) as u8;
            gray.extend_from_slice(&[v; 3]);
        }
        for _ in 0..2 {
            gray.extend_from_within(start..start + w * 3)
        }
    }
    Ok(locate(&engine.read(&gray, w * 3, h * 3)?, label))
}

fn engine_for_language() -> io::Result<engine::Engine> {
    let lang = match std::env::var("PILOT_OCR_LANG").as_deref() {
        Ok("eng") => c"eng",
        Ok("chi_sim") | Err(_) => c"chi_sim",
        _ => return Err(io::Error::other("expected chi_sim or eng")),
    };
    let init = Instant::now();
    let engine = engine::Engine::open(lang)?;
    eprintln!("init_us={}", init.elapsed().as_micros());
    Ok(engine)
}

// Variable-size requests. The caller caches each independent crop.
fn regions() -> io::Result<()> {
    let mut engine = engine_for_language()?;
    let mut input = io::stdin().lock();
    let mut header = [0u8; 6];
    let mut rgb = Vec::new();
    while input.read(&mut header[..1])? != 0 {
        input.read_exact(&mut header[1..])?;
        let field = |i: usize| u16::from_be_bytes([header[i], header[i + 1]]) as usize;
        let (w, h, len) = (field(0), field(2), field(4));
        if ![w, h, len].iter().all(|n| (1..=1024).contains(n)) {
            return Err(io::Error::other("invalid request"));
        }
        let mut label = vec![0; len];
        input.read_exact(&mut label)?;
        let label = std::str::from_utf8(&label).map_err(io::Error::other)?;
        if label.trim().is_empty() {
            return Err(io::Error::other("empty label"));
        }
        rgb.resize(w * h * 3, 0);
        input.read_exact(&mut rgb)?;
        let start = Instant::now();
        let hit = recognize(&mut engine, &rgb, w, h, label)?;
        println!("{}", json!({"us":start.elapsed().as_micros(),"hit":hit}));
        io::stdout().flush()?;
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    if args.len() == 1 && std::env::args().nth(1).as_deref() == Some("--regions") {
        return regions();
    }
    let mut dim = || {
        args.next()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|n| (1..=1024).contains(n))
            .ok_or_else(|| io::Error::other("expected width and height in 1..1024"))
    };
    let (w, h) = (dim()?, dim()?);
    let label = args
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<String>();
    if label.is_empty() || args.next().is_some() {
        return Err(io::Error::other("expected one label"));
    }
    let mut engine = engine_for_language()?;
    let mut input = io::stdin().lock();
    let mut rgb = vec![0; w * h * 3];
    let mut prev = vec![];
    let mut hit = None;
    while input.read(&mut rgb[..1])? != 0 {
        input.read_exact(&mut rgb[1..])?;
        let start = Instant::now();
        let cached = prev == rgb;
        if !cached {
            hit = recognize(&mut engine, &rgb, w, h, &label)?;
            prev.clone_from(&rgb);
        }
        println!(
            "{}",
            json!({"cached":cached,"us":start.elapsed().as_micros(),"hit":hit})
        );
        io::stdout().flush()?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_words() {
        let row =
            "5\t1\t1\t1\t1\t1\t0\t0\t12\t12\t94\t笔记\n5\t1\t1\t1\t1\t2\t12\t0\t12\t12\t92\t管理";
        assert_eq!(locate(row, "笔记管理").unwrap()["center"], json!([4, 2]));
        assert!(locate(row, "笔记").is_none());
        assert!(locate(&row.replace("92", "59"), "笔记管理").is_none());
        assert!(
            locate(
                &format!("{}\n{}", row, row.replace("5\t1", "5\t2")),
                "笔记管理"
            )
            .is_none()
        );
    }
}
