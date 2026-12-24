//! One bounded, declarative web task. Only selectors and approved operations;
//! never evaluate JavaScript, launch a shell, or forward a supplied frame.
use super::*;
use std::io::Read;

pub(super) fn parse_args(args: &[String]) -> io::Result<(u32, bool, bool)> {
    let bad = || io::Error::other("expected web XID [--write] session|script");
    let (x, write, mode) = match args {
        [x, m] => (x, false, m),
        [x, w, m] if w == "--write" => (x, true, m),
        _ => return Err(bad()),
    };
    let id = x.parse::<u32>().ok().filter(|v| *v > 0).ok_or_else(bad)?;
    match mode.as_str() {
        "session" => Ok((id, write, false)),
        "script" if write => Ok((id, true, true)),
        _ => Err(bad()),
    }
}

fn valid_text(v: &Value, limit: usize) -> bool {
    v.as_str()
        .is_some_and(|s| !s.is_empty() && s.len() <= limit)
}
fn valid(task: &Value) -> bool {
    let Some(steps) = task["steps"].as_array() else {
        return false;
    };
    let receipt = task.get("receipt");
    if !valid_text(&task["anchor"], 256)
        || task.as_object().unwrap().len() != 2 + usize::from(receipt.is_some())
        || !(1..=16).contains(&steps.len())
        || receipt.is_some_and(|r| !valid_text(r, 256))
    {
        return false;
    }
    steps.iter().enumerate().all(|(i, s)| {
        let Some(obj) = s.as_object() else {
            return false;
        };
        if !valid_text(&s["name"], 1024) {
            return false;
        }
        let op = s["op"].as_str().unwrap_or("");
        if op == "invoke" {
            return obj.len() == 2 && i + 1 == steps.len() && receipt.is_some();
        }
        if !valid_text(&s["value"], 4096)
            || s["value"].as_str().unwrap().chars().any(|c| {
                (c.is_control() && !(c == '\n' && matches!(op, "set_text" | "replace_text")))
                    || matches!(c, '\u{2028}' | '\u{2029}')
            })
        {
            return false;
        }
        match op {
            "replace_text" | "replace_input" => obj.len() == 4 && valid_text(&s["expected"], 16384),
            "set_text" | "insert_text" => obj.len() == 3,
            _ => false,
        }
    })
}

fn labels(obs: &Value, name: &Value) -> usize {
    obs["controls"].as_array().map_or(0, |rows| {
        rows.iter()
            .filter(|r| r["role"] == "label" && r["name"] == *name)
            .count()
    })
}

pub(super) fn run(
    input: impl BufRead,
    write: bool,
    mut send: impl FnMut(Value) -> io::Result<Value>,
) -> io::Result<Value> {
    if !write {
        return Ok(json!({"ok":false,"error":"read_only"}));
    }
    let mut data = Vec::new();
    input.take(131073).read_to_end(&mut data)?;
    let task: Value = serde_json::from_slice(&data).unwrap_or_default();
    if data.len() > 131072 || !valid(&task) {
        return Ok(json!({"ok":false,"error":"invalid_script"}));
    }
    let mut completed = 0;
    let result = (|| -> Result<(), String> {
        let mut call = |request: Value| {
            let response = send(request).map_err(|_| "outcome_unknown".to_owned())?;
            if response["ok"] != true {
                return Err(response["error"]
                    .as_str()
                    .unwrap_or("outcome_unknown")
                    .to_owned());
            }
            Ok(response)
        };
        for step in task["steps"].as_array().unwrap() {
            let obs = call(json!({"op":"observe"}))?;
            if labels(&obs, &task["anchor"]) != 1 {
                return Err("anchor_changed".into());
            }
            if let Some(name) = task.get("receipt")
                && labels(&obs, name) > 0
            {
                return Err("already_satisfied".into());
            }
            let mut matches = obs["controls"].as_array().unwrap().iter().filter(|r| {
                r["name"] == step["name"]
                    && r["actions"]
                        .as_array()
                        .is_some_and(|a| a.contains(&step["op"]))
            });
            let row = matches.next().ok_or("missing_control")?;
            if matches.next().is_some() {
                return Err("ambiguous_control".into());
            }
            let mut action = step.clone();
            action.as_object_mut().unwrap().remove("name");
            action["id"] = row["id"].clone();
            action["frame"] = obs["frame"].clone();
            let reply = call(action)?;
            let key = if step["op"] == "invoke" {
                "posted"
            } else {
                "verified"
            };
            if reply[key] != true {
                return Err("outcome_unknown".into());
            }
            completed += 1;
        }
        if let Some(name) = task.get("receipt") {
            let start = std::time::Instant::now();
            loop {
                let obs = call(json!({"op":"observe"}))?;
                if labels(&obs, name) == 1 {
                    break;
                }
                if start.elapsed() >= std::time::Duration::from_secs(3) {
                    return Err("receipt_timeout".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(70));
            }
        }
        Ok(())
    })();
    Ok(json!({"ok":result.is_ok(),"error":result.err(),"completed":completed}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        for (line, ok) in [
            ("8 session", true),
            ("8 --write script", true),
            ("8 script", false),
            ("0 --write script", false),
            ("1 --write script shell", false),
        ] {
            let args = line
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>();
            assert_eq!(parse_args(&args).is_ok(), ok);
        }
    }
    fn task() -> Value {
        json!({"anchor":"Form","steps":[{"op":"replace_text","name":"Note","expected":"old","value":"中文\n正文"},{"op":"invoke","name":"Apply"}],"receipt":"Done"})
    }
    #[test]
    fn invalid_script_has_no_side_effect() {
        for bad in [
            json!({"op":"shell"}),
            json!({"op":"invoke","name":"Apply","frame":"f"}),
            json!({"op":"replace_text","name":"Apply","value":"bad"}),
        ] {
            let mut t = task();
            t["steps"][1] = bad;
            let result = run(t.to_string().as_bytes(), true, |_| panic!()).unwrap();
            assert_eq!(result["error"], "invalid_script");
        }
        assert_eq!(
            run(task().to_string().as_bytes(), false, |_| panic!()).unwrap()["error"],
            "read_only"
        );
    }
    #[test]
    fn check_each_step() {
        for mode in ["ok", "ambiguous", "stale", "receipt", "anchor"] {
            let mut sent = 0;
            let r=run(task().to_string().as_bytes(),true,|req| {
                if req["op"]=="observe" {
                    let mut rows=json!([{"role":"label","name":if mode=="anchor"{"Other"}else{"Form"}},
                        {"name":"Note","actions":["replace_text"],"id":"n"},
                        {"name":"Apply","actions":["invoke"],"id":"a"}]);
                    if mode=="ambiguous" {let copy=rows[1].clone();rows.as_array_mut().unwrap().push(copy);}
                    if mode=="receipt" || sent==2 {rows.as_array_mut().unwrap().push(json!({"role":"label","name":"Done"}));}
                    return Ok(json!({"ok":true,"frame":sent,"controls":rows}));
                }
                assert_eq!(req["frame"],sent);
                sent+=1;
                if mode=="stale" {return Ok(json!({"ok":false,"error":"stale_controls"}));}
                if sent==1 {assert_eq!(req["expected"],"old");return Ok(json!({"ok":true,"verified":true}));}
                assert_eq!(req["id"],"a");
                Ok(json!({"ok":true,"posted":true}))
            }).unwrap();
            assert_eq!(
                sent,
                match mode {
                    "ok" => 2,
                    "stale" => 1,
                    _ => 0,
                }
            );
            assert_eq!(r["ok"], mode == "ok");
            assert!(!r.to_string().contains("old"));
        }
    }
}
