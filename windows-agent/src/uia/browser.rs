//! Resolve foreground web controls and individual OCR points. Never expose
//! the field value in a tree, event receipt or diagnostic.
use super::*;
use windows::Win32::{
    Foundation::POINT,
    UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, WindowFromPoint},
};

impl Tree {
    fn web_edit(&self, root: HWND, pt: POINT) -> Result<IUIAutomationElement> {
        unsafe {
            let mut pid = 0;
            if GetWindowThreadProcessId(root, Some(&mut pid)) == 0 || pid == 0 {
                return Err(STALE);
            }
            // Apply the same ownership, password and ancestor checks to OCR
            // points and control IDs. Never search outside the nearest document.
            for node in self.web_path(root, pid, pt)? {
                let ty = node.CurrentControlType().map_err(|_| STALE)?;
                if ty == UIA_DocumentControlTypeId {
                    break;
                }
                if ty == UIA_EditControlTypeId
                    || ty == UIA_SpinnerControlTypeId
                    || ty == UIA_ComboBoxControlTypeId
                {
                    let r = node.CurrentBoundingRectangle().map_err(|_| STALE)?;
                    if !(r.left..r.right).contains(&pt.x)
                        || !(r.top..r.bottom).contains(&pt.y)
                        || node.CurrentIsOffscreen().map_err(|_| STALE)?.as_bool()
                        || node.CurrentIsPassword().map_err(|_| STALE)?.as_bool()
                        || !node.CurrentIsEnabled().map_err(|_| STALE)?.as_bool()
                        || !node
                            .CurrentIsKeyboardFocusable()
                            .map_err(|_| STALE)?
                            .as_bool()
                    {
                        return Err("field_not_editable");
                    }
                    return Ok(node);
                }
            }
        }
        Err("field_not_found")
    }

    pub(crate) fn fill_web_edit(
        &self,
        root: HWND,
        pt: POINT,
        value: &str,
        expected_node: Option<&IUIAutomationElement>,
        guard: impl Fn() -> Result<()>,
    ) -> Result<()> {
        let start = std::time::Instant::now();
        let node = loop {
            guard()?;
            match self.web_edit(root, pt) {
                Err("field_not_found") if start.elapsed().as_millis() < 600 => {
                    std::thread::sleep(std::time::Duration::from_millis(80))
                }
                other => break other?,
            }
        };
        unsafe {
            if let Some(expected) = expected_node
                && !self
                    .uia
                    .CompareElements(expected, &node)
                    .is_ok_and(|v| v.as_bool())
            {
                return Err(STALE);
            }
            let pattern = node
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .map_err(|_| "field_not_editable")?;
            let empty = || {
                if pattern.CurrentIsReadOnly().map_err(|_| STALE)?.as_bool() {
                    return Err("field_not_editable");
                }
                if !pattern.CurrentValue().map_err(|_| STALE)?.is_empty() {
                    return Err("field_not_empty");
                }
                Ok(())
            };
            let same = || {
                guard()?;
                let fresh = self.web_edit(root, pt)?;
                if !self
                    .uia
                    .CompareElements(&node, &fresh)
                    .map_err(|_| STALE)?
                    .as_bool()
                {
                    return Err(STALE);
                }
                Ok(())
            };
            same()?;
            empty()?;
            node.SetFocus().map_err(|_| "focus_denied")?;
            std::thread::sleep(std::time::Duration::from_millis(80));
            same()?;
            empty()?;
            let focused = self.uia.GetFocusedElement().map_err(|_| "focus_denied")?;
            if !self
                .uia
                .CompareElements(&node, &focused)
                .map_err(|_| STALE)?
                .as_bool()
                || !node.CurrentHasKeyboardFocus().map_err(|_| STALE)?.as_bool()
            {
                return Err("focus_denied");
            }
            guard()?;
            let expected = BSTR::from(value);
            // After this boundary no failure can be treated as safe to replay.
            pattern.SetValue(&expected).map_err(|_| "outcome_unknown")?;
            for _ in 0..2 {
                std::thread::sleep(std::time::Duration::from_millis(120));
                same().map_err(|_| "outcome_unknown")?;
                if pattern.CurrentValue().map_err(|_| "outcome_unknown")? != expected {
                    return Err("outcome_unknown");
                }
            }
        }
        Ok(())
    }
}

// Foreground web controls are a separate, one-frame capability. Never include
// browser chrome, another tab, editable descendants or a password subtree.
impl Tree {
    fn web_path(&self, root: HWND, pid: u32, pt: POINT) -> Result<Vec<IUIAutomationElement>> {
        let (mut path, document) = self.hit_path(root, pid, pt)?;
        path.truncate(document + 1);
        Ok(path)
    }

    pub(super) fn hit_path(
        &self,
        root: HWND,
        pid: u32,
        pt: POINT,
    ) -> Result<(Vec<IUIAutomationElement>, usize)> {
        unsafe {
            if GetAncestor(WindowFromPoint(pt), GA_ROOT) != root || !owns(root, pid) {
                return Err(STALE);
            }
            let mut node = self
                .uia
                .ElementFromPointBuildCache(pt, &self.cache)
                .map_err(|_| STALE)?;
            let mut path = Vec::new();
            let mut document = None;
            for _ in 0..64 {
                if !allowed::<true>(&node, root, pid) && !renderer::parked(&node, root, pid) {
                    return Err(STALE);
                }
                if node.CachedControlType().map_err(|_| STALE)? == UIA_DocumentControlTypeId {
                    document = Some(path.len());
                }
                path.push(node.clone());
                if node.CachedNativeWindowHandle().map_err(|_| STALE)? == root {
                    let pinned = self.uia.ElementFromHandle(root).map_err(|_| STALE)?;
                    if !self
                        .uia
                        .CompareElements(&pinned, &node)
                        .is_ok_and(|v| v.as_bool())
                    {
                        return Err(STALE);
                    }
                    return Ok((path, document.ok_or(STALE)?));
                }
                node = self
                    .walker
                    .GetParentElementBuildCache(&node, &self.cache)
                    .map_err(|_| STALE)?;
            }
        }
        Err(STALE)
    }

    // Match the hit and both document identities in the same live path.
    // A control inside a frame cannot be retargeted to the parent page.
    fn web_hit(
        &self,
        root: HWND,
        pid: u32,
        node: &IUIAutomationElement,
        outer: &str,
        inner: Option<&str>,
        pt: POINT,
    ) -> bool {
        // Chromium can return a geometric hit while its renderer checks
        // the actual stacking order. Even an apparent match must settle.
        // Never dispatch on the first result, including during revalidation.
        if unsafe { self.uia.ElementFromPoint(pt) }.is_err() {
            return false;
        }
        renderer::settled(|| self.matches_hit(root, pid, node, outer, inner, pt))
    }

    fn matches_hit(
        &self,
        root: HWND,
        pid: u32,
        node: &IUIAutomationElement,
        outer: &str,
        inner: Option<&str>,
        pt: POINT,
    ) -> bool {
        let Ok(mut path) = self.web_path(root, pid, pt) else {
            return false;
        };
        let Some(doc) = path.pop() else { return false };
        if id_of(&doc, root, pid).as_deref() != Ok(outer) {
            return false;
        }
        let mut matched = false;
        for element in path {
            let Ok(kind) = (unsafe { element.CachedControlType() }) else {
                return false;
            };
            if kind == UIA_DocumentControlTypeId {
                if matched {
                    return inner.is_some_and(|id| id_of(&element, root, pid).as_deref() == Ok(id));
                }
                return false;
            }
            if !matched {
                matched =
                    unsafe { self.uia.CompareElements(&element, node) }.is_ok_and(|v| v.as_bool());
            }
        }
        matched && inner.is_none()
    }

    fn web_document(
        &self,
        root: HWND,
        pid: u32,
        [l, t, r, b]: [i32; 4],
    ) -> Result<IUIAutomationElement> {
        [(2, 2), (1, 1), (3, 3), (1, 3), (3, 1)]
            .into_iter()
            .find_map(|(x, y)| {
                self.web_path(
                    root,
                    pid,
                    POINT {
                        x: l + (r - l) * x / 4,
                        y: t + (b - t) * y / 4,
                    },
                )
                .ok()?
                .pop()
            })
            .ok_or("document_missing")
    }
    fn same_document(&self, root: HWND, pid: u32, viewport: [i32; 4], id: &str) -> bool {
        self.web_document(root, pid, viewport)
            .and_then(|doc| id_of(&doc, root, pid))
            .as_deref()
            == Ok(id)
    }

    // For discovery, the cached traversal already proves the node is in
    // the selected document. Walk only from the live hit to that node.
    // Dispatch still requires both full document-to-window paths.
    fn visible_hit(&self, root: HWND, pid: u32, node: &IUIAutomationElement, pt: POINT) -> bool {
        unsafe {
            let check = || -> Option<bool> {
                if GetAncestor(WindowFromPoint(pt), GA_ROOT) != root {
                    return None;
                }
                let mut hit = self.uia.ElementFromPointBuildCache(pt, &self.cache).ok()?;
                for _ in 0..=8 {
                    if !allowed::<true>(&hit, root, pid) {
                        return None;
                    }
                    if self.uia.CompareElements(node, &hit).ok()?.as_bool() {
                        return Some(true);
                    }
                    if hit.CachedControlType().ok()? == UIA_DocumentControlTypeId
                        || !hit.CachedNativeWindowHandle().ok()?.0.is_null()
                    {
                        return None;
                    }
                    hit = self
                        .walker
                        .GetParentElementBuildCache(&hit, &self.cache)
                        .ok()?;
                }
                None
            };
            check() == Some(true)
        }
    }

    #[cfg(test)]
    pub(super) fn web_table(
        &mut self,
        root: HWND,
        pid: u32,
        viewport: [i32; 4],
    ) -> Result<(Vec<Value>, bool)> {
        self.web_page(root, pid, viewport, 0, &mut None)
    }

    #[allow(non_upper_case_globals)]
    pub(crate) fn web_page(
        &mut self,
        root: HWND,
        pid: u32,
        viewport: [i32; 4],
        offset: usize,
        cursor: &mut Option<WebCursor>,
    ) -> Result<(Vec<Value>, bool)> {
        let previous = cursor.take();
        let [l, t, r, b] = viewport;
        let start = std::time::Instant::now();
        self.items.clear();
        self.target = Some((root, pid));
        let doc = self.web_document(root, pid, viewport)?;
        let doc_id = id_of(&doc, root, pid)?;
        let mut candidates = Vec::new();
        let mut partial = false;
        let mut rows = Vec::new();
        let mut seen = 0;
        unsafe {
            // Cache only structural metadata. Names and patterns are queried
            // after checking ownership, visibility, protection and geometry.
            let cache = self.cache.Clone().map_err(|_| STALE)?;
            cache.SetTreeScope(TreeScope_Subtree).map_err(|_| STALE)?;
            let tree = doc.BuildUpdatedCache(&cache).map_err(|_| STALE)?;
            let mut prominent_links = 0;
            let mut pending = vec![(tree, 0usize, None::<std::rc::Rc<str>>, false)];
            while let Some((node, depth, mut frame, caption)) = pending.pop() {
                seen += 1;
                if depth > 64 {
                    partial = true;
                    continue;
                }
                if !allowed::<true>(&node, root, pid) {
                    continue;
                }
                let kind = node.CachedControlType().map_err(|_| STALE)?;
                if depth > 0 && kind == UIA_DocumentControlTypeId {
                    frame = Some(id_of(&node, root, pid)?.into());
                }
                let edit = kind == UIA_EditControlTypeId || kind == UIA_SpinnerControlTypeId;
                let children = if edit || kind == UIA_ComboBoxControlTypeId {
                    None
                } else {
                    match node.GetCachedChildren() {
                        Ok(children) => Some(children),
                        Err(err) if err.code().is_ok() => None,
                        Err(_) => return Err(STALE),
                    }
                };
                // Public static labels provide context for neighbouring actions.
                // Do not re-emit captions inside interactive controls as extra targets.
                let in_control = caption
                    || matches!(
                        kind,
                        UIA_ButtonControlTypeId
                            | UIA_HyperlinkControlTypeId
                            | UIA_CheckBoxControlTypeId
                            | UIA_RadioButtonControlTypeId
                            | UIA_TabItemControlTypeId
                            | UIA_MenuItemControlTypeId
                    );
                let mut plausible_group = false;
                if let Some(children) = children {
                    let count = children.Length().map_err(|_| STALE)?;
                    if count < 0 {
                        return Err(STALE);
                    }
                    plausible_group = kind == UIA_GroupControlTypeId && (1..=8).contains(&count);
                    let remaining = 16384usize.saturating_sub(seen + pending.len());
                    partial |= count as usize > remaining;
                    for i in (0..count.min(remaining as i32)).rev() {
                        let child = children.GetElement(i).map_err(|_| STALE)?;
                        if plausible_group {
                            plausible_group = matches!(
                                child.CachedControlType().ok(),
                                Some(
                                    UIA_GroupControlTypeId
                                        | UIA_ImageControlTypeId
                                        | UIA_TextControlTypeId
                                )
                            ) && !composite::candidate(&child);
                        }
                        pending.push((child, depth + 1, frame.clone(), in_control));
                    }
                }
                if kind == UIA_GroupControlTypeId
                    && (!plausible_group || !composite::candidate(&node))
                {
                    continue;
                }
                if caption && kind == UIA_TextControlTypeId {
                    continue;
                }
                if !matches!(
                    kind,
                    UIA_TextControlTypeId
                        | UIA_EditControlTypeId
                        | UIA_SpinnerControlTypeId
                        | UIA_GroupControlTypeId
                        | UIA_ButtonControlTypeId
                        | UIA_HyperlinkControlTypeId
                        | UIA_CheckBoxControlTypeId
                        | UIA_RadioButtonControlTypeId
                        | UIA_ComboBoxControlTypeId
                        | UIA_MenuItemControlTypeId
                        | UIA_TabItemControlTypeId
                        | UIA_ListItemControlTypeId
                ) || !node.CachedIsOffscreen().is_ok_and(|v| !v.as_bool())
                {
                    continue;
                }
                let Ok(rect) = node.CachedBoundingRectangle() else {
                    continue;
                };
                if rect.left < l
                    || rect.top < t
                    || rect.right > r
                    || rect.bottom > b
                    || rect.left >= rect.right
                    || rect.top >= rect.bottom
                {
                    continue;
                }
                let pt = POINT {
                    x: rect.left.midpoint(rect.right),
                    y: rect.top.midpoint(rect.bottom),
                };
                let rank = match kind {
                    UIA_EditControlTypeId
                    | UIA_SpinnerControlTypeId
                    | UIA_ComboBoxControlTypeId => 0,
                    UIA_ButtonControlTypeId
                    | UIA_GroupControlTypeId
                    | UIA_CheckBoxControlTypeId
                    | UIA_RadioButtonControlTypeId => 1,
                    // Large result links often contain the complete visible card.
                    UIA_HyperlinkControlTypeId
                        if prominent_links < 8
                            && rect.right.saturating_sub(rect.left) >= 96
                            && rect.bottom.saturating_sub(rect.top) >= 64 =>
                    {
                        prominent_links += 1;
                        0
                    }
                    UIA_ListItemControlTypeId => 3,
                    UIA_TextControlTypeId => 4,
                    _ => 2,
                };
                candidates.push(((rank, frame.is_none()), node, frame, pt, rect));
            }
            // Spend live provider calls on form fields before background
            // navigation. Traversal above uses cached, non-content fields only.
            candidates.sort_by_key(|c| c.0);
            // Match runtime IDs as well as geometry. A virtualized list may
            // reuse every rectangle when the browser replaces its rows.
            let shape = candidates
                .iter()
                .map(|(rank, node, frame, _, rect)| {
                    Ok((
                        *rank,
                        id_of(node, root, pid)?,
                        frame.clone(),
                        [rect.left, rect.top, rect.right, rect.bottom],
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            let prior = previous
                .as_ref()
                .filter(|p| p.doc == doc_id && p.viewport == viewport && p.shape == shape);
            if offset > 0
                && !prior
                    .is_some_and(|p| p.start == offset || p.end == offset && p.end < p.shape.len())
            {
                return Err(STALE);
            }
            // Rechecking a previously issued view must not silently add extra
            // rows merely because the provider was faster this time.
            let stop = prior
                .filter(|p| p.start == offset && p.end > offset)
                .map_or(shape.len(), |p| p.end);
            // On very large pages isolate the first batch from provider
            // timing jitter. Empty batches must still reach a visible target.
            let mut end = offset;
            for (_, node, frame, pt, _) in candidates.into_iter().take(stop).skip(offset) {
                if rows.len() == 256
                    || (offset == 0 && shape.len() > 48 && rows.len() >= 16)
                    || start.elapsed().as_millis() > 1950
                {
                    break;
                }
                end += 1;
                // Start Chromium's async hit calculation. Check again after
                // reading metadata so useful work spans the settling interval.
                if self.uia.ElementFromPoint(pt).is_err() {
                    continue;
                }
                let first = self.visible_hit(root, pid, &node, pt);
                let since = std::time::Instant::now();
                let (id, mut row, _) = self.web_row::<true>(&node, pid, root)?;
                if (row["role"] == "list-item" || row["role"] == "group")
                    && row["actions"] == json!([])
                {
                    continue;
                }
                if row["name"].as_str().is_none_or(|v| v.trim().is_empty()) {
                    continue;
                }
                let mut matched = first;
                let mut stable = false;
                for delay in [8, 12, 16] {
                    let wait = std::time::Duration::from_millis(delay);
                    std::thread::sleep(if delay == 8 {
                        wait.saturating_sub(since.elapsed())
                    } else {
                        wait
                    });
                    let hit = self.visible_hit(root, pid, &node, pt);
                    if matched && hit {
                        stable = true;
                        break;
                    }
                    matched = hit;
                }
                if !stable {
                    continue;
                }
                if id != shape[end - 1].1 {
                    return Err(STALE);
                }
                row["document"] = json!(doc_id);
                if let Some(frame) = frame {
                    row["frame_document"] = json!(&*frame);
                }
                if self
                    .items
                    .insert(
                        id,
                        Item {
                            element: node,
                            row: row.clone(),
                        },
                    )
                    .is_some()
                {
                    return Err("ambiguous_control");
                }
                rows.push(row);
            }
            // Many providers expose Invoke on entire layout groups. Suppress
            // only labels actually bound to a composite, never its siblings.
            let captions: std::collections::HashSet<String> = rows
                .iter()
                .filter_map(|r| r["caption_id"].as_str().map(str::to_owned))
                .collect();
            rows.retain(|r| !captions.contains(r["id"].as_str().unwrap_or_default()));
            if end < shape.len() {
                partial = true;
            }
            if !self.same_document(root, pid, viewport, &doc_id) {
                return Err(STALE);
            }
            *cursor = Some(WebCursor {
                doc: doc_id,
                viewport,
                shape,
                start: offset,
                end,
            });
        }
        Ok((rows, partial || offset != 0))
    }

    fn web_row<const CACHED: bool>(
        &self,
        node: &IUIAutomationElement,
        pid: u32,
        root: HWND,
    ) -> Result<(String, Value, Option<Action>)> {
        let (id, mut row, mut action) = describe::<CACHED>(node, pid, root, None, 0, 1, false)?;
        if action.is_none() {
            action = self.composite::<CACHED>(node, root, pid, &mut row);
        }
        // ARIA comboboxes can be editable or selection-only. Only grant a
        // write for a real editable provider. web_action repeats these checks.
        if row["role"] == "combo-box"
            && row["enabled"] == true
            && row["visible"] == true
            && unsafe { node.CurrentIsKeyboardFocusable() }.is_ok_and(|v| v.as_bool())
            && let Ok(value) =
                unsafe { node.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
            && unsafe { value.CurrentIsReadOnly() }.is_ok_and(|v| !v.as_bool())
        {
            action = Some(Action::Edit(value));
            row["actions"] = json!(["set_text"]);
        }
        self.field_label(node, root, pid, &mut row);
        if action.is_none()
            && row["enabled"] == true
            && unsafe { node.CurrentIsOffscreen() }.is_ok_and(|v| !v.as_bool())
        {
            action = unsafe {
                match row["role"].as_str() {
                    Some("menu-item" | "tab-item" | "list-item") => node
                        .GetCurrentPatternAs(UIA_InvokePatternId)
                        .ok()
                        .map(Action::Press)
                        .or_else(|| {
                            node.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                                UIA_SelectionItemPatternId,
                            )
                            .ok()
                            .map(|p| {
                                row["checked"] =
                                    json!(p.CurrentIsSelected().is_ok_and(|v| v.as_bool()));
                                Action::Select(p)
                            })
                        }),
                    Some("combo-box") => node
                        .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                            UIA_ExpandCollapsePatternId,
                        )
                        .ok()
                        .and_then(|p| {
                            let state = p.CurrentExpandCollapseState().ok()?;
                            if state != ExpandCollapseState_Collapsed
                                && state != ExpandCollapseState_Expanded
                            {
                                return None;
                            }
                            let collapsed = state == ExpandCollapseState_Collapsed;
                            row["expanded"] = json!(!collapsed);
                            Some(Action::Expand(p, collapsed))
                        }),
                    _ => None,
                }
            };
            if action.is_some() {
                row["actions"] = json!(["invoke"]);
            }
        }
        Ok((id, row, action))
    }

    fn field_label(&self, node: &IUIAutomationElement, root: HWND, pid: u32, row: &mut Value) {
        if !matches!(
            row["role"].as_str(),
            Some("text" | "spin-button" | "combo-box")
        ) || row["name"].as_str().is_some_and(|n| !n.trim().is_empty())
        {
            return;
        }
        unsafe {
            if let Ok(label) = node.CurrentLabeledBy()
                && allowed::<false>(&label, root, pid)
                && label.CurrentControlType().ok() == Some(UIA_TextControlTypeId)
                && let Ok(name) = label.CurrentName()
            {
                row["name"] = json!(name.to_string().chars().take(256).collect::<String>());
            }
        }
    }

    pub(crate) fn web_action(&self, event: &Value, guard: impl Fn() -> Result<()>) -> Result<()> {
        guard()?;
        let (root, pid) = self.target.ok_or(STALE)?;
        let id = event["id"].as_str().ok_or(STALE)?;
        let item = self.items.get(id).ok_or(STALE)?;
        let node = &item.element;
        let r = unsafe { node.CurrentBoundingRectangle().map_err(|_| STALE)? };
        let pt = POINT {
            x: r.left.midpoint(r.right),
            y: r.top.midpoint(r.bottom),
        };
        let frame = &item.row["frame_document"];
        if !self.web_hit(
            root,
            pid,
            node,
            item.row["document"].as_str().ok_or(STALE)?,
            frame.as_str(),
            pt,
        ) {
            return Err(STALE);
        }
        let (key, mut fresh, action) = self.web_row::<false>(node, pid, root)?;
        fresh["document"] = item.row["document"].clone();
        if !frame.is_null() {
            fresh["frame_document"] = frame.clone();
        }
        if key != id || fresh != item.row {
            return Err(STALE);
        }
        let op = event["op"].as_str().ok_or(STALE)?;
        let action = action.filter(|a| a.op() == op).ok_or(STALE)?;
        guard()?;
        if op == "set_text" {
            let edit = self.web_edit(root, pt)?;
            if !unsafe { self.uia.CompareElements(&edit, node) }.is_ok_and(|v| v.as_bool()) {
                return Err(STALE);
            }
            self.fill_web_edit(
                root,
                pt,
                event["value"].as_str().ok_or("invalid_text")?,
                Some(node),
                guard,
            )
        } else {
            action.run(None)
        }
    }
}

type Shape = ((i32, bool), String, Option<std::rc::Rc<str>>, [i32; 4]);
pub(crate) struct WebCursor {
    doc: String,
    viewport: [i32; 4],
    shape: Vec<Shape>,
    start: usize,
    end: usize,
}
impl WebCursor {
    pub(crate) fn next(&self) -> Option<usize> {
        (self.end > self.start && self.end < self.shape.len()).then_some(self.end)
    }
}
