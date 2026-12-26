//! Bind a real Invoke provider to one unambiguous public caption.
//! Structural IDs are compared again before dispatch, including icon-only changes.
use super::*;

fn invokes<const CACHED: bool>(node: &IUIAutomationElement) -> Result<bool> {
    unsafe {
        let value = if CACHED {
            node.GetCachedPropertyValue(UIA_IsInvokePatternAvailablePropertyId)
        } else {
            node.GetCurrentPropertyValue(UIA_IsInvokePatternAvailablePropertyId)
        }
        .map_err(|_| STALE)?;
        bool::try_from(&value).map_err(|_| STALE)
    }
}

pub(super) fn candidate(node: &IUIAutomationElement) -> bool {
    invokes::<true>(node) == Ok(true)
}

impl Tree {
    // A failed enhancement leaves the original node read-only. No action is
    // inferred from a rectangle, a label, keyboard focus or a CSS class.
    pub(super) fn composite<const CACHED: bool>(
        &self,
        node: &IUIAutomationElement,
        root: HWND,
        pid: u32,
        row: &mut Value,
    ) -> Option<Action> {
        if row["role"] != "group"
            || row["enabled"] != true
            || row["visible"] != true
            || row["depth"] == 0
            || row["rect"][2].as_i64()? <= 0
            || row["rect"][3].as_i64()? <= 0
            || !invokes::<CACHED>(node).ok()?
        {
            return None;
        }
        unsafe {
            let pattern = node
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                .ok()?;
            let mut binding = Vec::new();
            let mut stack = vec![(node.clone(), 0usize, 0usize)];
            let mut caption = None;
            while let Some((parent, depth, parent_index)) = stack.pop() {
                let mut next = optional(self.walker.GetFirstChildElement(&parent)).ok()?;
                while let Some(child) = next {
                    if depth >= 4
                        || binding.len() >= 8
                        || !allowed::<false>(&child, root, pid)
                        || child.CurrentIsOffscreen().ok()?.as_bool()
                        || !child.CurrentIsEnabled().ok()?.as_bool()
                        || child.CurrentIsKeyboardFocusable().ok()?.as_bool()
                        || invokes::<false>(&child).ok()?
                    {
                        return None;
                    }
                    let kind = child.CurrentControlType().ok()?;
                    let id = id_of(&child, root, pid).ok()?;
                    binding.push((parent_index, kind.0, id.clone()));
                    next = optional(self.walker.GetNextSiblingElement(&child)).ok()?;
                    if kind == UIA_GroupControlTypeId && child.CurrentName().ok()?.is_empty() {
                        stack.push((child, depth + 1, binding.len()));
                        continue;
                    }
                    if (kind != UIA_TextControlTypeId && kind != UIA_ImageControlTypeId)
                        || optional(self.walker.GetFirstChildElement(&child))
                            .ok()?
                            .is_some()
                    {
                        return None;
                    }
                    let name = child.CurrentName().ok()?.to_string();
                    if kind == UIA_ImageControlTypeId && name.is_empty() {
                        continue;
                    }
                    if caption.is_some() || name.trim().is_empty() || name.chars().count() > 256 {
                        return None;
                    }
                    caption = Some((id, name));
                }
            }
            let own = row["name"].as_str()?;
            if let Some((id, name)) = caption {
                if !own.is_empty() && own != name {
                    return None;
                }
                row["name"] = json!(name);
                row["caption_id"] = json!(id);
            } else if own.trim().is_empty() || binding.is_empty() {
                return None;
            }
            row["caption_path"] = json!(binding);
            row["role"] = json!("push-button");
            row["actions"] = json!(["invoke"]);
            Some(Action::Press(pattern))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};

    fn front() -> (HWND, u32, [i32; 4]) {
        let xid = std::env::var("DP_TEST_XID")
            .unwrap()
            .parse::<u32>()
            .unwrap();
        let root = HWND(xid as usize as *mut _);
        let mut r = Default::default();
        let mut pid = 0;
        unsafe {
            assert_eq!(GetForegroundWindow(), root);
            GetWindowThreadProcessId(root, Some(&mut pid));
            GetWindowRect(root, &mut r).unwrap();
        }
        (root, pid, [r.left, r.top, r.right, r.bottom])
    }
    fn validate(rows: &[Value], names: &str) {
        for name in names.split('|') {
            let matches = rows
                .iter()
                .filter(|r| r["name"] == name)
                .collect::<Vec<_>>();
            assert_eq!(matches.len(), 1, "caption {name}");
            assert_eq!(matches[0]["actions"], json!(["invoke"]), "caption {name}");
        }
    }

    #[test]
    #[ignore = "requires a foreground browser and DP_TEST_XID, DP_TEST_CAPTIONS"]
    fn foreground_web_controls() {
        let (root, pid, viewport) = front();
        let mut tree = Tree::new().unwrap();
        let mut cursor = None;
        let mut offset = 0;
        let mut rows = Vec::new();
        let mut ids = std::collections::HashSet::new();
        loop {
            let start = std::time::Instant::now();
            let (page, partial) = tree
                .web_page(root, pid, viewport, offset, &mut cursor)
                .unwrap();
            let next = cursor.as_ref().unwrap().next();
            println!(
                "offset={offset} rows={} partial={partial} next={next:?} elapsed={:?}",
                page.len(),
                start.elapsed()
            );
            for row in page {
                assert!(ids.insert(row["id"].clone().to_string()));
                rows.push(row);
            }
            let Some(n) = next else {
                break;
            };
            assert!(partial && n > offset);
            offset = n;
        }
        let partial = offset != 0;
        println!(
            "controls={} partial={partial} editable={}",
            rows.len(),
            rows.iter()
                .filter(|r| r["actions"] == json!(["set_text"]))
                .count()
        );
        validate(&rows, &std::env::var("DP_TEST_CAPTIONS").unwrap());
    }

    #[test]
    #[ignore = "open tests/remote/control-pages.html and set DP_TEST_XID"]
    fn control_pages_fixture() {
        let (root, pid, viewport) = front();
        let info = crate::window::info(root.0 as usize as u32).unwrap();
        assert!(
            info["title"]
                .as_str()
                .unwrap()
                .starts_with("DP control pages fixture")
        );
        let mut tree = Tree::new().unwrap();
        let mut cursor = None;
        let mut start = 0;
        let mut names = std::collections::HashSet::new();
        let mut pages = 0;
        loop {
            let (rows, partial) = tree
                .web_page(root, pid, viewport, start, &mut cursor)
                .unwrap();
            pages += 1;
            let next = cursor.as_ref().unwrap().next();
            println!(
                "page={pages} offset={start} count={} next={next:?}",
                rows.len()
            );
            assert!(partial);
            assert!(!rows.is_empty());
            for r in &rows {
                assert!(names.insert(r["name"].as_str().unwrap().to_owned()));
            }
            if let Some(n) = next {
                assert!(n > start);
                start = n;
            } else {
                assert!(pages > 1);
                assert_eq!(names.len(), 80);
                for i in 0..80 {
                    assert!(names.contains(&format!("Item {i}")));
                }
                let (fresh, _) = tree
                    .web_page(root, pid, viewport, start, &mut cursor)
                    .unwrap();
                assert_eq!(rows, fresh);
                let mut changed = viewport;
                changed[2] -= 1;
                assert_eq!(
                    tree.web_page(root, pid, changed, start, &mut cursor),
                    Err(STALE)
                );
                break;
            }
        }
    }

    #[test]
    #[ignore = "open tests/remote/composite-controls.html in foreground and set DP_TEST_XID"]
    fn composite_fixture() {
        let (root, pid, viewport) = front();
        let info = crate::window::info(root.0 as usize as u32).unwrap();
        assert!(
            info["title"]
                .as_str()
                .unwrap()
                .starts_with("DP composite controls fixture")
        );
        let mut tree = Tree::new().unwrap();
        let window = tree.snapshot(root.0 as isize, pid).unwrap();
        let (web, _) = tree.web_table(root, pid, viewport).unwrap();
        for rows in [&window, &web] {
            println!("checking {} controls", rows.len());
            validate(rows, "Review|Expand|Open icon");
            assert!(
                rows.iter()
                    .any(|r| r["name"] == "Quantity" && r["actions"] == json!(["set_text"]))
            );
            for n in [
                "First",
                "Second",
                "Outer",
                "Static",
                "With field",
                "Disabled",
            ] {
                assert!(
                    !rows
                        .iter()
                        .any(|r| r["name"] == n && r["actions"] == json!(["invoke"])),
                    "{n}"
                );
            }
        }
        // An invokable container with multiple children is not one button.
        // Its visible static labels still provide independent reading context.
        for name in ["First", "Second", "Static"] {
            assert!(
                web.iter().any(|r| r["name"] == name
                    && r["role"] == "label"
                    && r["actions"] == json!([])),
                "missing label {name}"
            );
        }
        // The new bound child must invalidate a previously exported action,
        // even when the provider reuses the parent ID.
        let button = web.iter().find(|r| r["name"] == "Review").unwrap();
        let event = json!({"id":button["id"],"op":"invoke"});
        tree.web_action(&event, || Ok(())).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(tree.web_action(&event, || Ok(())).is_err());
        let (after, _) = tree.web_table(root, pid, viewport).unwrap();
        validate(&after, "Approved");
    }
}
