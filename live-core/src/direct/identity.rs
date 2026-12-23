//! Stable TLS certificate for configured sharing only. No grants, session
//! tokens, listeners or invitations are serialized with this key.
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    fs,
    io::{self, Read, Write},
    net::Ipv4Addr,
    path::Path,
};

const ERROR: &str = "device_identity";
const MAGIC: &[u8] = b"DPID\x01";
const LIMIT: usize = 16384;
type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Identity {
    pub cert: CertificateDer<'static>,
    pub key: PrivatePkcs8KeyDer<'static>,
}

pub(super) fn fresh(ip: Ipv4Addr) -> Result<Identity> {
    let pair = rcgen::generate_simple_self_signed(vec![ip.to_string()])
        .map_err(|_| "certificate_failed")?;
    Ok(Identity {
        cert: pair.cert.der().clone(),
        key: pair.key_pair.serialize_der().into(),
    })
}

#[cfg(windows)]
fn protect(data: &mut [u8], save: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // Current Windows user, local machine. Never ask for interactive UI on boot.
    unsafe {
        let ok = if save {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(ERROR);
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = bytes.to_vec();
        bytes.fill(0);
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

fn load(path: &Path) -> Result<Identity> {
    let meta = fs::symlink_metadata(path).map_err(|_| ERROR)?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return Err(ERROR);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(ERROR);
        }
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| ERROR)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ERROR)?;
    #[cfg(windows)]
    let mut bytes = protect(&mut bytes, false)?;
    let result = (|| {
        let rest = bytes.strip_prefix(MAGIC).ok_or(ERROR)?;
        let len = u16::from_le_bytes(rest.get(..2).ok_or(ERROR)?.try_into().unwrap()) as usize;
        if len == 0 || 2 + len >= rest.len() || bytes.len() > LIMIT {
            return Err(ERROR);
        }
        let cert = rest[2..2 + len].to_vec().into();
        let key = rest[2 + len..].to_vec().into();
        Ok(Identity { cert, key })
    })();
    bytes.fill(0);
    result
}

pub(super) fn open(path: &Path, ip: Ipv4Addr) -> Result<Identity> {
    // Never silently replace an existing identity on access failure or corruption.
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => return load(path),
    }
    let parent = path.parent().ok_or(ERROR)?;
    fs::create_dir_all(parent).map_err(|_| ERROR)?;
    let pair = fresh(ip)?;
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&(pair.cert.len() as u16).to_le_bytes());
    bytes.extend_from_slice(&pair.cert);
    bytes.extend_from_slice(pair.key.secret_pkcs8_der());
    #[cfg(windows)]
    {
        let sealed = protect(&mut bytes, true);
        bytes.fill(0);
        bytes = sealed?;
    }
    let tmp = path.with_extension(format!("{}.tmp", getrandom::u64().map_err(|_| ERROR)?));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut writer = options.open(&tmp).map_err(|_| ERROR)?;
    let written = writer.write_all(&bytes).and_then(|_| writer.sync_all());
    bytes.fill(0);
    drop(writer);
    // Atomic create-if-absent, also between two app launches.
    let publish = written.and_then(|_| fs::hard_link(&tmp, path));
    let _ = fs::remove_file(&tmp);
    match publish {
        Ok(()) => Ok(pair),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => load(path),
        _ => Err(ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direct::{Direct, Source};
    use serde_json::json;

    #[test]
    fn identity_survives_restart_and_ip_change_but_not_invites() {
        let dir =
            std::env::temp_dir().join(format!("pilot-identity-{}", getrandom::u64().unwrap()));
        let path = dir.join("host.identity");
        let bind = || {
            let ip = Ipv4Addr::LOCALHOST;
            let endpoint = format!("pilot://127.0.0.1:1234#{}", "e".repeat(64));
            Direct::bind_identity(
                Source::parse(&endpoint).unwrap(),
                ip,
                None,
                None,
                open(&path, ip).unwrap(),
            )
            .unwrap()
        };
        let first = bind();
        let pin = first.cert.clone();
        let token = first.hub.token.clone();
        let password = first.access(0).unwrap();
        drop(first);
        let second = bind();
        assert_eq!(pin, second.cert);
        assert_ne!(token, second.hub.token);
        let addr = format!("127.0.0.1:{}", second.bound_port);
        for req in [
            json!({"op":"live","token":token,"base":null}),
            json!({"op":"login","password":password}),
        ] {
            let mut viewer = super::super::tests::client(&second, &addr);
            assert_eq!(
                super::super::tests::exchange(&mut viewer, req)["error"],
                "unauthorized"
            );
        }
        assert_eq!(
            pin,
            open(&path, Ipv4Addr::new(192, 168, 1, 2)).unwrap().cert
        );
        assert_ne!(pin, fresh(Ipv4Addr::LOCALHOST).unwrap().cert);
        fs::write(&path, b"truncated").unwrap();
        assert!(open(&path, Ipv4Addr::LOCALHOST).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"truncated");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn parallel_creation_returns_one_certificate() {
        let dir =
            std::env::temp_dir().join(format!("pilot-identity-{}", getrandom::u64().unwrap()));
        let path = dir.join("host.identity");
        std::thread::scope(|scope| {
            let results: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| open(&path, Ipv4Addr::LOCALHOST).unwrap().cert))
                .collect();
            let mut certs = results.into_iter().map(|job| job.join().unwrap());
            let first = certs.next().unwrap();
            assert!(certs.all(|c| c == first));
        });
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(open(&path, Ipv4Addr::LOCALHOST).is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
