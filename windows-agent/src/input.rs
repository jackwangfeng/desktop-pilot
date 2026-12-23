//! Input for an explicitly authorized single-display session. One owner per connection.
use crate::screen::Display;
use serde_json::Value;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

type Point = (i32, i32);
type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_action";
const IDLE: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct Input {
    drag: Option<(Point, Instant)>,
    pending: Vec<INPUT>,
}

fn mouse((dx, dy): Point, flags: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                dwFlags: flags,
                mouseData: data as u32,
                ..Default::default()
            },
        },
    }
}

fn movement(point: Point) -> INPUT {
    mouse(
        point,
        MOUSEEVENTF_ABSOLUTE
            | MOUSEEVENTF_VIRTUALDESK
            | MOUSEEVENTF_MOVE
            | MOUSEEVENTF_MOVE_NOCOALESCE,
        0,
    )
}

fn keyboard(key: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn axis(n: &Value, source: usize, screen: i32, offset: i32, span: i32) -> Result<i32> {
    if !(1..=3840).contains(&source)
        || !(1..=65536).contains(&span)
        || !(1..=span).contains(&screen)
        || !(0..=span - screen).contains(&offset)
    {
        return Err(INVALID);
    }
    let pos = n.as_u64().filter(|&x| x < source as u64).ok_or(INVALID)?;
    // The center of each source pixel maps to a physical pixel, then the
    // center of that pixel's SendInput interval on the virtual desktop.
    let pixel = offset as u64 + (2 * pos + 1) * screen as u64 / (2 * source as u64);
    Ok((((2 * pixel + 1) * 32768) / (span as u64)) as i32)
}

// All transitions are built before SendInput. Each pair stores the position
// of its down and up, so a partial SendInput only releases inserted downs.
#[derive(Default)]
struct Batch {
    events: Vec<INPUT>,
    pairs: Vec<(usize, usize)>,
}

impl Batch {
    fn pair(&mut self, down: INPUT, steps: impl IntoIterator<Item = INPUT>, up: INPUT) {
        let start = self.events.len();
        self.events.push(down);
        self.events.extend(steps);
        self.pairs.push((start, self.events.len()));
        self.events.push(up);
    }

    fn key(&mut self, key: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) {
        self.pair(
            keyboard(key, scan, flags),
            [],
            keyboard(key, scan, flags | KEYEVENTF_KEYUP),
        );
    }

    fn shortcut(&mut self, key: &str) -> Result<()> {
        let (modifier, key) = match key {
            "tab" => (VK_MENU, VK_TAB),
            "space" => (VK_CONTROL, VK_SPACE),
            "a" | "c" | "v" | "x" | "z" | "s" | "f" | "w" | "t" | "l" => (
                VK_CONTROL,
                VIRTUAL_KEY(key.as_bytes()[0].to_ascii_uppercase() as u16),
            ),
            _ => return Err(INVALID),
        };
        let start = self.events.len();
        self.events
            .push(keyboard(modifier, 0, KEYBD_EVENT_FLAGS(0)));
        self.key(key, 0, KEYBD_EVENT_FLAGS(0));
        self.pairs.push((start, self.events.len()));
        self.events.push(keyboard(modifier, 0, KEYEVENTF_KEYUP));
        Ok(())
    }

    fn navigation(&mut self, key: &str) -> Result<()> {
        let (vk, extended) = match key {
            "enter" => (VK_RETURN, false),
            "backspace" => (VK_BACK, false),
            "delete" => (VK_DELETE, true),
            "tab" => (VK_TAB, false),
            "left" => (VK_LEFT, true),
            "right" => (VK_RIGHT, true),
            "up" => (VK_UP, true),
            "down" => (VK_DOWN, true),
            "escape" => (VK_ESCAPE, false),
            _ => return Err(INVALID),
        };
        self.key(
            vk,
            0,
            if extended {
                KEYEVENTF_EXTENDEDKEY
            } else {
                KEYBD_EVENT_FLAGS(0)
            },
        );
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<()> {
        if text.is_empty()
            || text.len() > 32
            || text.chars().any(|c| {
                c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
        {
            return Err(INVALID);
        }
        for unit in text.encode_utf16() {
            self.key(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE);
        }
        Ok(())
    }

    fn recovery(&self, inserted: usize) -> Vec<INPUT> {
        self.pairs
            .iter()
            .filter(|&&(down, up)| down < inserted && inserted <= up)
            .map(|&(_, up)| self.events[up])
            .collect()
    }
}

fn send(events: &[INPUT]) -> usize {
    if events.is_empty() {
        return 0;
    }
    // SAFETY: each INPUT union was populated for the corresponding type and
    // the slice stays alive for this synchronous user32 call.
    unsafe { SendInput(events, size_of::<INPUT>() as i32) as usize }
}

impl Input {
    pub fn release(&mut self) {
        if self.drag.take().is_some() {
            self.pending.push(mouse((0, 0), MOUSEEVENTF_LEFTUP, 0));
        }
        let sent = send(&self.pending);
        self.pending.drain(..sent);
    }

    pub fn tick(&mut self) {
        if !self.pending.is_empty() || self.drag.is_some_and(|(_, at)| at.elapsed() >= IDLE) {
            self.release();
        }
    }

    pub fn apply(&mut self, event: &Value, source: (usize, usize), screen: Display) -> Result<()> {
        self.tick();
        let result = self.dispatch(event, source, screen);
        if result.is_err() {
            self.release();
        }
        result
    }

    fn dispatch(&mut self, e: &Value, source: (usize, usize), screen: Display) -> Result<()> {
        let n = e.as_object().ok_or(INVALID)?.len();
        let kind = e["kind"].as_str().ok_or(INVALID)?;
        if !matches!(kind, "down" | "dragMove" | "up") {
            self.release();
        }
        if !self.pending.is_empty() {
            return Err("input_blocked");
        }
        if source.0 == 0
            || source.1 == 0
            || source.0 > 3840
            || source.1 > 2160
            || screen.size.0 <= 0
            || screen.size.1 <= 0
        {
            return Err(INVALID);
        }
        let point = |x: &str, y: &str| -> Result<Point> {
            Ok((
                axis(
                    &e[x],
                    source.0,
                    screen.size.0,
                    screen.origin.0 - screen.virtual_origin.0,
                    screen.span.0,
                )?,
                axis(
                    &e[y],
                    source.1,
                    screen.size.1,
                    screen.origin.1 - screen.virtual_origin.1,
                    screen.span.1,
                )?,
            ))
        };
        let mut batch = Batch::default();
        let mut next_drag = None;
        match kind {
            "down" | "dragMove" | "up" if n == 3 => {
                let p = point("x", "y")?;
                if self.drag.is_none() {
                    if kind == "up" {
                        return Ok(());
                    }
                    if kind == "dragMove" {
                        return Err(INVALID);
                    }
                    batch.events.push(movement(p));
                    batch.events.push(mouse((0, 0), MOUSEEVENTF_LEFTDOWN, 0));
                } else if self.drag.map(|(old, _)| old) != Some(p) {
                    batch.events.push(movement(p));
                }
                if kind == "up" {
                    batch.events.push(mouse((0, 0), MOUSEEVENTF_LEFTUP, 0));
                } else {
                    next_drag = Some(p);
                }
            }
            "move" if n == 3 => batch.events.push(movement(point("x", "y")?)),
            "drag" if n == 5 => {
                let p = point("x", "y")?;
                let q = point("toX", "toY")?;
                batch.events.push(movement(p));
                let steps = (1..=12).map(|i| {
                    let ease = i * i * (36 - 2 * i);
                    let lerp = |a: i32, b: i32| a + (b - a) * ease / 1728;
                    movement((lerp(p.0, q.0), lerp(p.1, q.1)))
                });
                batch.pair(
                    mouse((0, 0), MOUSEEVENTF_LEFTDOWN, 0),
                    steps,
                    mouse((0, 0), MOUSEEVENTF_LEFTUP, 0),
                );
            }
            "second" | "click" => {
                // Windows recognizes double clicks by time and location. A
                // "second" follows the first click already issued by the client.
                let (down, up, count) = if kind == "second" && n == 3 {
                    (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 1)
                } else if kind == "click" && n == 5 {
                    let count = e["count"]
                        .as_u64()
                        .filter(|k| (1..=2).contains(k))
                        .ok_or(INVALID)?;
                    match e["button"].as_str() {
                        Some("left") => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, count),
                        Some("right") => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, count),
                        _ => return Err(INVALID),
                    }
                } else {
                    return Err(INVALID);
                };
                batch.events.push(movement(point("x", "y")?));
                for _ in 0..count {
                    batch.pair(mouse((0, 0), down, 0), [], mouse((0, 0), up, 0));
                }
            }
            "scroll" if n == 4 => {
                let dy = e["dy"]
                    .as_i64()
                    .filter(|&d| d != 0 && (-600..=600).contains(&d))
                    .ok_or(INVALID)?;
                batch.events.push(movement(point("x", "y")?));
                batch
                    .events
                    .push(mouse((0, 0), MOUSEEVENTF_WHEEL, -(dy as i32)));
            }
            "text" if n == 2 => batch.text(e["text"].as_str().ok_or(INVALID)?)?,
            "key" if n == 2 => batch.navigation(e["key"].as_str().ok_or(INVALID)?)?,
            "shortcut" if n == 2 => batch.shortcut(e["key"].as_str().ok_or(INVALID)?)?,
            _ => return Err(INVALID),
        }
        let inserted = send(&batch.events);
        if inserted != batch.events.len() {
            self.pending = batch.recovery(inserted);
            return Err("input_blocked");
        }
        self.drag = next_drag.map(|p| (p, Instant::now()));
        Ok(())
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn pixel_mapping_and_bounds() {
        assert!(axis(&json!(3839), 3840, 3840, 0, 3840).is_ok());
        assert!(axis(&json!(3840), 3840, 3840, 0, 3840).is_err());
        assert_eq!(
            axis(&json!(0), 1280, 2560, 0, 2560).unwrap() * 2560 / 65536,
            1
        );
        assert_eq!(
            axis(&json!(1279), 1280, 2560, 0, 2560).unwrap() * 2560 / 65536,
            2559
        );
        for bad in [json!(1280), json!(-1), json!(0.0), json!(true)] {
            assert!(axis(&bad, 1280, 2560, 0, 2560).is_err());
        }
    }
    #[test]
    fn negative_origin_with_different_dpi() {
        // Left 2560px display starts at -2560. Right 1920px starts at zero.
        let pixel = |v: i32| v * 4480 / 65536 - 2560;
        assert_eq!(pixel(axis(&json!(0), 1280, 2560, 0, 4480).unwrap()), -2559);
        assert_eq!(pixel(axis(&json!(1279), 1280, 2560, 0, 4480).unwrap()), -1);
        assert_eq!(pixel(axis(&json!(0), 1920, 1920, 2560, 4480).unwrap()), 0);
        assert_eq!(
            pixel(axis(&json!(1919), 1920, 1920, 2560, 4480).unwrap()),
            1919
        );
        assert!(axis(&json!(0), 1920, 1920, 2561, 4480).is_err());
    }
    #[test]
    fn interrupted_modifier_and_utf16() {
        let mut b = Batch::default();
        b.shortcut("tab").unwrap();
        assert_eq!(
            (0..=4).map(|i| b.recovery(i).len()).collect::<Vec<_>>(),
            [0, 1, 2, 1, 0]
        );
        assert!(b.shortcut("q").is_err());
        let mut text = Batch::default();
        text.text("🔥").unwrap();
        assert_eq!(text.events.len(), 4);
        assert!(text.text("line\n").is_err());
    }
}
