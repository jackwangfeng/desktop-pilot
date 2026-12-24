//! Deterministic desktop commands. Preview is read-only and bound to the
//! observed window, controls and exact text. No shell, clipboard or model.
use crate::{cli::Cli, *};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    window: u32,
    text: String,
    preview: Option<String>,
}

fn parse_step(text: &str) -> Result<Action> {
    let text = text.trim();
    let click = ["点击", "点一下", "按下", "click "]
        .iter()
        .find_map(|p| text.strip_prefix(p));
    if let Some(name) = click {
        let name = name.trim();
        if !matches!(
            name.to_ascii_lowercase().as_str(),
            "预览"
                | "搜索"
                | "查找"
                | "下一步"
                | "上一步"
                | "刷新"
                | "展开"
                | "收起"
                | "检查"
                | "验证"
                | "preview"
                | "search"
                | "find"
                | "next"
                | "back"
                | "refresh"
                | "check"
                | "verify"
        ) {
            return Err("unsupported_button");
        }
        return Ok(Action::Invoke {
            name: name.to_owned(),
        });
    }
    let pair = if let Some(s) = text.strip_prefix('把').or_else(|| text.strip_prefix('将')) {
        s.split_once("填写为")
            .or_else(|| s.split_once("填成"))
            .or_else(|| s.split_once("设为"))
    } else if let Some(s) = text.strip_prefix('在') {
        s.split_once("输入").or_else(|| s.split_once("填写"))
    } else if let Some(s) = text
        .strip_prefix("填写")
        .or_else(|| text.strip_prefix("fill "))
    {
        s.split_once('=')
    } else {
        None
    };
    let (name, value) = pair.ok_or("unsupported_command")?;
    let (name, value) = (name.trim(), value.trim());
    if !valid(name)
        || !valid(value)
        || [
            "密码",
            "口令",
            "验证码",
            "password",
            "passcode",
            "secret",
            "token",
        ]
        .iter()
        .any(|w| name.to_lowercase().contains(w))
    {
        return Err("unsupported_field");
    }
    Ok(Action::SetText {
        name: name.into(),
        value: value.into(),
    })
}

fn parse(text: &str) -> Result<Vec<Action>> {
    if text.len() > 2048 || text.chars().any(char::is_control) {
        return Err("invalid_command");
    }
    let text = text
        .trim()
        .strip_prefix('请')
        .unwrap_or(text.trim())
        .replace(", then ", "，然后");
    let mut steps = Vec::new();
    for piece in text.split("，然后") {
        if steps.len() >= 4 || matches!(steps.last(), Some(Action::Invoke { .. })) {
            return Err("invalid_sequence");
        }
        let action = parse_step(piece)?;
        if let Action::SetText { name, .. } = &action
            && steps
                .iter()
                .any(|a| matches!(a, Action::SetText{name:n,..} if n==name))
        {
            return Err("duplicate_action");
        }
        steps.push(action)
    }
    Ok(steps)
}

fn roles(obs: &Observation, actions: &[Action]) -> Result<Vec<String>> {
    actions
        .iter()
        .map(|action| {
            let name = match action {
                Action::SetText { name, .. } | Action::Invoke { name } => name,
                _ => return Err("outside_scope"),
            };
            let c = control(obs, name, action.kind())?;
            if !c.enabled
                || !matches!(
                    (action, c.role.as_str()),
                    (Action::SetText { .. }, "text")
                        | (Action::Invoke { .. }, "push-button" | "button")
                )
            {
                return Err("unsupported_control");
            }
            Ok(c.role.clone())
        })
        .collect()
}

pub fn execute(req: Request, write: bool) -> Result<Value> {
    let actions = parse(&req.text)?;
    let mut cli = Cli::window_controls(req.window, write, true)?;
    let mut obs = cli.observe(1)?;
    let expected = roles(&obs, &actions)?;
    let window = cli.window_identity()?.clone();
    if window["xid"] != req.window {
        return Err("window_changed");
    }
    let geometry = cli.target_geometry(&actions)?;
    let fingerprint =
        blake3::hash(&serde_json::to_vec(&(&window, &actions, &expected, &geometry)).unwrap())
            .to_hex()
            .to_string();
    if !write {
        return Ok(json!({"ok":true,"actions":actions,"window":window,"preview":fingerprint}));
    }
    if req.preview.as_ref() != Some(&fingerprint) {
        return Err("preview_changed");
    }
    for (index, action) in actions.iter().enumerate() {
        if index > 0 {
            obs = cli.observe(index as u32 + 1)?;
            if cli.window_identity()? != &window
                || roles(&obs, &actions[index..])? != expected[index..]
                || cli.target_geometry(&actions[index..])? != geometry[index..]
            {
                return Err("preview_changed");
            }
        }
        cli.dispatch(obs.turn, action)?;
    }
    Ok(json!({"ok":true,"acknowledged":actions.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chinese_and_english() {
        assert_eq!(
            parse("请把城市填成深圳，然后点击预览").unwrap(),
            parse("fill 城市=深圳, then click 预览").unwrap()
        );
        assert!(
            matches!(&parse("在搜索框输入明天的天气").unwrap()[0],Action::SetText{name,value} if name=="搜索框" && value=="明天的天气")
        );
    }
    #[test]
    fn fail_closed() {
        for text in [
            "点击发送",
            "点击发布",
            "在密码输入123",
            "点击预览，然后点击搜索",
            "填写A=1，然后填写A=2",
            "随便点击",
            "填写A=1\n点击预览",
            "在搜索输入",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }
}
