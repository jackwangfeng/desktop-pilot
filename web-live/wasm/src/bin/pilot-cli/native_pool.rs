//! Trusted local callers only. Keep the process, never the target or its leases.
use super::*;

pub(super) fn writable(args: &[String]) -> io::Result<bool> {
    match args {
        [a, b] if a == "native-pool" && b == "session" => Ok(false),
        [a, f, b] if a == "native-pool" && f == "--write" && b == "session" => Ok(true),
        _ => Err(io::Error::other("expected native-pool [--write] session")),
    }
}

pub(super) fn run(
    args: &[String],
    input: impl BufRead,
    host: fn(Value) -> io::Result<Value>,
) -> io::Result<()> {
    let write = writable(args)?;
    let mut pool = Pool {
        host,
        write,
        agent: None,
    };
    session(input, |req| pool.step(req))
}

struct Pool {
    host: fn(Value) -> io::Result<Value>,
    write: bool,
    agent: Option<Agent>,
}
impl Pool {
    fn close(&mut self) -> io::Result<Value> {
        self.agent = None;
        let r = (self.host)(json!({"op":"close"}))?;
        if r["ok"] != true {
            return Err(io::Error::other("native_close_failed"));
        }
        Ok(json!({"ok":true,"released":true}))
    }
    fn step(&mut self, req: Value) -> io::Result<Value> {
        if req == json!({"op":"handoff"}) {
            return self.close();
        }
        if req == json!({"op":"ready"}) && self.agent.is_none() {
            return (self.host)(json!({"op":"native_ready"}));
        }
        if self.agent.is_some() && req["op"] == "perform_named" {
            let valid = req["name"].as_str().is_some_and(|name| {
                !name.trim().is_empty()
                    && name.chars().count() < 256
                    && !name.chars().any(char::is_control)
            }) && req
                .as_object()
                .is_some_and(|o| match req["action"].as_str() {
                    Some("invoke") => {
                        o.len() == 3
                            || (o.len() == 4
                                && req["after_label"].as_str().is_some_and(|s| {
                                    !s.trim().is_empty()
                                        && s.chars().count() < 256
                                        && !s.chars().any(char::is_control)
                                }))
                    }
                    Some("set_text") => {
                        o.len() == 4
                            && req["value"].as_str().is_some_and(|v| {
                                !v.is_empty()
                                    && v.chars().count() <= 256
                                    && !v.chars().any(char::is_control)
                            })
                    }
                    _ => false,
                });
            if !self.write || !valid {
                self.close()?;
                return Ok(
                    json!({"ok":false,"error":if self.write {"invalid_action"} else {"read_only"}}),
                );
            }
            // A compound observation consumes any previously exposed frame.
            self.agent = None;
            let result = (self.host)(req)?;
            if result["ok"] == true
                || matches!(
                    result["error"].as_str(),
                    Some("control_not_ready" | "unstable_window")
                )
            {
                self.agent = Some(local::scoped(Box::new(self.host), self.write));
            } else {
                self.close()?;
            }
            return Ok(result);
        }
        if let Some(agent) = self.agent.as_mut() {
            if req == json!({"op":"observe","controls_only":true})
                || matches!(req["op"].as_str(), Some("set_text" | "invoke"))
                    && req.get("target").is_none()
            {
                let observe = req["op"] == "observe";
                let r = command(agent, req)?;
                if r["ok"] != true && !(observe && r["error"] == "unstable_window") {
                    self.close()?;
                }
                return Ok(r);
            }
            self.close()?;
            return Ok(json!({"ok":false,"error":"handoff_required"}));
        }
        let valid = req["op"] == "route"
            && req.as_object().is_some_and(|o| o.len() == 4)
            && matches!(req["xid"].as_u64(), Some(1..=4294967295))
            && matches!(req["pid"].as_u64(), Some(1..=2147483647))
            && req["title"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 1024);
        if !valid {
            return Ok(json!({"ok":false,"error":"native_route_required"}));
        }
        let r = (self.host)(
            json!({"op":"open_native","write":self.write,"web_only":false,"xid":req["xid"],"pid":req["pid"],"title":req["title"]}),
        )?;
        if r["ok"] != true {
            self.close()?;
            return Ok(r);
        }
        if r["scope"] != "application"
            || ["xid", "pid", "title"].iter().any(|&k| r[k] != req[k])
            || r["process_started"].as_i64().is_none_or(|t| t <= 0)
        {
            self.close()?;
            return Ok(json!({"ok":false,"error":"target_changed"}));
        }
        self.agent = Some(local::scoped(Box::new(self.host), self.write));
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn host(req: Value) -> io::Result<Value> {
        Ok(match req["op"].as_str().unwrap() {
            "close" => json!({"ok":true}),
            "open_native" => {
                json!({"ok":true,"xid":7,"pid":5,"title":"A","scope":"application","process_started":321})
            }
            "live" => {
                json!({"ok":true,"controls_only":true,"frame":"f1","window":{"xid":7,"title":"A","rect":[0,0,100,100]},"controls":[{"id":"a","enabled":true,"actions":["invoke"]}]})
            }
            _ => panic!("unexpected host operation"),
        })
    }
    #[test]
    fn strict_startup_and_read_only() {
        let args = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        assert!(writable(&args("native-pool --write session")).unwrap());
        assert!(!writable(&args("native-pool session")).unwrap());
        for bad in [
            "native-pool --write",
            "native-pool --write session --write",
            "auto 7 session",
        ] {
            assert!(writable(&args(bad)).is_err());
        }
        run(&args("native-pool session"), &b"quit\n"[..], host).unwrap();
        let mut pool = Pool {
            host,
            write: false,
            agent: None,
        };
        let route = json!({"op":"route","pid":5,"xid":7,"title":"A"});
        let mut bad = route.clone();
        bad["write"] = json!(true);
        assert_eq!(pool.step(bad).unwrap()["ok"], false);
        assert_eq!(pool.step(route.clone()).unwrap()["ok"], true);
        pool.step(json!({"op":"observe","controls_only":true}))
            .unwrap();
        assert_eq!(
            pool.step(json!({"op":"invoke","id":"a","frame":"f1"}))
                .unwrap()["error"],
            "read_only"
        );
        assert!(pool.agent.is_none());
        for req in [
            json!({"op":"observe","image":true}),
            json!({"op":"select_window","xid":9}),
            json!({"op":"focus_window"}),
            json!({"op":"web"}),
            json!({"op":"open_desktop"}),
        ] {
            pool.step(route.clone()).unwrap();
            assert_eq!(pool.step(req).unwrap()["ok"], false);
            assert!(pool.agent.is_none());
        }
    }
    #[test]
    fn named_actions_are_local_strict_and_write_only() {
        let mut pool = Pool {
            host,
            write: false,
            agent: None,
        };
        let route = json!({"op":"route","pid":5,"xid":7,"title":"A"});
        let invoke = json!({"op":"perform_named","name":"Confirm","action":"invoke"});
        assert_eq!(
            pool.step(invoke.clone()).unwrap()["error"],
            "native_route_required"
        );
        pool.step(route.clone()).unwrap();
        assert_eq!(pool.step(invoke.clone()).unwrap()["error"], "read_only");
        pool.write = true;
        for (k, v) in [
            ("action", json!("click")),
            ("value", json!("text")),
            ("name", json!(" ")),
            ("name", json!("x".repeat(256))),
            ("frame", json!("f1")),
            ("target", json!(7)),
            ("after_label", json!("")),
            ("after_label", json!("x\ny")),
            ("after_label", json!(false)),
        ] {
            pool.step(route.clone()).unwrap();
            let mut bad = invoke.clone();
            bad[k] = v;
            assert_eq!(pool.step(bad).unwrap()["error"], "invalid_action");
            assert!(pool.agent.is_none());
        }
        let field =
            json!({"op":"perform_named","action":"set_text","name":"Title","value":"bad\ntext"});
        pool.step(route).unwrap();
        assert_eq!(pool.step(field).unwrap()["error"], "invalid_action");
    }

    #[test]
    fn named_wait_consumes_frame_and_unknown_closes() {
        fn controlled(req: Value) -> io::Result<Value> {
            if req["op"] != "perform_named" {
                return host(req);
            }
            Ok(match req["name"].as_str().unwrap() {
                "Title" => json!({"ok":true}),
                "Later" => json!({"ok":false,"error":"control_not_ready"}),
                _ => json!({"ok":false,"error":"outcome_unknown"}),
            })
        }
        let mut pool = Pool {
            host: controlled,
            write: true,
            agent: None,
        };
        let route = json!({"op":"route","pid":5,"xid":7,"title":"A"});
        pool.step(route.clone()).unwrap();
        pool.step(json!({"op":"observe","controls_only":true}))
            .unwrap();
        let named = |name: &str| json!({"op":"perform_named","action":"invoke","name":name});
        assert_eq!(
            pool.step(named("Later")).unwrap()["error"],
            "control_not_ready"
        );
        assert!(pool.agent.is_some());
        assert_eq!(
            pool.step(json!({"op":"invoke","frame":"f1","id":"a"}))
                .unwrap()["ok"],
            false
        );
        pool.step(route).unwrap();
        let field = json!({"op":"perform_named","action":"set_text","name":"Title","value":"West"});
        assert_eq!(pool.step(field).unwrap()["ok"], true);
        assert_eq!(
            pool.step(named("Save")).unwrap()["error"],
            "outcome_unknown"
        );
        assert!(pool.agent.is_none());
    }

    #[test]
    fn bind_and_clear() {
        let mut pool = Pool {
            host,
            write: true,
            agent: None,
        };
        let route = json!({"op":"route","xid":7,"pid":5,"title":"A"});
        for (k, v) in [("pid", json!(6)), ("xid", json!(8)), ("title", json!("B"))] {
            let mut bad = route.clone();
            bad[k] = v;
            assert_eq!(pool.step(bad).unwrap()["error"], "target_changed");
            assert!(pool.agent.is_none());
        }
        assert_eq!(pool.step(route.clone()).unwrap()["ok"], true);
        assert_eq!(
            pool.step(route.clone()).unwrap()["error"],
            "handoff_required"
        );
        assert!(pool.agent.is_none());
        pool.step(route.clone()).unwrap();
        assert_eq!(
            pool.step(json!({"op":"observe","controls_only":true}))
                .unwrap()["frame"],
            "f1"
        );
        pool.step(json!({"op":"handoff"})).unwrap();
        pool.step(route).unwrap();
        assert_eq!(
            pool.step(json!({"op":"invoke","id":"a","frame":"f1"}))
                .unwrap()["ok"],
            false
        );
        assert!(pool.agent.is_none());
    }
}
