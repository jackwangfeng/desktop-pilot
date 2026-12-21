use super::*;

pub fn web() -> bool {
    std::env::args().nth(1).as_deref() == Some("--mcp-web")
}

pub fn workspace() -> bool {
    std::env::args().nth(1).as_deref() == Some("--mcp-office") || web()
}

pub fn writable(t: &Target) -> Result<()> {
    if workspace()
        && !web()
        && std::env::args().nth(4).as_deref() != Some(t.title.trim_start_matches("DesktopPilot "))
    {
        return Err("read_only_window");
    }
    Ok(())
}

pub fn target(name: &str) -> Result<Target> {
    let index = match name {
        "Web" if web() => 2,
        "Calc" => 2,
        "Writer" => 3,
        _ => return Err("invalid_window"),
    };
    let id = std::env::args()
        .nth(index)
        .and_then(|v| v.parse::<u32>().ok())
        .ok_or("invalid_window")?;
    Ok(Target {
        id: id.into(),
        title: if web() && std::env::args().nth(3).as_deref() == Some("--site") {
            std::env::args()
                .nth(4)
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
                .ok_or("invalid_window")?
        } else if web() && std::env::args().nth(3).as_deref() == Some("--selenium") {
            "Web form".into()
        } else {
            format!("DesktopPilot {name}")
        },
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    frame_id: u64,
    kind: String,
    value: String,
}

impl Session {
    pub(super) fn office(&mut self, args: Value, wait: &Wait) -> Result<Arc<Frame>> {
        let input: Input = serde_json::from_value(args).map_err(|_| "invalid_arguments")?;
        if web() && !(input.kind == "type" || (input.kind == "key" && input.value != "ctrl+s")) {
            return Err("invalid_input");
        }
        self.previous(input.frame_id)?;
        let base = self.last.take().unwrap();
        check(wait.cancel, wait.end)?;
        if input.kind == "focus" {
            let next = target(&input.value)?;
            self.backend.office_focus(&next)?;
            self.monitor = None;
            self.target = next;
        } else {
            writable(&self.target)?;
            self.backend
                .office_keys(&self.target, &base, &input.kind, &input.value, &|| {
                    check(wait.cancel, wait.end)
                })?;
        }
        if std::env::var_os("DESKTOP_PILOT_FAST_OFFICE").as_deref()
            == Some(std::ffi::OsStr::new("1"))
        {
            // Only the 1024x768 test workspace uses these toolbar bounds.
            // Wait for a visible document edit before releasing the next action.
            // Every subsequent input still validates the whole fresh frame.
            let start = Instant::now();
            let mut prev = self.capture()?;
            let mut since = Instant::now();
            let edit = matches!(input.kind.as_str(), "replace" | "fill");
            let region = if prev.width == 1024 && prev.height == 768 {
                Region {
                    x: 0,
                    y: 120,
                    width: 1024,
                    height: 580,
                }
            } else {
                prev.bounds()
            };
            loop {
                check(wait.cancel, wait.end)?;
                std::thread::sleep(Duration::from_millis(8));
                let current = self.capture()?;
                if prev != current {
                    since = Instant::now();
                }
                let ready = !edit || region.differs(&base, &current, 12)?;
                if ready
                    && since.elapsed() >= Duration::from_millis(32)
                    && start.elapsed() >= Duration::from_millis(48)
                {
                    return Ok(Arc::new(current));
                }
                if start.elapsed() >= Duration::from_millis(680) {
                    return if ready {
                        Ok(Arc::new(current))
                    } else {
                        Err("edit_unconfirmed")
                    };
                }
                prev = current;
            }
        }
        // Wait for redraw without replaying a command if there is no visible change.
        let settle = if input.kind == "fill" {
            // Calc changes selection immediately, but the formula bar, toolbar and
            // dirty marker can repaint later. Don't issue an intermediate frame ID.
            520
        } else if self.target.title == "DesktopPilot Calc" {
            270
        } else {
            115
        };
        let start = Instant::now();
        let mut prev = self.capture()?;
        loop {
            check(wait.cancel, wait.end)?;
            std::thread::sleep(Duration::from_millis(25));
            let current = self.capture()?;
            if start.elapsed() >= Duration::from_millis(settle + 120)
                || (start.elapsed() >= Duration::from_millis(settle) && prev == current)
            {
                return Ok(Arc::new(current));
            }
            prev = current;
        }
    }
}
