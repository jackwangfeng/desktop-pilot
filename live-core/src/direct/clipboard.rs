//! One explicit clipboard operation per authenticated desktop request.
//! Clipboard contents never enter the capture channel or a session cache.
use serde_json::Value;

pub trait Clipboard: Send + Sync {
    fn read(&self) -> Result<String, &'static str>;
    fn write(&self, text: &str) -> Result<(), &'static str>;
}

pub(super) fn safe(text: &str) -> bool {
    if text.is_empty() || text.len() > 2048 || text.contains('\0') {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    ![
        "pilot+tls://",
        "pilot+relay://",
        "pilot+ai://",
        "pilot+file://",
        "pilot://",
        "#web=",
    ]
    .iter()
    .any(|prefix| lower.contains(prefix))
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
        for secret in [
            "pilot+tls://example",
            "test PILOT://host",
            "https://ip/#web=xxxxx",
            "a\0b",
            &"x".repeat(2049),
        ] {
            let mut reply = active.clone();
            board.write(secret).unwrap();
            apply(Some(&board), Some(&read), &mut reply);
            assert_eq!(reply["inputOk"], false);
            assert!(reply.get("clipText").is_none());
        }
    }
}
