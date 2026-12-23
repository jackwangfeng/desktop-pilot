//! Coordinate mode uses a separate command set, never a window or LAN grant.
use super::*;
use std::time::{Duration, Instant};

const USAGE: &str =
    "expected --local list_displays | --local desktop [--display KEY] [--write] session";
const TTL: Duration = Duration::from_secs(15);

trait DisplayHost {
    fn observe(&mut self, image: bool) -> io::Result<Value>;
    fn pointer(&mut self, event: Value) -> io::Result<Value>;
}

struct Frame {
    token: String,
    at: Instant,
    width: u64,
    height: u64,
}

fn event(mut req: Value, frame: &Frame) -> Result<Value, &'static str> {
    let obj = req.as_object_mut().ok_or("invalid_action")?;
    obj.remove("frame");
    let op = obj.remove("op").ok_or("invalid_action")?;
    let n = match op.as_str() {
        Some("move") => 2,
        Some("click") => {
            obj.entry("button").or_insert(json!("left"));
            obj.entry("count").or_insert(json!(1));
            if !matches!(obj["button"].as_str(), Some("left" | "right"))
                || !matches!(obj["count"].as_u64(), Some(1..=2))
            {
                return Err("invalid_action");
            }
            4
        }
        Some("drag") => 4,
        Some("scroll")
            if matches!(
                obj.get("dy").and_then(Value::as_i64),
                Some(-600..=-1 | 1..=600)
            ) =>
        {
            3
        }
        _ => return Err("invalid_action"),
    };
    let inside = |key: &str, max| {
        obj.get(key)
            .and_then(Value::as_u64)
            .is_some_and(|p| p < max)
    };
    if !inside("x", frame.width)
        || !inside("y", frame.height)
        || (op == "drag" && (!inside("toX", frame.width) || !inside("toY", frame.height)))
    {
        return Err("out_of_bounds");
    }
    if obj.len() != n {
        return Err("invalid_arguments");
    }
    obj.insert("kind".into(), op);
    Ok(req)
}

struct Desktop {
    host: Option<Box<dyn DisplayHost>>,
    write: bool,
    frame: Option<Frame>,
}

impl Desktop {
    fn command(&mut self, req: Value) -> io::Result<Value> {
        let previous = self.frame.take();
        let Some(host) = self.host.as_mut() else {
            return Ok(json!({"ok":false,"error":"stopped"}));
        };
        let op = req["op"].as_str();
        if req == json!({"op":"handoff"}) {
            self.host = None;
            return Ok(json!({"ok":true,"revoked":true}));
        }
        if op == Some("observe") {
            let image = match req.get("image") {
                Some(Value::Bool(b)) => *b,
                None => false,
                _ => return Ok(json!({"ok":false,"error":"invalid_arguments"})),
            };
            if req
                .as_object()
                .unwrap()
                .keys()
                .any(|k| k != "op" && k != "image")
            {
                return Ok(json!({"ok":false,"error":"invalid_arguments"}));
            }
            let at = Instant::now();
            let mut r = host.observe(image)?;
            if r["ok"] != true {
                if matches!(
                    r["error"].as_str(),
                    Some("stopped" | "display_changed" | "desktop_unavailable")
                ) {
                    self.host = None;
                }
                return Ok(r);
            }
            let (Some(width @ 1..=3840), Some(height @ 1..=2160)) =
                (r["width"].as_u64(), r["height"].as_u64())
            else {
                return Err(io::Error::other("invalid_capture_size"));
            };
            let mut nonce = [0; 16];
            getrandom::fill(&mut nonce).map_err(|_| io::Error::other("entropy_unavailable"))?;
            let token = format!("{:032x}", u128::from_ne_bytes(nonce));
            r["frame"] = json!(token);
            r["writable"] = json!(self.write);
            r["scope"] = json!("desktop");
            self.frame = Some(Frame {
                token,
                width,
                height,
                at,
            });
            return Ok(r);
        }
        if !self.write {
            return Ok(json!({"ok":false,"error":"read_only"}));
        }
        let Some(frame) = previous.filter(|f| req["frame"] == f.token && f.at.elapsed() < TTL)
        else {
            return Ok(json!({"ok":false,"error":"expired_frame"}));
        };
        let event = match event(req, &frame) {
            Ok(e) => e,
            Err(e) => return Ok(json!({"ok":false,"error":e})),
        };
        let result = host.pointer(event)?;
        if matches!(
            result["error"].as_str(),
            Some("stopped" | "display_changed" | "desktop_unavailable")
        ) {
            self.host = None;
        }
        Ok(result)
    }
}

pub(super) fn run(args: &[String], input: impl BufRead) -> io::Result<()> {
    let bad = || io::Error::other(USAGE);
    if args[0] == "list_displays" && args.len() == 1 {
        println!("{}", native::list()?);
        return Ok(());
    }
    if args[0] != "desktop" {
        return Err(bad());
    }
    let (key, tail) = match &args[1..] {
        [flag, k, tail @ ..] if flag == "--display" => {
            (Some(k.parse::<u64>().map_err(|_| bad())?), tail)
        }
        tail => (None, tail),
    };
    let write = match tail {
        [op] if op == "session" => false,
        [flag, op] if flag == "--write" && op == "session" => true,
        _ => return Err(bad()),
    };
    let mut desktop = Desktop {
        host: Some(native::open(key, write)?),
        write,
        frame: None,
    };
    session(input, |req| desktop.command(req))
}

#[cfg(windows)]
mod native {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use pilot_windows::LocalDesktop;

    pub fn list() -> io::Result<Value> {
        let mut displays = LocalDesktop::list().map_err(io::Error::other)?;
        // Monitor keys may exceed JavaScript's exact integer range.
        for d in &mut displays {
            d["key"] = json!(d["key"].to_string());
        }
        Ok(json!({"ok":true,"displays":displays}))
    }
    pub fn open(key: Option<u64>, write: bool) -> io::Result<Box<dyn DisplayHost>> {
        Ok(Box::new(
            LocalDesktop::open(key, write).map_err(io::Error::other)?,
        ))
    }
    impl DisplayHost for LocalDesktop {
        fn observe(&mut self, image: bool) -> io::Result<Value> {
            let (w, h, rgb) = match LocalDesktop::observe(self) {
                Ok(v) => v,
                Err(e) => return Ok(json!({"ok":false,"error":e})),
            };
            let mut r = json!({"ok":true,"width":w,"height":h});
            if image {
                let mut data = Vec::new();
                let mut encoder = png::Encoder::new(&mut data, w as u32, h as u32);
                encoder.set_color(png::ColorType::Rgb);
                encoder.set_compression(png::Compression::Fast);
                let mut writer = encoder.write_header()?;
                writer.write_image_data(rgb)?;
                writer.finish()?;
                r["png_base64"] = json!(STANDARD.encode(data));
            }
            Ok(r)
        }
        fn pointer(&mut self, event: Value) -> io::Result<Value> {
            Ok(match LocalDesktop::pointer(self, &event) {
                Ok(()) => json!({"ok":true}),
                Err(e) => json!({"ok":false,"error":e}),
            })
        }
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use crate::local::native::call;
    pub fn list() -> io::Result<Value> {
        call(json!({"op":"displays"}))
    }
    pub fn open(key: Option<u64>, write: bool) -> io::Result<Box<dyn DisplayHost>> {
        let r = call(json!({"op":"open_desktop","key":key,"write":write}))?;
        if r["ok"] != true {
            return Err(io::Error::other(
                r["error"]
                    .as_str()
                    .unwrap_or("desktop_unavailable")
                    .to_owned(),
            ));
        }
        Ok(Box::new(Mac))
    }
    struct Mac;
    impl Drop for Mac {
        fn drop(&mut self) {
            let _ = call(json!({"op":"close"}));
        }
    }
    impl DisplayHost for Mac {
        fn observe(&mut self, image: bool) -> io::Result<Value> {
            call(json!({"op":"observe","image":image}))
        }
        fn pointer(&mut self, event: Value) -> io::Result<Value> {
            call(json!({"op":"pointer","event":event}))
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod native {
    use super::*;
    const UNSUPPORTED: &str = "local desktop requires Windows or macOS";
    pub fn list() -> io::Result<Value> {
        Err(io::Error::other(UNSUPPORTED))
    }
    pub fn open(_: Option<u64>, _: bool) -> io::Result<Box<dyn DisplayHost>> {
        Err(io::Error::other(UNSUPPORTED))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Mock;
    impl DisplayHost for Mock {
        fn observe(&mut self, _: bool) -> io::Result<Value> {
            Ok(json!({"ok":true,"width":2560,"height":1440}))
        }
        fn pointer(&mut self, event: Value) -> io::Result<Value> {
            Ok(json!({"ok":true,"event":event}))
        }
    }
    fn desktop(write: bool) -> Desktop {
        Desktop {
            host: Some(Box::new(Mock)),
            write,
            frame: None,
        }
    }
    fn act(d: &mut Desktop, mut req: Value) -> Value {
        let obs = d.command(json!({"op":"observe"})).unwrap();
        req["frame"] = obs["frame"].clone();
        d.command(req).unwrap()
    }
    #[test]
    fn pointer_scope() {
        let mut d = desktop(false);
        assert_eq!(
            act(&mut d, json!({"op":"click","x":1,"y":2}))["error"],
            "read_only"
        );
        let mut d = desktop(true);
        for req in [
            json!({"op":"move","x":-1,"y":0}),
            json!({"op":"click","x":2560,"y":0}),
            json!({"op":"click","x":true,"y":1}),
            json!({"op":"click","x":0,"y":0,"count":3}),
            json!({"op":"drag","x":1,"y":1,"toX":1,"toY":1440}),
            json!({"op":"scroll","x":0,"y":1,"dy":0}),
            json!({"op":"click","x":1,"y":1,"kind":"down"}),
            json!({"op":"click","x":1,"y":1,"target":5}),
            json!({"op":"down","x":1,"y":2}),
            json!({"op":"key","key":"enter"}),
        ] {
            assert_eq!(act(&mut d, req)["ok"], false);
        }
        let click = act(&mut d, json!({"op":"click","x":2559,"y":1439}));
        assert_eq!(
            click["event"],
            json!({"kind":"click","x":2559,"y":1439,"button":"left","count":1})
        );
        for req in [
            json!({"op":"move","x":0,"y":0}),
            json!({"op":"click","x":1,"y":1,"count":2,"button":"right"}),
            json!({"op":"drag","x":0,"y":0,"toX":1,"toY":1}),
            json!({"op":"scroll","x":1,"y":1,"dy":-600}),
        ] {
            assert_eq!(act(&mut d, req)["ok"], true);
        }
    }
    #[test]
    fn expires_replay_and_handoff() {
        let mut d = desktop(true);
        let mut req = json!({"op":"move","x":0,"y":0});
        req["frame"] = d.command(json!({"op":"observe"})).unwrap()["frame"].clone();
        assert_eq!(d.command(req.clone()).unwrap()["ok"], true);
        assert_eq!(d.command(req.clone()).unwrap()["error"], "expired_frame");
        req["frame"] = d.command(json!({"op":"observe"})).unwrap()["frame"].clone();
        d.frame.as_mut().unwrap().at -= TTL;
        assert_eq!(d.command(req).unwrap()["error"], "expired_frame");
        assert_eq!(d.command(json!({"op":"handoff"})).unwrap()["revoked"], true);
        assert_eq!(
            d.command(json!({"op":"observe"})).unwrap()["error"],
            "stopped"
        );
    }
}
