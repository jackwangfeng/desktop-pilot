//! Manual transfers and separately authorized, controller-only copy notifications.
//! Clipboard contents never enter the capture channel or a session cache.
use serde_json::Value;

pub trait Clipboard: Send + Sync {
    fn read(&self) -> Result<String, &'static str>;
    fn write(&self, text: &str) -> Result<(), &'static str>;
}

/// A separate, read-only grant. No clipboard text is stored between frames.
pub trait CopySource: Send + Sync {
    fn sequence(&self) -> Option<u32>;
    fn read_copy(&self) -> Result<String, &'static str>;
}

#[derive(Default)]
pub(super) struct Watch {
    last: Option<u32>,
    retry: Option<(u32, u8)>,
}

impl Watch {
    pub(super) fn poll(
        &mut self,
        source: &dyn CopySource,
        follow: bool,
        manual: bool,
        reply: &mut Value,
    ) {
        if reply["desktop"] != true || reply["control"] != true {
            *self = Self::default();
            return;
        }
        reply["copyOut"] = Value::Bool(true);
        if !follow {
            *self = Self::default();
            return;
        }
        let Some(seq) = source.sequence() else {
            *self = Self::default();
            return;
        };
        // Skip the initial contents, paused intervals, and the viewer's own transfer.
        if manual || self.last.is_none() || self.last == Some(seq) {
            self.last = Some(seq);
            self.retry = None;
            return;
        }
        let result = source.read_copy();
        if source.sequence() != Some(seq) {
            self.retry = None;
            return;
        }
        let attempts = self.retry.filter(|(s, _)| *s == seq).map_or(0, |(_, n)| n);
        match result {
            Err("clipboard_unavailable") if attempts < 4 => {
                self.retry = Some((seq, attempts + 1));
                return;
            }
            Ok(text) if safe(&text) => reply["copied"] = Value::String(text),
            _ => {}
        }
        self.last = Some(seq);
        self.retry = None;
    }
}

pub(super) fn safe(text: &str) -> bool {
    !text.is_empty() && text.len() <= super::MAX_CLIPBOARD_BYTES && !text.contains('\0')
}

pub(super) fn is_clip(event: &Value) -> bool {
    matches!(event["kind"].as_str(), Some("clipRead" | "clipWrite"))
}

pub(super) fn apply(clipboard: Option<&dyn Clipboard>, event: Option<&Value>, reply: &mut Value) {
    let permitted = clipboard.filter(|_| reply["desktop"] == true && reply["control"] == true);
    if permitted.is_some() {
        reply["clipboard"] = Value::Bool(true);
    }
    let Some(event) = event else { return };
    reply["inputOk"] = Value::Bool(false);
    let Some(clipboard) = permitted else { return };
    match event["kind"].as_str() {
        Some("clipRead") => {
            if let Ok(text) = clipboard.read()
                && safe(&text)
            {
                reply["clipText"] = Value::String(text);
                reply["inputOk"] = Value::Bool(true);
            }
        }
        Some("clipWrite") => {
            if let Some(text) = event["text"].as_str().filter(|s| safe(s)) {
                reply["inputOk"] = Value::Bool(clipboard.write(text).is_ok());
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Mock(Mutex<String>);
    impl Clipboard for Mock {
        fn read(&self) -> Result<String, &'static str> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn write(&self, text: &str) -> Result<(), &'static str> {
            *self.0.lock().unwrap() = text.to_owned();
            Ok(())
        }
    }

    #[test]
    fn busy_clipboard_retries_are_bounded_and_manual_transfers_do_not_echo() {
        struct Busy(Mutex<(u32, usize)>);
        impl CopySource for Busy {
            fn sequence(&self) -> Option<u32> {
                Some(self.0.lock().unwrap().0)
            }
            fn read_copy(&self) -> Result<String, &'static str> {
                let mut state = self.0.lock().unwrap();
                state.1 += 1;
                if state.0 == 3 && state.1 >= 7 {
                    Ok("ready".into())
                } else {
                    Err("clipboard_unavailable")
                }
            }
        }
        let source = Busy(Mutex::new((0, 0)));
        let mut watch = Watch::default();
        let mut poll = |seq, manual| {
            source.0.lock().unwrap().0 = seq;
            let mut reply = json!({"desktop":true,"control":true});
            watch.poll(&source, true, manual, &mut reply);
            reply["copied"].clone()
        };
        assert!(poll(0, false).is_null());
        assert!(poll(1, true).is_null());
        assert!(poll(1, false).is_null());
        assert_eq!(source.0.lock().unwrap().1, 0);
        for _ in 0..12 {
            assert!(poll(2, false).is_null());
        }
        assert_eq!(source.0.lock().unwrap().1, 5);
        assert!(poll(3, false).is_null());
        assert_eq!(poll(3, false), "ready");
        assert!(poll(3, false).is_null());
    }

    #[test]
    fn only_explicit_desktop_grants_can_transfer_text() {
        let board = Mock::default();
        let write = json!({"kind":"clipWrite","text":"多行\ntext🙂"});
        let read = json!({"kind":"clipRead"});
        let active = json!({"desktop":true,"control":true});
        for mut reply in [json!({"desktop":true}), json!({"control":true})] {
            apply(Some(&board), Some(&write), &mut reply);
            assert_eq!(reply["inputOk"], false);
            assert!(reply.get("clipboard").is_none());
        }
        assert!(board.read().unwrap().is_empty());
        let mut reply = active.clone();
        apply(None, Some(&write), &mut reply);
        assert_eq!(reply["inputOk"], false);
        apply(Some(&board), Some(&write), &mut reply);
        assert_eq!(reply["inputOk"], true);
        assert!(reply.get("clipText").is_none());
        let mut reply = active.clone();
        apply(Some(&board), Some(&read), &mut reply);
        assert_eq!(reply["clipText"], write["text"]);
        for link in [
            "pilot+tls://example",
            "test PILOT://host",
            "https://ip/#web=xxxxx",
        ] {
            let mut reply = active.clone();
            board.write(link).unwrap();
            apply(Some(&board), Some(&read), &mut reply);
            assert_eq!(reply["clipText"], link);
        }
        let maximum = "🙂".repeat(super::super::MAX_CLIPBOARD_BYTES / 4);
        assert!(safe(&maximum));
        for secret in ["a\0b", &format!("{maximum}x")] {
            let mut reply = active.clone();
            board.write(secret).unwrap();
            apply(Some(&board), Some(&read), &mut reply);
            assert_eq!(reply["inputOk"], false);
            assert!(reply.get("clipText").is_none());
        }
    }
}
