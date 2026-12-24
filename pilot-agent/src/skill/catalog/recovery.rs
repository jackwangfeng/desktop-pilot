//! Local replay journal. A locked request file is also the original dedup
//! tombstone. Each byte is durable before its corresponding action can leave.
use super::*;
use std::io::{Read, Write};

pub(super) struct Journal {
    file: Option<fs::File>,
    window: blake3::Hash,
    header: String,
    remaining: usize,
    pub checked: usize,
    button: bool,
}

fn storage<T>(r: std::io::Result<T>) -> Result<T> {
    r.map_err(|_| "request_store_failed")
}

impl Journal {
    pub fn new(window: blake3::Hash, player: &Player, intent: &str, revision: u32) -> Result<Self> {
        if !matches!(player.skill.steps.first(), Some(StepSpec::SetText { .. })) {
            return Err("recovery_requires_fields");
        }
        let digest = fingerprint(&(
            window.to_hex().as_str(),
            intent,
            revision,
            &player.skill,
            &player.values,
        ));
        Ok(Self {
            file: None,
            window,
            header: format!("DP1-{digest}:"),
            remaining: 0,
            checked: 0,
            button: false,
        })
    }

    pub fn open(&mut self, root: &Path, id: &str) -> Result<()> {
        let path = request_path(root, id)?;
        let dir = root.join(".requests");
        storage(fs::create_dir_all(&dir))?;
        let mut options = fs::OpenOptions::new();
        options.read(true).append(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let (mut file, new) = match options.open(&path) {
            Ok(f) => (f, true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if !storage(path.symlink_metadata())?.is_file() {
                    return Err("request_store_failed");
                }
                (
                    storage(fs::OpenOptions::new().read(true).append(true).open(path))?,
                    false,
                )
            }
            Err(_) => return Err("request_store_failed"),
        };
        file.try_lock().map_err(|_| "duplicate_request")?;
        if new {
            storage(file.write_all(self.header.as_bytes()))?;
            storage(file.sync_all())?;
            #[cfg(unix)]
            storage(fs::File::open(dir).and_then(|f| f.sync_all()))?;
        } else {
            let mut data = Vec::new();
            storage((&mut file).take(128).read_to_end(&mut data))?;
            let Some(progress) = data.strip_prefix(self.header.as_bytes()) else {
                return Err("duplicate_request");
            };
            // Never assume a button didn't arrive, even on a broken connection.
            if progress.len() > 7 || !progress.iter().all(|b| *b == b'F') {
                return Err("duplicate_request");
            }
            self.remaining = progress.len();
        }
        self.file = Some(file);
        Ok(())
    }

    fn append(&mut self, byte: u8) -> Result<()> {
        let file = self.file.as_mut().ok_or("request_store_failed")?;
        storage(file.write_all(&[byte]))?;
        storage(file.sync_data())
    }

    pub fn dispatch(
        &mut self,
        inner: &mut dyn Executor,
        turn: u32,
        action: &Action,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        check()?;
        if inner.recovery_window()? != self.window {
            return Err("window_changed");
        }
        if self.remaining > 0 {
            if !matches!(action, Action::SetText { .. }) {
                return Err("invalid_checkpoint");
            }
            inner.verify_text_checked(turn, action, check)?;
            self.remaining -= 1;
            self.checked += 1;
            return Ok(());
        }
        match action {
            Action::SetText { .. } if !self.button => self.append(b'F')?,
            Action::Invoke { .. } => {
                self.append(b'B')?;
                self.button = true;
            }
            _ => return Err("invalid_checkpoint"),
        }
        inner.dispatch_checked(turn, action, check)
    }

    pub fn annotate(&mut self, result: &mut Value) {
        result["verified_fields"] = json!(self.checked);
        if let Some(steps) = result["steps"].as_array_mut() {
            for step in steps
                .iter_mut()
                .filter(|s| s["acknowledged"] == true)
                .take(self.checked)
            {
                step["verified_without_write"] = true.into();
            }
        }
        if result["ok"] == true && self.button && self.append(b'C').is_err() {
            result["checkpoint_error"] = "request_store_failed".into();
        }
    }
}

/// Read only the durable checkpoint. Never infer business success from a
/// live button, a label left by another request, or an old empty tombstone.
pub fn request_status(root: &Path, id: &str) -> Result<Value> {
    let path = request_path(root, id)?;
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({"ok":true,"status":"not_found"}));
        }
        Ok(m) if m.is_file() => {}
        _ => return Err("request_store_failed"),
    }
    let file = storage(fs::File::open(path))?;
    if file.try_lock_shared().is_err() {
        return Ok(json!({"ok":true,"status":"busy"}));
    }
    let mut bytes = Vec::new();
    storage(file.take(128).read_to_end(&mut bytes))?;
    let unknown = json!({"ok":true,"status":"unconfirmed"});
    let Some(header) = bytes.strip_prefix(b"DP1-") else {
        return Ok(unknown);
    };
    if header.get(64) != Some(&b':') || !header[..64].iter().all(u8::is_ascii_hexdigit) {
        return Ok(unknown);
    }
    let progress = &header[65..];
    let fields = progress.iter().take_while(|&&b| b == b'F').count();
    let tail = &progress[fields..];
    let buttons = tail.iter().take_while(|&&b| b == b'B').count();
    if fields > 7 || fields + buttons > 8 || fields == 0 && buttons > 0 {
        return Ok(unknown);
    }
    let status = match (&tail[buttons..], buttons) {
        ([], 0) if fields == 0 => "prepared",
        ([], 0) => "fields_pending_verification",
        ([], _) => "button_unconfirmed",
        ([b'C'], 1..) => "receipt_verified",
        _ => return Ok(unknown),
    };
    Ok(json!({"ok":true,"status":status,"field_intents":fields,"button_intents":buttons}))
}
