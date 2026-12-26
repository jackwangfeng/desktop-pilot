//! Verify the server pin and the requested ALPN before sending credentials.
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{self, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{self, BufRead, Read, Write},
    net::{SocketAddrV4, TcpStream},
    sync::Arc,
    time::Duration,
};

#[cfg(unix)]
mod jump;
type SecureStream = StreamOwned<ClientConnection, Box<dyn super::Channel>>;

const PASSWORD: &[u8] = b"pilot-aip1";
const ALPN: &[u8] = b"pilot-ai1";

#[derive(Debug)]
struct Pin {
    expected: String,
    algorithms: WebPkiSupportedAlgorithms,
}
impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if !self.expected.is_empty()
            && format!("{:x}", Sha256::digest(cert.as_ref())) != self.expected
        {
            return Err(Error::General("AI invitation certificate mismatch".into()));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls12_signature(msg, cert, sig, &self.algorithms)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls13_signature(msg, cert, sig, &self.algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

fn parse(line: &str) -> Option<(SocketAddrV4, &str, &str)> {
    let (addr, secret) = line.strip_prefix("pilot+ai://")?.split_once('#')?;
    let addr: SocketAddrV4 = addr.parse().ok()?;
    let (pin, key) = secret.split_once('.')?;
    let valid = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    };
    (addr.port() != 0
        && (addr.ip().is_private()
            || matches!(addr.ip().octets(), [100, 64..=127, _, _])
            || addr.ip().is_loopback())
        && valid(pin)
        && valid(key))
    .then_some((addr, pin, key))
}

impl super::Agent {
    /// Validate an invitation without connecting or exposing its secret.
    pub fn invitation_address(line: &str) -> Option<SocketAddrV4> {
        parse(line).map(|(addr, _, _)| addr)
    }
}

pub(super) fn connect(input: &mut impl BufRead) -> io::Result<(SecureStream, String)> {
    let mut line = String::new();
    input.take(256).read_line(&mut line)?;
    let (addr, pin, token) = line
        .strip_suffix('\n')
        .and_then(|s| parse(s.strip_suffix('\r').unwrap_or(s)))
        .ok_or_else(|| io::Error::other("invalid AI invitation"))?;
    Ok((tls(addr, None, pin, ALPN, None)?, token.to_owned()))
}

fn destination(target: &str) -> io::Result<(SocketAddrV4, Option<&str>)> {
    if target.len() == 9 && !target.starts_with('0') && target.bytes().all(|b| b.is_ascii_digit()) {
        return Ok((
            SocketAddrV4::new([180, 184, 132, 129].into(), 80),
            Some(target),
        ));
    }
    let addr: SocketAddrV4 = if target.contains(':') {
        target.to_owned()
    } else {
        format!("{target}:21118")
    }
    .parse()
    .map_err(|_| io::Error::other("invalid address"))?;
    if addr.port() == 0
        || !(addr.ip().is_private()
            || addr.ip().is_loopback()
            || matches!(addr.ip().octets(), [100, 64..=127, _, _]))
    {
        return Err(io::Error::other("invalid address"));
    }
    Ok((addr, None))
}

fn relay(socket: &mut TcpStream, id: &str) -> io::Result<()> {
    socket.write_all(b"GET /dp1 HTTP/1.1\r\nHost: dp-relay.zzss.fun\r\nConnection: Upgrade\r\nUpgrade: desktop-pilot\r\n\r\n")?;
    let mut header = Vec::new();
    while header.len() < 4096 && !header.ends_with(b"\r\n\r\n") {
        let mut b = [0];
        socket.read_exact(&mut b)?;
        header.push(b[0]);
    }
    if !header.starts_with(b"HTTP/1.1 101 ") || !header.ends_with(b"\r\n\r\n") {
        return Err(io::Error::other("relay unavailable"));
    }
    writeln!(socket, "DP1 JOIN {id}")?;
    let mut ack = [0; 3];
    socket.read_exact(&mut ack)?;
    if &ack != b"OK\n" {
        return Err(io::Error::other("relay offline"));
    }
    Ok(())
}

// Retry transport interruptions only. TLS verification, protocol and
// authorization errors are terminal even if another route is available.
pub(super) fn network_error(error: &io::Error) -> &'static str {
    use io::ErrorKind::*;
    match error.kind() {
        TimedOut | WouldBlock | UnexpectedEof | ConnectionRefused | ConnectionReset
        | ConnectionAborted | BrokenPipe | NotConnected | NetworkUnreachable | HostUnreachable
        | NetworkDown => "connection_lost",
        _ => "secure_channel_failed",
    }
}

fn tls(
    addr: SocketAddrV4,
    id: Option<&str>,
    pin: &str,
    protocol: &[u8],
    via: Option<&str>,
) -> io::Result<SecureStream> {
    #[allow(deprecated)] // Match the desktop ring provider.
    let provider = Arc::new(crypto::ring::default_provider());
    let verifier = Pin {
        expected: pin.to_owned(),
        algorithms: provider.signature_verification_algorithms,
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols = vec![protocol.to_vec()];
    let mut tls =
        ClientConnection::new(Arc::new(config), ServerName::IpAddress((*addr.ip()).into()))
            .map_err(io::Error::other)?;
    let timeout = Duration::from_secs(8);
    let mut socket: Box<dyn super::Channel> = if let Some(alias) = via {
        if id.is_some() {
            return Err(io::Error::other("SSH forwarding requires an IP address"));
        }
        #[cfg(unix)]
        {
            Box::new(jump::Jump::open(alias, addr, timeout)?)
        }
        #[cfg(not(unix))]
        {
            let _ = alias;
            return Err(io::Error::other(
                "use an external SSH forward on this platform",
            ));
        }
    } else {
        let mut socket = TcpStream::connect_timeout(&addr.into(), timeout)?;
        socket.set_nodelay(true)?;
        socket.set_read_timeout(Some(timeout))?;
        socket.set_write_timeout(Some(timeout))?;
        if let Some(id) = id {
            relay(&mut socket, id)?;
        }
        Box::new(socket)
    };
    tls.complete_io(&mut socket)?;
    if tls.is_handshaking() || tls.alpn_protocol() != Some(protocol) {
        return Err(io::Error::other("AI protocol not negotiated"));
    }
    Ok(StreamOwned::new(tls, socket))
}

impl super::Agent {
    // No application data is sent by this probe. Verify out of band before login.
    pub fn password_fingerprint(target: &str) -> io::Result<String> {
        Self::fingerprint_via(target, None)
    }
    pub fn fingerprint_via(target: &str, via: Option<&str>) -> io::Result<String> {
        let (addr, id) = destination(target)?;
        let stream = tls(addr, id, "", PASSWORD, via)?;
        let cert = stream
            .conn
            .peer_certificates()
            .and_then(|v| v.first())
            .ok_or_else(|| io::Error::other("no certificate"))?;
        Ok(format!("{:x}", Sha256::digest(cert.as_ref())))
    }
    pub(super) fn password(input: &mut impl BufRead) -> io::Result<Self> {
        let Login {
            stream, key, title, ..
        } = login(input, false, None)?;
        let mut agent = Self::with_channel(stream, Some(key));
        if let Some(title) = title {
            let listed = agent.list_windows()?;
            let mut rows = listed["windows"]
                .as_array()
                .ok_or_else(|| io::Error::other("invalid window list"))?
                .iter()
                .filter(|w| w["title"] == title);
            let id = rows
                .next()
                .and_then(|w| w["xid"].as_u64())
                .and_then(|n| u32::try_from(n).ok());
            if rows.next().is_some()
                || agent.select_window(id.ok_or_else(|| io::Error::other("window not found"))?)?["ok"]
                    != true
            {
                return Err(io::Error::other("ambiguous or changed window"));
            }
        }
        Ok(agent)
    }
}

// Window AI remains on its dedicated protocol. A native desktop login
// exchanges the password for a viewer token, then opens a new pinned socket.
struct Login {
    seats: bool,
    guided: bool,
    stream: SecureStream,
    key: String,
    title: Option<String>,
    target: String,
    pin: String,
}
#[derive(Clone)]
pub(super) struct Viewer {
    pub(super) seats: bool,
    pub(super) guided: bool,
    via: Option<String>,
    target: String,
    pin: String,
    key: String,
}
impl Viewer {
    pub(super) fn login(input: &mut impl BufRead, via: Option<&str>) -> io::Result<Self> {
        let Login {
            target,
            pin,
            key,
            guided,
            seats,
            ..
        } = login(input, true, via)?;
        Ok(Self {
            seats,
            guided,
            target,
            pin,
            key,
            via: via.map(str::to_owned),
        })
    }
    pub(super) fn open(&self) -> io::Result<super::Agent> {
        let (addr, id) = destination(&self.target)?;
        let socket = tls(addr, id, &self.pin, b"pilot-hd1", self.via.as_deref())?;
        Ok(super::Agent::with_channel(socket, Some(self.key.clone())))
    }
}

fn login(input: &mut impl BufRead, desktop: bool, via: Option<&str>) -> io::Result<Login> {
    // Do not echo the line, individual field values or serde diagnostics.
    // No network activity occurs until the entire login object is valid.
    let invalid = |reason| io::Error::new(io::ErrorKind::InvalidInput, reason);
    let mut line = Vec::new();
    input.take(4097).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Err(invalid("login_stdin_empty"));
    }
    if line.len() > 4096 {
        return Err(invalid("login_line_too_long"));
    }
    let cfg: Value = serde_json::from_slice(&line).map_err(|_| invalid("login_json_invalid"))?;
    if cfg
        .as_object()
        .ok_or_else(|| invalid("login_object_required"))?
        .keys()
        .any(|k| {
            !matches!(
                k.as_str(),
                "address" | "fingerprint" | "password" | "window_title"
            )
        })
    {
        return Err(invalid("login_unexpected_field"));
    }
    let target = cfg["address"]
        .as_str()
        .ok_or_else(|| invalid("login_address_invalid"))?;
    let (addr, id) = destination(target).map_err(|_| invalid("login_address_invalid"))?;
    let pin = cfg["fingerprint"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| invalid("login_fingerprint_invalid"))?;
    let password = cfg["password"]
        .as_str()
        .filter(|s| !s.is_empty() && s.chars().count() <= 128 && !s.chars().any(char::is_control))
        .ok_or_else(|| invalid("login_password_field_invalid"))?;
    if desktop && cfg.get("window_title").is_some() {
        return Err(invalid("desktop_does_not_accept_window_title"));
    }
    let title = cfg
        .get("window_title")
        .map(|v| {
            v.as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| invalid("login_window_title_invalid"))
        })
        .transpose()?;
    let protocol = if desktop {
        b"pilot-hd1".as_slice()
    } else {
        PASSWORD
    };
    let pin = pin.to_ascii_lowercase();
    let mut stream = tls(addr, id, &pin, protocol, via)?;
    writeln!(stream, "{}", json!({"op":"login","password":password}))?;
    stream.flush()?;
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "login_response_invalid");
    let mut buf = Vec::new();
    loop {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        if byte[0] == b'\n' {
            break;
        }
        if buf.len() >= 2048 {
            return Err(bad());
        }
        buf.push(byte[0]);
    }
    let reply: Value = serde_json::from_slice(&buf).map_err(|_| bad())?;
    if reply["ok"] != true {
        return Err(io::Error::other(match reply["error"].as_str() {
            Some("busy") => "busy",
            Some("rate_limited") => "rate_limited",
            Some("desktop_paused") => "desktop_paused",
            Some("unsupported_ai_scope") => "unsupported_ai_scope",
            Some("unauthorized") => "unauthorized",
            _ => "login_response_invalid",
        }));
    }
    let key = reply["token"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(bad)?;
    Ok(Login {
        seats: reply["desktopSeat"] == true,
        guided: reply["guidedControls"] == true,
        stream,
        key: key.to_owned(),
        title: title.map(str::to_owned),
        target: target.to_owned(),
        pin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Agent;
    use rustls::{ServerConfig, ServerConnection, pki_types::PrivatePkcs8KeyDer};
    use serde_json::{Value, json};
    use std::{
        io::{BufReader, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn login_errors_distinguish_local_input_without_echoing_credentials() {
        let check = |input: &str, expected: &str| {
            let e = login(&mut input.as_bytes(), true, None).err().unwrap();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(e.to_string(), expected);
        };
        check("", "login_stdin_empty");
        check("not-json", "login_json_invalid");
        check(&"x".repeat(4097), "login_line_too_long");
        let mut q =
            json!({"address":"127.0.0.1:21118","password":"test-only","fingerprint":"short"});
        check(&q.to_string(), "login_fingerprint_invalid");
        q["fingerprint"] = json!("a".repeat(64));
        q["window_title"] = json!("title");
        check(&q.to_string(), "desktop_does_not_accept_window_title");
        q["password"] = json!(0);
        check(&q.to_string(), "login_password_field_invalid");
    }

    #[test]
    fn password_destinations_and_relay_handshake() {
        for bad in [
            "012345678",
            "12345678",
            "8.8.8.8",
            "10.0.0.1:0",
            "123456789\n",
        ] {
            assert!(destination(bad).is_err());
        }
        assert_eq!(destination("192.168.1.2").unwrap().0.port(), 21118);
        assert_eq!(destination("10.0.0.1:32100").unwrap().0.port(), 32100);
        let id = destination("123456789").unwrap().1.unwrap();
        for accepted in [true, false] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let server = thread::spawn(move || {
                let (mut peer, _) = listener.accept().unwrap();
                peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut lines = BufReader::new(&peer).lines();
                assert_eq!(lines.next().unwrap().unwrap(), "GET /dp1 HTTP/1.1");
                while !lines.next().unwrap().unwrap().is_empty() {}
                peer.write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r\n")
                    .unwrap();
                let mut join = String::new();
                BufReader::new(&peer).read_line(&mut join).unwrap();
                assert_eq!(join, "DP1 JOIN 123456789\n");
                peer.write_all(if accepted { b"OK\n" } else { b"NO\n" })
                    .unwrap();
            });
            assert_eq!(relay(&mut client, id).is_ok(), accepted);
            server.join().unwrap();
        }
    }

    #[test]
    fn rejects_viewer_and_bad_invitations() {
        let key = "b".repeat(64);
        for host in [
            "example.org:3",
            "10.0.0.1:0",
            "0.0.0.0:1",
            "1.1.1.1:443",
            "10.0.0.1:33/path",
        ] {
            assert!(parse(&format!("pilot+ai://{host}#{key}.{key}")).is_none());
        }
        for bad in [
            format!("pilot+tls://10.0.0.1:1234#{key}.{key}"),
            format!("pilot+ai://10.0.0.1:1234#{key}.x"),
        ] {
            assert!(parse(&bad).is_none());
        }
    }

    #[test]
    fn only_send_credentials_after_pin_and_alpn_match() {
        for (pin_ok, protocol_ok) in [(false, true), (true, false), (true, true)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let rcgen::CertifiedKey { cert, key_pair } =
                rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
            let pin = if pin_ok {
                format!("{:x}", Sha256::digest(cert.der()))
            } else {
                "0".repeat(64)
            };
            #[allow(deprecated)]
            let provider = crypto::ring::default_provider();
            let mut cfg = ServerConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![cert.der().clone()],
                    PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
                )
                .unwrap();
            if protocol_ok {
                cfg.alpn_protocols = vec![ALPN.to_vec()];
            }
            let server = thread::spawn(move || {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut tls = BufReader::new(StreamOwned::new(
                    ServerConnection::new(Arc::new(cfg)).unwrap(),
                    socket,
                ));
                let mut line = String::new();
                let read = tls.read_line(&mut line);
                if pin_ok && protocol_ok {
                    read.unwrap();
                    let msg: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(
                        msg,
                        json!({"token":"a".repeat(64),"op":"live","base":null,"control_base":null})
                    );
                    writeln!(tls.get_mut(), "{}", json!({"ok":false,"error":"read_only"})).unwrap();
                    tls.get_mut().flush().unwrap();
                } else {
                    assert!(line.is_empty());
                }
            });
            let lines = format!("pilot+ai://{address}#{pin}.{}\r\nquit\n", "a".repeat(64));
            let mut input = BufReader::new(lines.as_bytes());
            let agent = Agent::from_source("--invite-stdin".as_ref(), &mut input);
            if pin_ok && protocol_ok {
                let mut agent = agent.unwrap();
                assert_eq!(agent.focus_window().unwrap()["error"], "outside_scope");
                assert_eq!(agent.observe().err().unwrap().to_string(), "read_only");
                assert_eq!(input.lines().next().unwrap().unwrap(), "quit");
            } else {
                assert!(agent.is_err());
            }
            server.join().unwrap();
        }
    }
}
