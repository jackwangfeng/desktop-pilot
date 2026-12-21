//! Loopback-only, read-only view of one explicitly forwarded DesktopPilot socket.
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tiny_http::{Header, Method, Request, Response, Server};

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).unwrap()
}
fn send(req: Request, status: u16, mime: &str, data: Vec<u8>) {
    let res=Response::from_data(data).with_status_code(status)
        .with_header(header("Content-Type",mime))
        .with_header(header("Cache-Control","no-store"))
        .with_header(header("X-Content-Type-Options","nosniff"))
        .with_header(header("Referrer-Policy","no-referrer"))
        .with_header(header("Content-Security-Policy","default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'self'; script-src 'self' 'wasm-unsafe-eval' blob:; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; font-src 'self' data:; connect-src 'self' blob: data:"));
    let _ = req.respond(res);
}

struct Feed {
    path: PathBuf,
    source: Option<BufReader<UnixStream>>,
}
impl Feed {
    fn observe(&mut self, base: Option<u64>) -> io::Result<Vec<u8>> {
        if self.source.is_none() {
            let stream = UnixStream::connect(&self.path)?;
            stream.set_read_timeout(Some(Duration::from_secs(6)))?;
            stream.set_write_timeout(Some(Duration::from_secs(3)))?;
            self.source = Some(BufReader::new(stream));
        }
        let src = self.source.as_mut().unwrap();
        // Never pass the browser's JSON verbatim. No control RPC is exposed.
        writeln!(src.get_mut(), "{}", json!({"op":"live","base":base}))?;
        let mut line = Vec::new();
        src.take(32 * 1024 * 1024).read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut message: Value = serde_json::from_slice(&line)?;
        if let Some(map) = message.as_object_mut() {
            map.remove("frame");
            if let Some(controls) = map.get_mut("controls").and_then(Value::as_array_mut) {
                // The viewer needs a count, not the contents of accessible labels.
                for c in controls {
                    *c = Value::Null
                }
            }
        }
        Ok(serde_json::to_vec(&message)?)
    }
}
fn field<'a>(req: &'a Request, key: &'static str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(key))
        .map(|h| h.value.as_str())
}
fn asset(root: &Path, path: &str) -> Option<(&'static str, Vec<u8>)> {
    let name = path.split('?').next()?.trim_start_matches('/');
    let name = if name.is_empty() { "index.html" } else { name };
    let file = root.join(name).canonicalize().ok()?;
    if !file.starts_with(root) || !file.is_file() {
        return None;
    }
    let mime = match file.extension()?.to_str()? {
        "html" => "text/html; charset=utf-8",
        "wasm" => "application/wasm",
        "js" | "mjs" => "text/javascript",
        "png" => "image/png",
        "json" => "application/json",
        "ttf" => "font/ttf",
        "woff2" => "font/woff2",
        "bin" | "otf" | "frag" => "application/octet-stream",
        _ => return None,
    };
    Some((mime, std::fs::read(file).ok()?))
}
fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args_os().skip(1);
    let mut feed = Feed {
        path: args
            .next()
            .ok_or("usage: pilot-gateway SOCKET [WEB_ROOT]")?
            .into(),
        source: None,
    };
    let root =
        PathBuf::from(args.next().unwrap_or_else(|| "viewer/build/web".into())).canonicalize()?;
    if !root.join("pilot_web.wasm").is_file() {
        return Err("Missing WASM viewer. Run scripts/build-viewer.sh web".into());
    }
    let server = Server::http("127.0.0.1:0")?;
    let host = server.server_addr().to_string();
    let origin = format!("http://{host}");
    let mut secret = [0; 24];
    getrandom::fill(&mut secret).map_err(|_| "random unavailable")?;
    let token = secret
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    println!("{origin}/#{token}");
    io::stdout().flush()?;
    for mut req in server.incoming_requests() {
        if field(&req, "Host") != Some(&host) {
            send(req, 403, "text/plain", vec![]);
            continue;
        }
        if req.method() == &Method::Get {
            if let Some((mime, data)) = asset(&root, req.url()) {
                send(req, 200, mime, data)
            } else {
                send(req, 404, "text/plain", vec![])
            }
            continue;
        }
        if req.method() != &Method::Post
            || req.url() != "/frame"
            || field(&req, "X-Pilot") != Some(&token)
            || field(&req, "Origin").is_some_and(|v| v != origin)
        {
            send(req, 403, "text/plain", vec![]);
            continue;
        }
        let mut body = Vec::new();
        if req.as_reader().take(257).read_to_end(&mut body).is_err() || body.len() > 256 {
            send(req, 400, "text/plain", vec![]);
            continue;
        }
        let msg = serde_json::from_slice::<Value>(&body).unwrap_or_default();
        if msg["op"] != "live" || (!msg["base"].is_null() && !msg["base"].is_u64()) {
            send(req, 400, "text/plain", vec![]);
            continue;
        }
        match feed.observe(msg["base"].as_u64()) {
            Ok(bytes) => send(req, 200, "application/json", bytes),
            Err(_) => {
                feed.source = None;
                send(
                    req,
                    503,
                    "application/json",
                    br#"{"ok":false,"error":"unavailable"}"#.to_vec(),
                );
            }
        }
    }
    Ok(())
}
