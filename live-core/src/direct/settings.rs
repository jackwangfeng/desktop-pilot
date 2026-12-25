//! Desktop app preferences. Configured password AI sessions share the viewer password verifier.
use super::*;
use ring::pbkdf2;
use std::{
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, &'static str>;
const ERROR: &str = "share_settings";
const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

#[derive(Clone)]
pub(super) struct Verifier {
    salt: [u8; 16],
    digest: [u8; 32],
}

impl Verifier {
    pub(super) fn new(secret: &str) -> Result<Self> {
        if !(12..=128).contains(&secret.chars().count())
            || secret.trim() != secret
            || secret.chars().any(char::is_control)
        {
            return Err("invalid_password");
        }
        let mut salt = [0; 16];
        getrandom::fill(&mut salt).map_err(|_| ERROR)?;
        let mut digest = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ITERATIONS,
            &salt,
            secret.as_bytes(),
            &mut digest,
        );
        Ok(Self { salt, digest })
    }
    pub(super) fn accepts(&self, candidate: &str) -> bool {
        (12..=512).contains(&candidate.len())
            && pbkdf2::verify(
                pbkdf2::PBKDF2_HMAC_SHA256,
                ITERATIONS,
                &self.salt,
                candidate.as_bytes(),
                &self.digest,
            )
            .is_ok()
    }
}

// Serialize configured listener startup with credential rotation. Other
// listeners (CLI and AI) must never receive desktop login credentials.
pub(super) static CURRENT: Mutex<Weak<Hub>> = Mutex::new(Weak::new());

fn startup(value: &Value) -> Result<Value> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let ip: std::net::Ipv4Addr = value["ip"]
        .as_str()
        .ok_or(ERROR)?
        .parse()
        .map_err(|_| ERROR)?;
    if !ip.is_private() {
        return Err(ERROR);
    }
    let control = value["control"].as_bool().ok_or(ERROR)?;
    let mut saved = json!({"ip":ip.to_string(),"control":control,"relay":value["relay"].as_bool().ok_or(ERROR)?});
    if control && value["copyOut"] == true {
        saved["copyOut"] = json!(true);
    }
    if control && value["lockControl"] == true {
        saved["lockControl"] = json!(true);
    }
    Ok(saved)
}

#[derive(Clone)]
pub(super) struct Settings {
    pub auto_port: bool,
    pub startup: Value,
    pub port: u16,
    pub fixed: Option<Verifier>,
}

pub(super) fn path() -> Result<PathBuf> {
    let dir = std::env::var_os(if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "HOME"
    })
    .ok_or(ERROR)?;
    let home = PathBuf::from(dir);
    if !home.is_absolute() {
        return Err(ERROR);
    }
    Ok(home.join(".desktop-pilot").join("sharing.json"))
}

fn port(v: &Value) -> Result<u16> {
    v.as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|n| *n >= 1024)
        .ok_or("invalid_port")
}
impl Settings {
    pub(super) fn read(file: &Path) -> Result<Self> {
        match fs::metadata(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    port: 21118,
                    auto_port: true,
                    startup: Value::Null,
                    fixed: None,
                });
            }
            Ok(meta) if meta.is_file() && meta.len() <= 4096 => (),
            _ => return Err(ERROR),
        }
        let value: Value =
            serde_json::from_slice(&fs::read(file).map_err(|_| ERROR)?).map_err(|_| ERROR)?;
        if value["version"] != 1 {
            return Err(ERROR);
        }
        let fixed = if value["fixed"].is_null() {
            None
        } else {
            Some(Verifier {
                salt: serde_json::from_value(value["fixed"]["salt"].clone()).map_err(|_| ERROR)?,
                digest: serde_json::from_value(value["fixed"]["digest"].clone())
                    .map_err(|_| ERROR)?,
            })
        };
        let port = port(&value["port"])?;
        // Old non-default ports may have firewall rules tied to them.
        let auto_port = match value.get("autoPort") {
            None => port == 21118,
            Some(v) => v.as_bool().ok_or(ERROR)?,
        };
        Ok(Self {
            auto_port,
            startup: if fixed.is_some() {
                startup(&value["startup"])?
            } else {
                Value::Null
            },
            port,
            fixed,
        })
    }
    fn save(&self, file: &Path) -> Result<()> {
        let parent = file.parent().ok_or(ERROR)?;
        fs::create_dir_all(parent).map_err(|_| ERROR)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let tmp = file.with_extension(format!("{}.tmp", getrandom::u64().map_err(|_| ERROR)?));
        let mut writer = options.open(&tmp).map_err(|_| ERROR)?;
        let fixed = self
            .fixed
            .as_ref()
            .map(|v| json!({"salt":v.salt,"digest":v.digest}));
        let data = json!({"version":1,"autoPort":self.auto_port,"port":self.port,"fixed":fixed,"startup":self.startup});
        let written = writer
            .write_all(data.to_string().as_bytes())
            .and_then(|_| writer.sync_all());
        drop(writer);
        written.and_then(|_| fs::rename(&tmp, file)).map_err(|_| {
            let _ = fs::remove_file(tmp);
            ERROR
        })
    }
}
pub(super) fn remember(mut cfg: Settings, actual: u16) -> Result<()> {
    if cfg.auto_port && cfg.port != actual {
        cfg.port = actual;
        cfg.save(&path()?)?;
    }
    Ok(())
}
pub(super) fn load() -> Result<Settings> {
    Settings::read(&path()?)
}
pub(crate) fn command(req: &Value) -> Result<Value> {
    let current = CURRENT.lock().map_err(|_| ERROR)?;
    let host = current.upgrade();
    command_at(
        req,
        &path()?,
        host.as_deref()
            .filter(|host| !host.stopped.load(Ordering::Acquire)),
    )
}
pub(super) fn command_at(req: &Value, file: &Path, host: Option<&Hub>) -> Result<Value> {
    let mut settings = Settings::read(file)?;
    match req["op"].as_str() {
        Some("read") => (),
        Some("save") => {
            let next = port(&req["port"])?;
            let auto_port = match req.get("autoPort") {
                Some(v) => v.as_bool().ok_or(ERROR)?,
                None => settings.auto_port && next == settings.port,
            };
            if host.is_some() && (next != settings.port || auto_port != settings.auto_port) {
                return Err("sharing_active");
            }
            settings.port = next;
            settings.auto_port = auto_port;
            match req.get("password") {
                Some(Value::String(s)) => settings.fixed = Some(Verifier::new(s)?),
                Some(Value::Null) => settings.fixed = None,
                None => (),
                _ => return Err(ERROR),
            }
            if let Some(value) = req.get("startup") {
                settings.startup = startup(value)?;
                if !settings.startup.is_null() && settings.fixed.is_none() {
                    return Err(ERROR);
                }
            }
            if settings.fixed.is_none() {
                settings.startup = Value::Null;
            }
            settings.save(file)?;
            if let Some(host) = host {
                host.access.lock().unwrap().fixed = settings.fixed.clone();
            }
        }
        _ => return Err(ERROR),
    }
    Ok(
        json!({"port":settings.port,"autoPort":settings.auto_port,"fixed":settings.fixed.is_some(),"startup":settings.startup,"ips":addresses()}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_control_is_opt_in_and_requires_control() {
        let mut opts = json!({"ip":"192.168.1.20","relay":true,"control":true});
        assert!(startup(&opts).unwrap()["lockControl"].is_null());
        opts["lockControl"] = json!(true);
        assert_eq!(startup(&opts).unwrap()["lockControl"], true);
        opts["control"] = json!(false);
        assert!(startup(&opts).unwrap()["lockControl"].is_null());
    }

    #[test]
    fn auto_port_defaults_and_legacy_migration() {
        let file = std::env::temp_dir().join(format!("pilot-port-{}", getrandom::u64().unwrap()));
        assert!(Settings::read(&file).unwrap().auto_port);
        for (port, auto) in [(21118, true), (23456, false)] {
            fs::write(&file, json!({"version":1,"port":port}).to_string()).unwrap();
            assert_eq!(Settings::read(&file).unwrap().auto_port, auto);
        }
        for auto in [true, false] {
            let result = command_at(
                &json!({"op":"save","port":21118,"autoPort":auto}),
                &file,
                None,
            )
            .unwrap();
            assert_eq!(result["autoPort"], auto);
            assert_eq!(Settings::read(&file).unwrap().auto_port, auto);
        }
        assert!(command_at(&json!({"op":"save","port":21118,"autoPort":1}), &file, None).is_err());
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn preferences_round_trip_without_plaintext() {
        let file = std::env::temp_dir().join(format!("pilot-test-{}", getrandom::u64().unwrap()));
        let mut cfg = Settings::read(&file).unwrap();
        assert_eq!(cfg.port, 21118);
        assert!(cfg.fixed.is_none());
        assert!(port(&json!(65536)).is_err());
        assert!(Verifier::new("short").is_err());
        cfg.port = 31675;
        let password = "Only for Testing 42";
        cfg.fixed = Some(Verifier::new(password).unwrap());
        cfg.save(&file).unwrap();
        assert!(!fs::read_to_string(&file).unwrap().contains(password));
        let mut saved = Settings::read(&file).unwrap();
        assert_eq!(saved.port, 31675);
        assert!(saved.fixed.take().unwrap().accepts(password));
        saved.save(&file).unwrap();
        assert!(Settings::read(&file).unwrap().fixed.is_none());
        fs::remove_file(file).unwrap();
    }
}
