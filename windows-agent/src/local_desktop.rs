//! Local, single-monitor pointer control. This host has no network endpoint.
use crate::{input::Input, screen};
use serde_json::Value;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};

type Result<T> = std::result::Result<T, &'static str>;

pub struct LocalDesktop {
    display: screen::Display,
    capture: screen::Capture,
    input: Input,
    writable: bool,
    last: Option<(usize, usize, Vec<u8>)>,
}

impl LocalDesktop {
    pub fn list() -> Result<Vec<Value>> {
        screen::options()
    }

    pub fn open(key: Option<u64>, writable: bool) -> Result<Self> {
        Ok(Self {
            display: screen::select(key)?,
            capture: screen::Capture::default(),
            input: Input::default(),
            writable,
            last: None,
        })
    }

    pub fn observe(&mut self) -> Result<(usize, usize, &[u8])> {
        self.last = None;
        let (w, h, rgb, _, _) = self
            .capture
            .capture(self.display, true, Some(2160), false)?;
        if self.writable {
            self.last = Some((w, h, rgb.to_vec()));
        }
        Ok((w, h, rgb))
    }

    pub fn pointer(&mut self, event: &Value) -> Result<()> {
        if !self.writable {
            return Err("read_only");
        }
        let (w, h, old) = self.last.take().ok_or("expired_frame")?;
        let kind = event["kind"].as_str().ok_or("invalid_action")?;
        if !matches!(kind, "click" | "scroll" | "drag" | "move") {
            return Err("invalid_action");
        }
        self.display.verify()?;
        if kind != "move" {
            let (width, height, now, _, _) =
                self.capture
                    .capture(self.display, true, Some(2160), false)?;
            if (width, height) != (w, h) {
                return Err("display_changed");
            }
            let check = |x: &str, y: &str| -> Result<()> {
                let x = event[x]
                    .as_u64()
                    .filter(|v| *v < w as u64)
                    .ok_or("out_of_bounds")? as usize;
                let y = event[y]
                    .as_u64()
                    .filter(|v| *v < h as u64)
                    .ok_or("out_of_bounds")? as usize;
                for row in y.saturating_sub(12)..(y + 13).min(h) {
                    let r = (row * w + x.saturating_sub(12)) * 3..(row * w + (x + 13).min(w)) * 3;
                    if old[r.clone()] != now[r] {
                        return Err("stale_image");
                    }
                }
                Ok(())
            };
            check("x", "y")?;
            if kind == "drag" {
                check("toX", "toY")?;
            }
        }
        self.display.verify()?;
        // SAFETY: only query the current Escape key state.
        if unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0 {
            return Err("stopped");
        }
        self.input.apply(event, (w, h), self.display)
    }
}
