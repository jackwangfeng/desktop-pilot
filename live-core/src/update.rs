//! Detached signatures over the exact serialized release manifest.
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::{Value, json};

pub(super) fn verify(request: &Value) -> Result<Value, &'static str> {
    const INVALID: &str = "invalid_update";
    if request["op"] != "verify" {
        return Err(INVALID);
    }
    let bytes = |field: &str| {
        STANDARD
            .decode(request[field].as_str().ok_or(INVALID)?)
            .map_err(|_| INVALID)
    };
    let public = STANDARD
        .decode(include_str!("update-key.b64").trim())
        .map_err(|_| INVALID)?;
    let payload = bytes("payload")?;
    let signature = bytes("signature")?;
    UnparsedPublicKey::new(&ED25519, public)
        .verify(&payload, &signature)
        .map_err(|_| INVALID)?;
    Ok(json!({"verified": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_signature_is_bound_to_the_exact_bytes() {
        // Only a test string, not a usable release manifest.
        let mut input = json!({
            "op": "verify",
            "payload": STANDARD.encode(b"DesktopPilot update signature test"),
            "signature": "5wrXoXMWpaGmSoNfQxG4UhPK7lUj0DLuaGcPATHmaweVIZ9DAxap2og/3H4t7cP6DhKJUB5hwldO2BpFLjGyBA=="
        });
        assert_eq!(verify(&input).unwrap()["verified"], true);
        input["payload"] = json!(STANDARD.encode(b"DesktopPilot update signature test!"));
        assert!(verify(&input).is_err());
        input["signature"] = json!("!");
        assert!(verify(&input).is_err());
    }
}
