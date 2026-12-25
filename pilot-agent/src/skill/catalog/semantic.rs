//! Recognize only complete, unconditional form commands. Match values literally;
//! the recognized intent never contains them. No fuzzy scores authorize writes.
use super::*;

fn prefix<'a>(text: &'a str, words: &[&str]) -> Option<&'a str> {
    words.iter().find_map(|word| {
        text.get(..word.len())?
            .eq_ignore_ascii_case(word)
            .then(|| text[word.len()..].trim_start())
    })
}

// A word following a literal must start at a word boundary. For example,
// a field value ending in "and" must not absorb a missing separator.
fn separated<'a>(text: &'a str, words: &[&str]) -> Option<&'a str> {
    let tail = text.trim_start();
    if tail.len() == text.len() {
        return None;
    }
    prefix(tail, words)
}

// Only strip paired delimiters *around* a known literal. Never reinterpret
// escapes or parse a quoted string as an additional source of field values.
fn literal<'a>(text: &'a str, expected: &str) -> Option<&'a str> {
    if let Some(tail) = text.strip_prefix(expected) {
        return Some(tail);
    }
    let open = text.chars().next()?;
    let close = match open {
        '"' | '\'' | '`' => open,
        '“' => '”',
        '‘' => '’',
        '「' => '」',
        _ => return None,
    };
    if expected.contains(close) {
        return None;
    }
    text.strip_prefix(open)?
        .strip_prefix(expected)?
        .strip_prefix(close)
}

fn assignment<'a>(text: &'a str, name: &str, value: &str) -> Option<&'a str> {
    if let Some(s) = prefix(text, &["enter ", "type ", "put ", "输入"]) {
        let s = literal(s, value)?;
        let destination =
            prefix(s.trim_start(), &["到", "至"]).or_else(|| separated(s, &["into ", "in "]))?;
        return literal(destination, name);
    }
    if let Some(s) = text.strip_prefix('在')
        && let Some(s) = literal(s.trim_start(), name)
        && let Some(s) = prefix(
            s.trim_start(),
            &["中输入", "中填入", "里输入", "里填入", "输入", "填入"],
        )
    {
        return literal(s, value);
    }
    literal(value_start(text, name)?, value)
}

fn value_start<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let s = prefix(text, &["fill ", "set ", "把", "将", "填写", "设置"]).unwrap_or(text);
    let s = literal(s, name)?;
    separated(s, &["with ", "to "]).or_else(|| {
        prefix(
            s.trim_start(),
            &[
                "=",
                "设为",
                "设置为",
                "填入",
                "填写为",
                "填成",
                "改为",
                "改成",
                "填写",
                "填为",
                "为",
                "：",
                ":",
            ],
        )
    })
}

fn field_separator(rest: &str) -> Option<&str> {
    separated(rest, &["and "]).or_else(|| {
        prefix(
            rest.trim_start(),
            &[", and ", "、", "，", ",", "和", "及", "并", ";", "；"],
        )
    })
}

fn button_separator(rest: &str) -> Option<&str> {
    separated(rest, &["then ", "and "]).or_else(|| {
        prefix(
            rest.trim_start(),
            &[
                ", then ",
                "; then ",
                ", and ",
                "；然后",
                "，最后",
                "，然后",
                "，再",
                "，并",
                "然后",
                "再",
                "并",
                "，",
                ",",
                ";",
                "；",
            ],
        )
    })
}

// Inference is intentionally narrower than matching known values. A bare value
// must be a single token. Require quotes for free text to avoid swallowing
// conditions, further instructions or negation as part of a field.
fn token(s: &str) -> Option<(&str, &str)> {
    let first = s.chars().next()?;
    let close = match first {
        '"' | '\'' => first,
        '“' => '”',
        '「' => '」',
        _ => {
            let n = s
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(b))
                .count();
            let (value, rest) = s.split_at(n);
            if value.is_empty()
                || !value.bytes().any(|b| b.is_ascii_alphanumeric())
                || ["unknown", "tbd", "unspecified", "null", "none"]
                    .iter()
                    .any(|w| value.eq_ignore_ascii_case(w))
            {
                return None;
            }
            return Some((value, rest));
        }
    };
    s[first.len_utf8()..].split_once(close)
}

/// Parse a complete instruction before opening the remote window. Aliases are
/// launcher-supplied labels, never extra permissions or model-provided values.
pub fn bind_goal(goal: &str, allow: &Grant, aliases: &Values) -> Result<Values> {
    let bad = "invalid_goal";
    let [button] = allow.invoke.as_slice() else {
        return Err(bad);
    };
    if !(1..=7).contains(&allow.set_text.len())
        || goal.len() > 4096
        || goal.chars().any(char::is_control)
        || button.trim().is_empty()
        || allow.click_rect.is_some()
    {
        return Err(bad);
    }
    let mut labels: Values = allow
        .set_text
        .iter()
        .map(|k| (k.clone(), k.clone()))
        .collect();
    for (label, key) in aliases {
        if label.trim().is_empty()
            || !allow.set_text.contains(key)
            || labels.insert(label.clone(), key.clone()).is_some()
        {
            return Err("invalid_goal_alias");
        }
    }
    let goal = goal.trim();
    let mut rest = prefix(goal, &["please ", "请帮我", "请", "麻烦"]).unwrap_or(goal);
    let mut values = Values::new();
    for i in 0..allow.set_text.len() {
        if i > 0 {
            rest = field_separator(rest).ok_or(bad)?;
        }
        let mut candidates = labels.iter().filter_map(|(label, key)| {
            let text = value_start(rest, label)?;
            let (value, tail) = token(text)?;
            Some((key, value, tail))
        });
        let (key, value, tail) = candidates.next().ok_or(bad)?;
        if candidates.next().is_some() || values.insert(key.clone(), value.to_owned()).is_some() {
            return Err(bad);
        }
        rest = tail;
    }
    let action = button_separator(rest).ok_or("explicit_submit_required")?;
    let action = prefix(
        action,
        &[
            "click ",
            "press ",
            "点击一次",
            "点击",
            "单击",
            "按下",
            "点一下",
            "点一次",
            "点",
        ],
    )
    .ok_or("explicit_submit_required")?;
    let tail = literal(action, button).ok_or("explicit_submit_required")?;
    if !matches!(
        tail.trim_start(),
        "" | "。" | "." | "一次" | "一次。" | "并核对结果" | "并核对结果。"
    ) && !matches!(separated(tail, &["once"]), Some("" | "."))
    {
        return Err(bad);
    }
    validate_values(goal, allow, &values)?;
    Ok(values)
}

// The delegation front end appends a machine-generated binding reminder.
// Only the exact serialization of this task's bindings and terminal can be
// removed. The user's own text must still match the entire grammar below.
fn user_goal<'a>(task: &'a Task, values: &Values) -> &'a str {
    if let [button] = task.allow.invoke.as_slice()
        && task.goal.contains('\n')
    {
        let suffix = format!(
            "\nSet fields exactly as specified in {} then invoke {}.",
            json!(values),
            json!(button)
        );
        if let Some(goal) = task.goal.strip_suffix(&suffix) {
            return goal.trim();
        }
    }
    task.goal.trim()
}

pub(crate) fn form_id(task: &Task, scope: Scope, values: &Values) -> Option<(String, Vec<String>)> {
    if values.is_empty()
        || task.allow.invoke.is_empty()
        || values.len() + task.allow.invoke.len() > 8
        || values.len() != task.allow.set_text.len()
        || task.allow.click_rect.is_some()
        || matches!(scope, Scope::Desktop)
        || !task.allow.set_text.iter().all(|n| values.contains_key(n))
        || values.keys().any(|k| !task.allow.set_text.contains(k))
    {
        return None;
    }
    let goal = user_goal(task, values);
    let mut rest = prefix(goal, &["please ", "请帮我", "请"]).unwrap_or(goal);
    let mut seen = BTreeSet::new();
    for i in 0..values.len() {
        if i > 0 {
            rest = field_separator(rest)?;
        }
        let mut matches = values
            .iter()
            .filter_map(|(k, v)| assignment(rest, k, v).map(|tail| (k, tail)));
        let (key, tail) = matches.next()?;
        if matches.next().is_some() || !seen.insert(key) {
            return None;
        }
        rest = tail;
    }
    let mut buttons = Vec::new();
    for _ in &task.allow.invoke {
        rest = button_separator(rest)?;
        rest = prefix(
            rest,
            &[
                "click ",
                "press ",
                "select ",
                "点击",
                "单击",
                "按下",
                "点一下",
            ],
        )
        .unwrap_or(rest);
        let mut matches = task
            .allow
            .invoke
            .iter()
            .filter_map(|b| literal(rest, b).map(|tail| (b, tail)));
        let (button, tail) = matches.next()?;
        if matches.next().is_some() || buttons.contains(button) {
            return None;
        }
        buttons.push(button.clone());
        rest = tail;
    }
    if !matches!(rest.trim_start(), "" | "." | "。" | "一次" | "一次。")
        && !matches!(separated(rest, &["once"]), Some("" | "."))
    {
        return None;
    }
    let id = if let [button] = buttons.as_slice() {
        fingerprint(&("form-v1", scope, seen, button, &task.expect))
    } else {
        fingerprint(&("staged-form-v1", scope, seen, &buttons, &task.expect))
    };
    Some((id, buttons))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(goal: &str) -> Option<String> {
        let t: Task = serde_json::from_value(json!({
            "goal":goal,"allow":{"set_text":["City","Team"],"invoke":["Apply"]},
            "expect":{"name":"Completed","role":"label"}
        }))
        .unwrap();
        let values = Values::from([
            ("City".into(), "Rome".into()),
            ("Team".into(), "Hazel".into()),
        ]);
        form_id(&t, Scope::Socket, &values).map(|x| x.0)
    }

    #[test]
    fn whole_request_must_bind_each_field_and_terminal() {
        let id = key("Fill City with Rome and Team=Hazel, then click Apply.").unwrap();
        for s in [
            "请把Team填为Hazel，City设为Rome，然后点击Apply。",
            "Set Team to Hazel, enter Rome into City then press Apply once",
            "City=Rome, Team=Hazel, Apply",
        ] {
            assert_eq!(key(s).as_ref(), Some(&id), "{s}");
        }
        for s in [
            "City=Hazel, Team=Rome, Apply",
            "City=Rome,City=Rome,Apply",
            "City=Rome,Apply",
            "If ready City=Rome, Team=Hazel, Apply",
            "City=Rome, Team=Hazel, don't Apply",
            "City=Rome, Team=Hazel, Apply twice",
            "City=Rome, Team=Hazel, Apply then Delete",
            "City=Rome, Team=Hazel, Preview",
            "City=Rome, Team=Hazel，不要点击Apply",
        ] {
            assert!(key(s).is_none(), "{s}");
        }
    }
}
