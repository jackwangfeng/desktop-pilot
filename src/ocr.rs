use desktop_pilot::{
    frame::{Frame, Region},
    protocol::Result,
};
use serde::Deserialize;
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ocr {
    region: Region,
    language: Option<String>,
    equals: Option<String>,
}

impl Ocr {
    pub fn validate(&self, frame: &Frame) -> Result<()> {
        self.region.validate(frame)?;
        if self.region.width > 1024 || self.region.height > 128 {
            return Err("ocr_region_too_large");
        }
        if !matches!(
            self.language.as_deref(),
            None | Some("eng" | "chi_sim" | "chi_sim+eng")
        ) || self
            .equals
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 512)
        {
            return Err("invalid_ocr");
        }
        Ok(())
    }

    pub fn read(&self, frame: &Frame, check: impl Fn() -> Result<()>) -> Result<String> {
        self.validate(frame)?;
        let pixels = frame.text_image(self.region)?;
        check()?;
        let mut child = Command::new("tesseract")
            .args([
                "stdin",
                "stdout",
                "--psm",
                "7",
                "-l",
                self.language.as_deref().unwrap_or("eng"),
            ])
            .env("OMP_THREAD_LIMIT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "ocr_unavailable")?;
        // Drain pipes concurrently so a full pipe cannot block cancellation.
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let writer = thread::spawn(move || input.write_all(&pixels));
        let reader = thread::spawn(move || {
            let mut text = String::new();
            output.take(4097).read_to_string(&mut text).map(|_| text)
        });
        let status = loop {
            if let Err(e) = check() {
                break Err(e);
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => thread::sleep(Duration::from_millis(4)),
                Err(_) => break Err("ocr_failed"),
            }
        };
        if status.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let sent = writer.join();
        let received = reader.join();
        if !status?.success() || !matches!(sent, Ok(Ok(()))) {
            return Err("ocr_failed");
        }
        let raw = received.ok().and_then(|r| r.ok()).ok_or("ocr_failed")?;
        if raw.len() > 4096 {
            return Err("ocr_too_long");
        }
        let text = raw.trim();
        if self
            .equals
            .as_deref()
            .is_some_and(|expected| text != expected)
        {
            return Err("text_mismatch");
        }
        Ok(text.to_owned())
    }
}
