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

fn assignment<'a>(text: &'a str, name: &str, value: &str) -> Option<&'a str> {
    let after = |s: &'a str, literal: &str| s.strip_prefix(literal).map(str::trim_start);
    if let Some(s) = prefix(text, &["enter ", "type ", "put ", "输入"]) {
        let s = after(s, value)?;
        return after(
            prefix(s, &[" into ", " in ", "到", "至", "into ", "in "])?,
            name,
        );
    }
    let s = prefix(text, &["fill ", "set ", "把", "将", "填写", "设置"]).unwrap_or(text);
    let s = after(s, name)?;
    let s = prefix(
        s,
        &[
            "with ",
            "to ",
            "=",
            "设为",
            "设置为",
            "填入",
            "填写为",
            "填成",
            "改为",
            "填写",
            "填为",
            "为",
            "：",
            ":",
        ],
    )?;
    after(s, value)
}

pub(super) fn form_id(task: &Task, scope: Scope, values: &Values) -> Option<(String, Vec<String>)> {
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
    let goal = task.goal.trim();
    let mut rest = prefix(goal, &["please ", "请帮我", "请"]).unwrap_or(goal);
    let mut seen = BTreeSet::new();
    for i in 0..values.len() {
        if i > 0 {
            rest = prefix(
                rest,
                &[", and ", " and ", "and ", "、", "，", ",", "和", "及", "并"],
            )?;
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
        rest = prefix(
            rest,
            &[
                ", then ",
                "then ",
                ", and ",
                "and ",
                "，然后",
                "，再",
                "，并",
                "然后",
                "再",
                "并",
                "，",
                ",",
            ],
        )?;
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
            .filter_map(|b| rest.strip_prefix(b).map(|tail| (b, tail)));
        let (button, tail) = matches.next()?;
        if matches.next().is_some() || buttons.contains(button) {
            return None;
        }
        buttons.push(button.clone());
        rest = tail.trim_start();
    }
    if !matches!(rest, "" | "." | "。" | "once" | "once." | "一次" | "一次。") {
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
