// HTTPS and native TLS share the listener, authorization, grants and viewer lock.
use super::{MAX_REQUEST, Tls, line};
use std::io::{self, BufRead, BufReader, Write};
use tungstenite::{
    Message, WebSocket,
    handshake::{
        machine::TryParse,
        server::{Request, create_response, write_response},
    },
    protocol::{Role, WebSocketConfig},
};

fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"))
}

fn respond(mut tls: Tls, status: &str, mime: &str, data: &[u8]) -> io::Result<()> {
    let encoding = if data.is_empty() {
        ""
    } else {
        "Content-Encoding: gzip\r\n"
    };
    write!(
        tls,
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: {mime}\r\n{encoding}Content-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'self'; script-src 'self' 'wasm-unsafe-eval' blob:; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; font-src 'self' data:; connect-src 'self' wss://{} blob: data:\r\n\r\n",
        data.len(),
        tls.sock.local_addr()?
    )?;
    tls.write_all(data)?;
    tls.conn.send_close_notify();
    tls.flush()
}

pub(super) enum Transport {
    Native(Box<BufReader<Tls>>),
    Browser(Box<WebSocket<Tls>>),
}
impl Transport {
    pub fn open(mut r: BufReader<Tls>) -> io::Result<Option<Self>> {
        if r.fill_buf()?.first() != Some(&b'G') {
            return Ok(Some(Self::Native(Box::new(r))));
        }
        let mut header = Vec::new();
        let request = loop {
            header.extend(line(&mut r, 16384 - header.len() as u64)?);
            if let Some((_, request)) = Request::try_parse(&header).map_err(io::Error::other)? {
                break request;
            }
        };
        let mut tls = r.into_inner();
        let host = tls.sock.local_addr()?.to_string();
        let unique = |key: &str, expected: &str| {
            let mut values = request.headers().get_all(key).iter();
            values.next().is_some_and(|v| v == expected) && values.next().is_none()
        };
        let path = request.uri().path();
        if !unique("host", &host)
            || (path == "/live" && !unique("origin", &format!("https://{host}")))
        {
            respond(tls, "403 Forbidden", "text/plain", &[])?;
        } else if path == "/live" {
            let response = create_response(&request).map_err(io::Error::other)?;
            write_response(&mut tls, &response).map_err(io::Error::other)?;
            tls.flush()?;
            let config = WebSocketConfig::default()
                .max_message_size(Some(MAX_REQUEST))
                .max_frame_size(Some(MAX_REQUEST));
            return Ok(Some(Self::Browser(Box::new(WebSocket::from_raw_socket(
                tls,
                Role::Server,
                Some(config),
            )))));
        } else if let Some((mime, data)) = asset(if path == "/" { "/index.html" } else { path }) {
            respond(tls, "200 OK", mime, data)?;
        } else {
            respond(tls, "404 Not Found", "text/plain", &[])?;
        }
        Ok(None)
    }
    pub fn tls(&self) -> &Tls {
        match self {
            Self::Native(r) => r.get_ref(),
            Self::Browser(ws) => ws.get_ref(),
        }
    }
    pub fn read(&mut self) -> io::Result<Vec<u8>> {
        self.read_bounded(MAX_REQUEST)
    }
    pub fn read_clipboard(&mut self) -> io::Result<Vec<u8>> {
        self.read_bounded(super::MAX_CLIP_REQUEST)
    }
    fn read_bounded(&mut self, limit: usize) -> io::Result<Vec<u8>> {
        if let Self::Browser(ws) = self {
            ws.set_config(|config| {
                config.max_message_size = Some(limit);
                config.max_frame_size = Some(limit);
            });
        }
        match self {
            Self::Native(r) => line(r, limit as u64 + 1),
            Self::Browser(ws) => loop {
                match ws.read().map_err(io::Error::other)? {
                    Message::Text(s) => return Ok(s.as_bytes().to_vec()),
                    Message::Ping(_) | Message::Pong(_) => continue,
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                }
            },
        }
    }
    pub fn send(&mut self, value: &serde_json::Value) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(value)?;
        match self {
            Self::Native(r) => {
                bytes.push(b'\n');
                r.get_mut().write_all(&bytes)?;
                r.get_mut().flush()
            }
            Self::Browser(ws) => ws.send(Message::binary(bytes)).map_err(io::Error::other),
        }
    }
    pub fn reject(&mut self, error: &str) -> io::Result<()> {
        self.send(&serde_json::json!({"ok":false,"error":error}))?;
        match self {
            Self::Native(r) => {
                r.get_mut().conn.send_close_notify();
                r.get_mut().flush()
            }
            Self::Browser(ws) => ws.close(None).map_err(io::Error::other),
        }
    }
}
