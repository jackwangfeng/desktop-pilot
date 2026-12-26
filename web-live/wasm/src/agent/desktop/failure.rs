//! Describe evidence for the caller. Never choose a business action or retry input.
use super::*;

// Only diagnose against the request's original table. A refreshed alias may
// already refer to a different element.
pub(super) fn control_reason(rows: &Value, id: &Value, action: &Value) -> &'static str {
    let Some(rows) = rows.as_array().filter(|_| id.is_string()) else {
        return "invalid_control";
    };
    let mut hits = rows.iter().filter(|r| r["id"] == *id);
    let Some(row) = hits.next() else {
        return "control_not_in_view";
    };
    if hits.next().is_some() {
        return "ambiguous_control";
    }
    if row["enabled"] == false {
        return "control_disabled";
    }
    if row["enabled"] == true
        && row["actions"]
            .as_array()
            .is_some_and(|a| !a.contains(action))
    {
        return "action_unavailable";
    }
    "invalid_control"
}

// Report only the evidence, never the caller's expected text or field value.
pub(super) fn receipt_evidence(out: &Value, name: &str) -> &'static str {
    if out["reconnected"] == true || out["writable"] != true {
        "session_changed"
    } else if !flow::complete_table(&out["controls"]) {
        "incomplete_controls"
    } else if flow::named(&out["controls"], name) > 1 {
        "multiple_matches"
    } else {
        "no_match"
    }
}

pub(super) fn describe(out: &mut Value, steps: Option<usize>) {
    if out["ok"] == true {
        return;
    }
    let Some(error) = out["error"].as_str() else {
        return;
    };
    let reason = out["control_reason"].as_str().unwrap_or(error);
    let done = out["completed"].as_u64().unwrap_or(0) as usize;
    let unknown = out["outcome_unknown"] == true || error == "outcome_unknown";
    let sent = out["dispatched"] == true || done > 0;
    let partial = steps.is_some_and(|n| done > 0 && done < n);
    let execution = if unknown {
        "unknown"
    } else if partial {
        "partial"
    } else if sent {
        "sent"
    } else {
        "not_sent"
    };
    let hint = match reason {
        "browser_not_foreground" => "The active window is not a browser. Verify foreground_app and the intended window before searching.",
        "text_not_unique_or_missing" if out["controls_more"] == true => {
            "No unique reliable OCR match. Continue look with more=true until the target is found or controls_more stops. A regional crop restarts paging. Do not infer absence or guess coordinates."
        }
        "text_not_unique_or_missing" => {
            "OCR could not isolate one reliable match. Check the visible labels in a regional crop and use a more distinctive phrase. Do not guess coordinates or infer absence."
        }
        "invalid_target_text" => "Use a visible label with at least two letters and at most 96 UTF-8 bytes.",
        "control_disabled" => {
            "The requested control was disabled. Check prerequisites or choose another enabled target. Do not click its coordinates."
        }
        "action_unavailable" => {
            "That control did not offer this action. Check enabled and actions on the intended target."
        }
        "control_not_in_view" => {
            "ID absent from the submitted view. Check controls_more. A missing ID does not prove the target is absent from the page."
        }
        "ambiguous_control" | "invalid_control" => {
            "No unique usable control. Check its ID, enabled state and allowed actions."
        }
        "expired_frame" => {
            "Raw frame expired or was consumed. Use look and act with a new view. Discard the old frame."
        }
        "view_mismatch" | "view_invalidated" | "observe_first" => {
            "No matching active view. Discard old IDs and coordinates."
        }
        "stale_controls" | "controls_changed" => {
            "The target or its context changed. Identify it again by name, role and nearby controls."
        }
        "screen_changed" | "target_changed" | "display_changed" | "stale_image"
        | "unstable_window" => {
            "The image or window changed. Recheck the target location. Discard old coordinates."
        }
        "focus_changed" | "keyboard_context_changed" | "focus_unavailable" | "focus_denied" => {
            "Check the active window and focused field before typing."
        }
        "read_only" | "permissions_changed" => {
            "Input permission unavailable. Check control_status and control_hint before proceeding."
        }
        "incomplete_controls" => "Partial table. A unique receipt cannot be checked across pages.",
        "expect_already_visible" => {
            "Expected label already visible before input. Choose a new, unique receipt."
        }
        "receipt_missing" => match out["receipt_evidence"].as_str() {
            Some("multiple_matches") => {
                "Several controls matched the expected label. Inspect their context."
            }
            Some("incomplete_controls") => {
                "The control table is incomplete. A unique receipt cannot be confirmed."
            }
            Some("session_changed") => {
                "The session or input permission changed before verification."
            }
            _ => "The expected label was not observed. The action may still have succeeded.",
        },
        "field_not_empty" => {
            "Field already contains text. Check its contents before deciding how to proceed."
        }
        "unsupported_input" => {
            "This host did not advertise the requested input. Check available actions."
        }
        "session_changed" => {
            "Session or permissions changed. Check the connection and control status."
        }
        "stopped" | "session_expired" => "The session is no longer active.",
        "outcome_unknown" => {
            "Delivery could not be confirmed. Inspect the result before deciding what to do."
        }
        _ => "Check the error and current desktop before deciding how to proceed.",
    };
    let inspect = if out["view"].is_string() {
        "returned_view"
    } else if matches!(error, "stopped" | "session_expired") {
        "session"
    } else {
        "look"
    };
    let mut failure = json!({"reason":reason,"execution":execution,"retryable":false,"inspect":inspect,"hint":hint});
    if let Some(evidence) = out.get("receipt_evidence") {
        failure["evidence"] = evidence.clone();
    }
    if let Some(index) = out["failed_step"].as_u64() {
        failure["step"] = json!(index);
    }
    let guard = if unknown {
        "Outcome unknown. Never resend."
    } else if partial {
        "Check completed actions. Never replay the flow."
    } else if sent {
        "Input sent. Never repeat it."
    } else {
        "Input not sent."
    };
    let source = match inspect {
        "returned_view" => "Inspect the returned view and use only its IDs.",
        "session" => "Check session status.",
        _ => "Get a fresh observation with look before further input.",
    };
    let next = format!("{guard} {hint} {source}");
    let fields = out.as_object_mut().unwrap();
    fields.remove("receipt_evidence");
    fields.remove("control_reason");
    fields.remove("failed_step");
    out["failure"] = failure;
    out["next"] = json!(next);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_receipt_evidence_without_echoing_expected_text() {
        for (rows, expected) in [
            (json!([]), "no_match"),
            (json!([{"partial":true}]), "incomplete_controls"),
            (json!([{"name":"Done"},{"name":"Done"}]), "multiple_matches"),
        ] {
            let out = json!({"controls":rows,"writable":true});
            assert_eq!(receipt_evidence(&out, "Done"), expected);
        }
    }

    #[test]
    fn uncertain_delivery_overrides_known_prefix() {
        let mut out = json!({"ok":false,"error":"outcome_unknown","outcome_unknown":true,"completed":1,"dispatched":true,"failed_step":2});
        describe(&mut out, Some(3));
        assert_eq!(out["failure"]["execution"], "unknown");
        assert_eq!(out["failure"]["step"], 2);
        assert_eq!(out["completed"], 1);
        assert_eq!(out["failure"]["retryable"], false);
    }
}
