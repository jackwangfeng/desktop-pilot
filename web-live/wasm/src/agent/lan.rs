//! Only a verified pilot-ai1 connection may carry the bearer token.
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{self, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use sha2::{Digest, Sha256};
use std::{
    io::{self, BufRead, Read},
    net::{SocketAddrV4, TcpStream},
    sync::Arc,
    time::Duration,
};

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
        if format!("{:x}", Sha256::digest(cert.as_ref())) != self.expected {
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

pub(super) fn connect(
    input: &mut impl BufRead,
) -> io::Result<(StreamOwned<ClientConnection, TcpStream>, String)> {
    let mut line = String::new();
    input.take(256).read_line(&mut line)?;
    let (addr, pin, token) = line
        .strip_suffix('\n')
        .and_then(|s| parse(s.strip_suffix('\r').unwrap_or(s)))
        .ok_or_else(|| io::Error::other("invalid AI invitation"))?;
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
    config.alpn_protocols = vec![ALPN.to_vec()];
    let mut tls =
        ClientConnection::new(Arc::new(config), ServerName::IpAddress((*addr.ip()).into()))
            .map_err(io::Error::other)?;
    let timeout = Duration::from_secs(8);
    let mut socket = TcpStream::connect_timeout(&addr.into(), timeout)?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    tls.complete_io(&mut socket)?;
    if tls.is_handshaking() || tls.alpn_protocol() != Some(ALPN) {
        return Err(io::Error::other("AI protocol not negotiated"));
    }
    Ok((StreamOwned::new(tls, socket), token.to_owned()))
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
