//! Local lab probe. Reconstruct BGRA in memory. No pixel logging or network.
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only");
}

#[cfg(windows)]
fn main() -> Result<(), String> {
    use std::{
        ffi::c_void,
        os::windows::io::AsRawHandle,
        time::{Duration, Instant},
    };
    use windows::core::GUID;
    #[link(name = "cfgmgr32")]
    unsafe extern "system" {
        fn CM_Get_Device_Interface_ListW(
            id: *const GUID,
            instance: *const u16,
            list: *mut u16,
            size: u32,
            flags: u32,
        ) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(
            file: *mut c_void,
            code: u32,
            input: *const u8,
            inlen: u32,
            out: *mut u8,
            outlen: u32,
            got: *mut u32,
            overlap: *mut c_void,
        ) -> i32;
        fn QueryPerformanceCounter(now: *mut i64) -> i32;
    }
    const GUID_IDD: GUID = GUID::from_u128(0x69cca664_61a3_4e0e_a39d_562eba8783a1);
    const READ: u32 = (0x22 << 16) | (1 << 14) | (0x8a2 << 2);
    if std::env::args().any(|arg| arg == "--synthetic") {
        return synthetic().map_err(String::from);
    }
    let mut names = [0u16; 4096];
    // SAFETY: CM writes at most names.len() UTF-16 characters into a live array.
    let status = unsafe {
        CM_Get_Device_Interface_ListW(
            &GUID_IDD,
            std::ptr::null(),
            names.as_mut_ptr(),
            names.len() as u32,
            0,
        )
    };
    let mut paths = names.split(|c| *c == 0).take_while(|s| !s.is_empty());
    let name = paths.next().ok_or(format!("no active driver ({status})"))?;
    if status != 0 || paths.next().is_some() {
        return Err("need exactly one active lab driver".into());
    }
    let file = std::fs::File::open(String::from_utf16(name).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let mut bytes = vec![0; 64 + 3840 * 2160 * 4];
    let mut state = Desktop::default();
    let start = Instant::now();
    let mut count = 0;
    let mut check = std::env::args()
        .any(|arg| arg == "--roundtrip")
        .then(CodecCheck::new);
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(ms: u32) -> u32;
        fn timeEndPeriod(ms: u32) -> u32;
    }
    struct Timer;
    impl Drop for Timer {
        fn drop(&mut self) {
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
    // Scope finer polling to this benchmark process and restore it on errors.
    let _timer = (unsafe { timeBeginPeriod(1) } == 0).then(|| Timer);
    let mut base = 0i64;
    const SMALL: u32 = 512 * 1024;
    let mut capacity = SMALL;
    let mut preferred = SMALL;
    let duration = if std::env::args().any(|v| v == "--short") {
        Duration::from_millis(6400)
    } else {
        Duration::from_secs(12)
    };
    while start.elapsed() < duration {
        let mut got = 0;
        let mut now = 0;
        // SAFETY: synchronous request with live base and bounded output buffers.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                READ,
                (&base as *const i64).cast(),
                8,
                bytes.as_mut_ptr(),
                capacity,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }

        if got == 64 {
            // The pending region can grow between retries. A header never
            // acknowledges a frame, so keep the original base until success.
            capacity = retry_capacity(&bytes[..64], capacity, bytes.len() as u32)?;
            continue;
        }
        capacity = preferred;
        if got == 0 {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        let data = bytes.get(..got as usize).ok_or("oversize")?;
        let full = state.apply(data)?;
        unsafe {
            QueryPerformanceCounter(&mut now);
        }
        // Avoid repeatedly requesting a 32 MiB buffered IOCTL for a 2 MiB patch.
        preferred = if full {
            SMALL
        } else {
            got.clamp(SMALL, 4 * 1024 * 1024)
        };
        capacity = preferred;
        let tick = |i| i64::from_le_bytes(data[i..i + 8].try_into().unwrap());
        let us = |t: i64| (t - tick(32)) as f64 * 1e6 / tick(48) as f64;
        base = tick(40);
        let mut finish = String::new();
        if let Some(codec) = check.as_mut() {
            codec.verify(&state, data)?;
            let mut verified = 0;
            unsafe {
                QueryPerformanceCounter(&mut verified);
            }
            finish = format!(" {verified}");
        }
        count += 1;
        println!(
            "{} {} {} {} {:.0} {:.0} {} {} {} {} {}{finish}",
            count,
            state.width,
            state.height,
            got - 64,
            us(tick(40)),
            us(now),
            if full { "full" } else { "patch" },
            state.marker().unwrap_or(0),
            tick(32),
            tick(48),
            now
        );
    }
    if count == 0 {
        return Err("no frames".into());
    }
    if check.is_some() {
        eprintln!("verified {count} lossless codec frames");
    }
    std::hint::black_box(state);
    Ok(())
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct Desktop {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}
#[cfg(any(windows, test))]
impl Desktop {
    #[cfg(windows)]
    fn marker(&self) -> Option<u8> {
        if (self.width, self.height) != (2560, 1440) {
            return None;
        }
        let mut code = 0;
        for j in 0..10 {
            let x = 116 + j * 32;
            let i = (116 * self.width + x) * 4;
            let bit = match &self.pixels[i..i + 3] {
                [219, 96, 28] => true,
                [17, 64, 222] => false,
                _ => return None,
            };
            if j < 2 && bit != (j == 0) {
                return None;
            }
            if j >= 2 && bit {
                code |= 1 << (j - 2);
            }
        }
        for y in 0..240 {
            let start = ((100 + y) * self.width + 100) * 4;
            for (x, pixel) in self.pixels[start..start + 320 * 4]
                .chunks_exact(4)
                .enumerate()
            {
                let j = x / 32;
                let bit = if y < 32 {
                    j == 0 || (j > 1 && code & (1 << (j - 2)) != 0)
                } else {
                    code & 1 != 0
                };
                if y >= 32 {
                    let x0 = usize::from(code % 38) * 8;
                    let expected = if (48..232).contains(&y) && (x0..x0 + 16).contains(&x) {
                        [219, 96, 28]
                    } else {
                        [60, 52, 40]
                    };
                    if pixel[..3] != expected {
                        return None;
                    }
                    continue;
                }
                if pixel[..3] != if bit { [219, 96, 28] } else { [17, 64, 222] } {
                    return None;
                }
            }
        }
        Some(code)
    }
    fn apply(&mut self, data: &[u8]) -> Result<bool, &'static str> {
        let payload = data.get(64..).ok_or("missing header")?;
        let field =
            |i: usize| u32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
        let (width, height, x, y, w, h) =
            (field(1), field(2), field(3), field(4), field(5), field(6));
        if field(0) != 0x31445044
            || width > 3840
            || height > 2160
            || w == 0
            || h == 0
            || x > width
            || y > height
            || w > width - x
            || h > height - y
            || payload.len() != w * h * 4
        {
            return Err("invalid frame");
        }
        let full = w == width && h == height;
        if full {
            self.width = width;
            self.height = height;
            self.pixels.resize(width * height * 4, 0);
        } else if (width, height) != (self.width, self.height) {
            return Err("need full frame");
        }
        for (i, row) in payload.chunks_exact(w * 4).enumerate() {
            let start = ((i + y) * width + x) * 4;
            self.pixels[start..start + row.len()].copy_from_slice(row);
        }
        Ok(full)
    }
}
#[cfg(test)]
#[test]
fn reconstruct() {
    let packet = |x: u32, w: u32| {
        let mut d = vec![0; 64];
        for (i, n) in [0x31445044, 3, 1, x, 0, w, 1].into_iter().enumerate() {
            d[i * 4..i * 4 + 4].copy_from_slice(&n.to_le_bytes());
        }
        d.resize(64 + 4 * w as usize, w as u8);
        d
    };
    let mut s = Desktop::default();
    assert!(s.apply(&packet(2, 1)).is_err());
    assert!(s.apply(&packet(0, 3)).unwrap());
    assert!(!s.apply(&packet(2, 1)).unwrap());
    assert_eq!(s.pixels, [3, 3, 3, 3, 3, 3, 3, 3, 1, 1, 1, 1]);
    assert!(s.apply(&packet(3, 1)).is_err());
    assert!(s.apply(&packet(u32::MAX, 1)).is_err());
    assert!(s.apply(&packet(0, 3)[..75]).is_err());
}

// Deliberately synchronous for correctness checks. Keep it off for timing runs.
#[cfg(windows)]
struct CodecCheck {
    session: pilot_core::Session,
    decoder: pilot_web::Decoder,
    rgb: Vec<u8>,
    base: Option<u64>,
}
#[cfg(windows)]
impl CodecCheck {
    fn new() -> Self {
        Self {
            session: pilot_core::Session::new(false),
            decoder: pilot_web::Decoder::default(),
            rgb: Vec::new(),
            base: None,
        }
    }
    fn verify(&mut self, frame: &Desktop, header: &[u8]) -> Result<(u128, u128), &'static str> {
        let start = std::time::Instant::now();
        use serde_json::json;
        let (w, h) = (frame.width, frame.height);
        let word =
            |i: usize| u32::from_le_bytes(header[4 * i..4 * i + 4].try_into().unwrap()) as usize;
        let (x, y, r, b) = (word(3), word(4), word(3) + word(5), word(4) + word(6));
        self.rgb.resize(w * h * 3, 0);
        for row in y..b {
            let start = row * w + x;
            let end = row * w + r;
            for (dst, src) in self.rgb[start * 3..end * 3]
                .chunks_exact_mut(3)
                .zip(frame.pixels[start * 4..end * 4].chunks_exact(4))
            {
                dst.copy_from_slice(&[src[2], src[1], src[0]]);
            }
        }
        let sample = json!({"width":w,"height":h,"request":{"op":"encode","base":self.base,
              "fastDesktop":true,"motionCopy":true,"damage":[x,y,r,b]}});
        let mut msg = self.session.process(&sample, &self.rgb, &mut |_, _| None)?;
        self.base = Some(msg["video"]["seq"].as_u64().ok_or("missing seq")?);
        msg["window"] = json!({"xid":0,"title":"PilotIddLab","rect":[0,0,w,h]});
        msg["controls"] = json!([]);
        let text = msg.to_string();
        let encode = start.elapsed().as_micros();
        let output = self.decoder.decode(&text)?;
        let decode = start.elapsed().as_micros() - encode;
        if output.rgba.len() != frame.pixels.len()
            || !output
                .rgba
                .chunks_exact(4)
                .zip(frame.pixels.chunks_exact(4))
                .all(|(p, q)| p == [q[2], q[1], q[0], 255])
        {
            return Err("lossless reconstruction mismatch");
        }
        Ok((encode, decode))
    }
}

// Offline CPU benchmark. No device handle, desktop access or network required.
#[cfg(windows)]
fn synthetic() -> Result<(), &'static str> {
    for (width, height) in [(1920usize, 1200usize), (2560, 1440)] {
        let mut frame = Desktop {
            width,
            height,
            pixels: vec![0; width * height * 4],
        };
        let mut codec = CodecCheck::new();
        for i in 0..=250usize {
            let x = (300isize - ((i * 8) % 600) as isize).unsigned_abs();
            for y in 0..640 {
                for (col, pixel) in frame.pixels[(y + 100) * width * 4 + 400..]
                    .chunks_exact_mut(4)
                    .take(960)
                    .enumerate()
                {
                    let panel = (x..x + 650).contains(&col) && (246..630).contains(&y);
                    let line = (x + 15..x + 550).contains(&col)
                        && (266..620).contains(&y)
                        && (y - 266) % 24 < 3;
                    let color = if y < 32 {
                        let j = col / 32;
                        if j == 0 || ((2..10).contains(&j) && i & (1 << (j - 2)) != 0) {
                            [219, 96, 28, 255]
                        } else if j < 10 {
                            [17, 64, 222, 255]
                        } else {
                            [60, 52, 40, 255]
                        }
                    } else if (48..232).contains(&y)
                        && ((i % 38) * 8..(i % 38) * 8 + 16).contains(&col)
                    {
                        [219, 96, 28, 255]
                    } else if panel && !line {
                        [92, 83, 65, 255]
                    } else {
                        [60, 52, 40, 255]
                    };
                    pixel.copy_from_slice(&color);
                }
            }
            let mut header = [0u8; 64];
            let bounds = if i == 0 {
                [0, 0, width as u32, height as u32]
            } else {
                [100, 100, 960, 640]
            };
            for (word, value) in header[12..28].chunks_exact_mut(4).zip(bounds) {
                word.copy_from_slice(&value.to_le_bytes());
            }
            let (encode, decode) = codec.verify(&frame, &header)?;
            if i > 0 {
                println!("{width} {height} {i} {encode} {decode}");
            }
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn retry_capacity(header: &[u8], current: u32, max: u32) -> Result<u32, &'static str> {
    let field = |i| {
        header
            .get(i..i + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    };
    let size = field(20usize)
        .and_then(|w| w.checked_mul(field(24)?))
        .and_then(|area| area.checked_mul(4))
        .and_then(|n| n.checked_add(64));
    size.filter(|&n| n > current && n <= max)
        .ok_or("invalid retry size")
}

#[test]
fn retry_bounds() {
    let mut h = [0u8; 64];
    let limit = 3840 * 2160 * 4 + 64;
    h[20..24].copy_from_slice(&960u32.to_le_bytes());
    h[24..28].copy_from_slice(&640u32.to_le_bytes());
    let n = retry_capacity(&h, 512 * 1024, limit).unwrap();
    assert_eq!(n, 2457664);
    assert!(retry_capacity(&h, n, limit).is_err());
    assert!(retry_capacity(&h, 64, 1024).is_err());
    h[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(retry_capacity(&h, 64, limit).is_err());
}
