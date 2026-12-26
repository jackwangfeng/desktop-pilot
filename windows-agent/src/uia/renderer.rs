//! A Chromium renderer may be parked under a hidden native host while its
//! accessibility pane is still part of the foreground window. Native ownership
//! alone never admits it. Require a live hit path to the exact pinned root.
use super::*;
use windows::Win32::{
    Foundation::POINT,
    UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetParent, IsWindowVisible},
};

fn class_is(hwnd: HWND, name: &str) -> bool {
    let mut buf = [0u16; 96];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    n > 0 && buf[..n as usize].iter().copied().eq(name.encode_utf16())
}

// Only valid inside a point-to-root walk. Never use as a standalone grant.
pub(super) fn parked(node: &IUIAutomationElement, root: HWND, pid: u32) -> bool {
    unsafe {
        let Ok(h) = node.CurrentNativeWindowHandle() else {
            return false;
        };
        if h.0.is_null()
            || GetForegroundWindow() != root
            || !owns(root, pid)
            || !owns(h, pid)
            || !class_is(h, "Chrome_RenderWidgetHostHWND")
            || !class_is(root, "Chrome_WidgetWin_1")
            || IsWindowVisible(h).as_bool()
            || node.CurrentProcessId().ok() != Some(pid as i32)
            || node.CurrentControlType().ok() != Some(UIA_PaneControlTypeId)
            || !node.CurrentIsPassword().is_ok_and(|v| !v.as_bool())
        {
            return false;
        }
        GetParent(h).is_ok_and(|host| {
            owns(host, pid)
                && !IsWindowVisible(host).as_bool()
                && class_is(host, "Chrome_WidgetWin_0")
        })
    }
}

impl Tree {
    pub(super) fn renderer_hit(&self, node: &IUIAutomationElement, root: HWND, pid: u32) -> bool {
        if !parked(node, root, pid) {
            return false;
        }
        unsafe {
            let Ok(rect) = node.CurrentBoundingRectangle() else {
                return false;
            };
            if rect.left >= rect.right || rect.top >= rect.bottom {
                return false;
            }
            let pt = POINT {
                x: rect.left.midpoint(rect.right),
                y: rect.top.midpoint(rect.bottom),
            };
            settled(|| {
                self.hit_path(root, pid, pt).is_ok_and(|(path, _)| {
                    path.iter()
                        .any(|e| self.uia.CompareElements(e, node).is_ok_and(|v| v.as_bool()))
                })
            })
        }
    }
}

// Retry reads only. Switching windows or a late renderer response can leave
// the first hit pointing at the previous surface.
pub(super) fn settled(mut check: impl FnMut() -> bool) -> bool {
    let mut previous = false;
    for delay in [8, 12, 16, 24] {
        std::thread::sleep(std::time::Duration::from_millis(delay));
        let current = check();
        if previous && current {
            return true;
        }
        previous = current;
    }
    false
}

#[test]
fn require_consecutive_hits() {
    let mut alternating = [true, false, true, false].into_iter();
    assert!(!settled(|| alternating.next().unwrap()));
    let mut late = [false, false, true, true].into_iter();
    assert!(settled(|| late.next().unwrap()));
}
