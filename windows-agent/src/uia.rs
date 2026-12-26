//! UI Automation adapter for one pinned top-level HWND, on the session's MTA thread.
mod browser;
pub(crate) use browser::WebCursor;
mod composite;
mod flat;
mod renderer;
use serde_json::{Value, json};
use std::{collections::HashMap, fmt::Write};
use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, SAFEARRAY,
            },
            Ole::{
                SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize,
                SafeArrayGetLBound, SafeArrayGetUBound,
            },
        },
        UI::{
            Accessibility::*,
            WindowsAndMessaging::{GetWindowThreadProcessId, IsChild},
        },
    },
    core::BSTR,
};

type Result<T> = std::result::Result<T, &'static str>;
const STALE: &str = "stale_controls";
const MAX_NODES: usize = 512;
const MAX_DEPTH: usize = 24;

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct RuntimeArray(*mut SAFEARRAY);
impl Drop for RuntimeArray {
    fn drop(&mut self) {
        unsafe {
            let _ = SafeArrayDestroy(self.0);
        }
    }
}

// UIA runtime IDs are arrays of signed 32-bit integers. Encode every component
// without hashing so that equal names or AutomationIds never alias.
fn id_of(node: &IUIAutomationElement, hwnd: HWND, pid: u32) -> Result<String> {
    unsafe {
        let ptr = node.GetRuntimeId().map_err(|_| STALE)?;
        if ptr.is_null() {
            return Err(STALE);
        }
        let array = RuntimeArray(ptr);
        if SafeArrayGetDim(array.0) != 1 || SafeArrayGetElemsize(array.0) != 4 {
            return Err(STALE);
        }
        let low = SafeArrayGetLBound(array.0, 1).map_err(|_| STALE)?;
        let high = SafeArrayGetUBound(array.0, 1).map_err(|_| STALE)?;
        if !(0..64).contains(&(i64::from(high) - i64::from(low))) {
            return Err(STALE);
        }
        let mut id = format!("uia:{pid}:{:x}:", hwnd.0 as usize);
        for index in low..=high {
            let mut value = 0i32;
            SafeArrayGetElement(array.0, &index, (&raw mut value).cast()).map_err(|_| STALE)?;
            write!(&mut id, "{value:08x}").map_err(|_| STALE)?;
        }
        Ok(id)
    }
}

fn owns(hwnd: HWND, pid: u32) -> bool {
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) != 0 && owner == pid }
}

// The action check always makes live calls, even on a cached element.
macro_rules! property {
    ($node:expr, $snapshot:expr, $cached:ident, $current:ident) => {
        if $snapshot {
            $node.$cached().or_else(|_| $node.$current())
        } else {
            $node.$current()
        }
    };
}

// Check before reading names, attributes or descendants. Most virtual controls
// have no HWND. When they have one it must also belong to the pinned subtree.
fn allowed<const SNAPSHOT: bool>(node: &IUIAutomationElement, hwnd: HWND, pid: u32) -> bool {
    unsafe {
        if property!(node, SNAPSHOT, CachedProcessId, CurrentProcessId)
            .ok()
            .map(|p| p as u32)
            != Some(pid)
            || !property!(node, SNAPSHOT, CachedIsPassword, CurrentIsPassword)
                .is_ok_and(|v| !v.as_bool())
        {
            return false;
        }
        property!(
            node,
            SNAPSHOT,
            CachedNativeWindowHandle,
            CurrentNativeWindowHandle
        )
        .is_ok_and(|h| h.0.is_null() || h == hwnd || (IsChild(hwnd, h).as_bool() && owns(h, pid)))
    }
}

// A successful tree-walker call without a child yields a null COM pointer,
// represented by windows-rs as Error::empty(). Do not suppress provider errors.
fn optional(
    result: windows::core::Result<IUIAutomationElement>,
) -> Result<Option<IUIAutomationElement>> {
    match result {
        Ok(item) => Ok(Some(item)),
        Err(err) if err.code().is_ok() => Ok(None),
        Err(_) => Err(STALE),
    }
}

enum Action {
    Edit(IUIAutomationValuePattern),
    Press(IUIAutomationInvokePattern),
    Check(IUIAutomationTogglePattern),
    Select(IUIAutomationSelectionItemPattern),
    Expand(IUIAutomationExpandCollapsePattern, bool),
}

impl Action {
    fn op(&self) -> &'static str {
        if matches!(self, Self::Edit(_)) {
            "set_text"
        } else {
            "invoke"
        }
    }

    fn run(self, value: Option<&str>) -> Result<()> {
        unsafe {
            match (self, value) {
                (Self::Edit(edit), Some(s))
                    if !s.is_empty()
                        && s.chars().count() <= 256
                        && !s.chars().any(char::is_control) =>
                {
                    edit.SetValue(&BSTR::from(s))
                }
                (Self::Edit(_), _) => return Err("invalid_text"),
                (Self::Press(button), None) => button.Invoke(),
                (Self::Check(check), None) => check.Toggle(),
                (Self::Select(item), None) => item.Select(),
                (Self::Expand(item, true), None) => item.Expand(),
                (Self::Expand(item, false), None) => item.Collapse(),
                _ => return Err("invalid_action"),
            }
            .map_err(|_| "action_failed")
        }
    }
}

struct Item {
    element: IUIAutomationElement,
    row: Value,
}

#[allow(non_upper_case_globals)]
fn describe<const SNAPSHOT: bool>(
    node: &IUIAutomationElement,
    pid: u32,
    hwnd: HWND,
    parent: Option<&str>,
    index: usize,
    depth: usize,
    container: bool,
) -> Result<(String, Value, Option<Action>)> {
    unsafe {
        let id = id_of(node, hwnd, pid)?;
        let kind =
            property!(node, SNAPSHOT, CachedControlType, CurrentControlType).map_err(|_| STALE)?;
        let role = match kind {
            UIA_WindowControlTypeId => "window",
            UIA_TextControlTypeId => "label",
            UIA_EditControlTypeId => "text",
            UIA_SpinnerControlTypeId => "spin-button",
            UIA_DocumentControlTypeId => "document",
            UIA_ButtonControlTypeId => "push-button",
            UIA_CheckBoxControlTypeId => "check-box",
            UIA_RadioButtonControlTypeId => "radio-button",
            UIA_HyperlinkControlTypeId => "link",
            UIA_ComboBoxControlTypeId => "combo-box",
            UIA_GroupControlTypeId => "group",
            UIA_PaneControlTypeId => "pane",
            UIA_ToolBarControlTypeId => "tool-bar",
            UIA_TabControlTypeId => "tab",
            UIA_TabItemControlTypeId => "tab-item",
            UIA_MenuItemControlTypeId => "menu-item",
            UIA_ListControlTypeId => "list",
            UIA_ListItemControlTypeId => "list-item",
            UIA_TreeControlTypeId => "tree",
            UIA_TreeItemControlTypeId => "tree-item",
            UIA_TableControlTypeId => "table",
            UIA_ImageControlTypeId => "image",
            _ => "other",
        };
        let enabled =
            property!(node, SNAPSHOT, CachedIsEnabled, CurrentIsEnabled).is_ok_and(|v| v.as_bool());
        let focused = property!(
            node,
            SNAPSHOT,
            CachedHasKeyboardFocus,
            CurrentHasKeyboardFocus
        )
        .is_ok_and(|v| v.as_bool());
        let visible = property!(node, SNAPSHOT, CachedIsOffscreen, CurrentIsOffscreen)
            .is_ok_and(|v| !v.as_bool());
        let r = property!(
            node,
            SNAPSHOT,
            CachedBoundingRectangle,
            CurrentBoundingRectangle
        )
        .unwrap_or_default();
        let width = r.right.saturating_sub(r.left).max(0);
        let height = r.bottom.saturating_sub(r.top).max(0);
        let mut checked = false;
        let pattern = match kind {
            UIA_EditControlTypeId | UIA_SpinnerControlTypeId
                if kind == UIA_EditControlTypeId
                    || node.CurrentIsKeyboardFocusable().is_ok_and(|v| v.as_bool()) =>
            {
                node.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok()
                    .filter(|e| e.CurrentIsReadOnly().is_ok_and(|v| !v.as_bool()))
                    .map(Action::Edit)
            }
            UIA_ButtonControlTypeId | UIA_HyperlinkControlTypeId => node
                .GetCurrentPatternAs(UIA_InvokePatternId)
                .ok()
                .map(Action::Press),
            UIA_CheckBoxControlTypeId => node
                .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                .ok()
                .map(|e| {
                    checked = e.CurrentToggleState().ok() == Some(ToggleState_On);
                    Action::Check(e)
                }),
            UIA_RadioButtonControlTypeId => node
                .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                )
                .ok()
                .map(|e| {
                    checked = e.CurrentIsSelected().is_ok_and(|v| v.as_bool());
                    Action::Select(e)
                }),
            _ => None,
        }
        .filter(|_| enabled && visible && width > 0 && height > 0 && depth > 0);
        let actions: Vec<_> = pattern.iter().map(Action::op).collect();
        // Never materialize ValuePattern.CurrentValue or document text.
        let name: String = node
            .CurrentName()
            .unwrap_or_default()
            .to_string()
            .chars()
            .take(256)
            .collect();
        let automation_id: String = node
            .CurrentAutomationId()
            .unwrap_or_default()
            .to_string()
            .chars()
            .take(256)
            .collect();
        let row = json!({
            "id":id,"role":role,"name":name,"rect":[r.left,r.top,width,height],
            "enabled":enabled,"focused":focused,"checked":checked,"actions":actions,
            "parent":parent,"index":index,"depth":depth,"container":container,
            "automation_id":automation_id,"uia_type":kind.0,"visible":visible,
        });
        Ok((id, row, pattern))
    }
}

pub struct Tree {
    uia: IUIAutomation,
    walker: IUIAutomationTreeWalker,
    cache: IUIAutomationCacheRequest,
    items: HashMap<String, Item>,
    target: Option<(HWND, u32)>,
    // Last field so COM interfaces are released before CoUninitialize.
    _apartment: Apartment,
}

impl Tree {
    pub fn new() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|_| "com_unavailable")?;
            let apartment = Apartment;
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                .map_err(|_| "uia_unavailable")?;
            let walker = uia.RawViewWalker().map_err(|_| "uia_unavailable")?;
            // Fetch non-content properties in the walker's native call. Each
            // snapshot builds a fresh per-element cache. Names and patterns are
            // read only after validating the element, never via subtree caches.
            let cache = uia.CreateCacheRequest().map_err(|_| "uia_unavailable")?;
            cache
                .SetTreeScope(TreeScope_Element)
                .map_err(|_| "uia_unavailable")?;
            for key in [
                UIA_IsInvokePatternAvailablePropertyId,
                UIA_ProcessIdPropertyId,
                UIA_NativeWindowHandlePropertyId,
                UIA_IsPasswordPropertyId,
                UIA_ControlTypePropertyId,
                UIA_IsEnabledPropertyId,
                UIA_HasKeyboardFocusPropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_BoundingRectanglePropertyId,
            ] {
                cache.AddProperty(key).map_err(|_| "uia_unavailable")?;
            }
            Ok(Self {
                uia,
                cache,
                walker,
                items: HashMap::new(),
                target: None,
                _apartment: apartment,
            })
        }
    }

    pub fn snapshot(&mut self, hwnd: isize, pid: u32) -> Result<Vec<Value>> {
        self.items.clear();
        let hwnd = HWND(hwnd as *mut _);
        if !owns(hwnd, pid) || self.target.is_some_and(|t| t != (hwnd, pid)) {
            return Err("window_changed");
        }
        self.target = Some((hwnd, pid));
        let root = unsafe { self.uia.ElementFromHandleBuildCache(hwnd, &self.cache) }
            .map_err(|_| "window_changed")?;
        let mut pending = vec![(root, None::<String>, 0usize, 0usize)];
        let mut items = HashMap::new();
        let mut rows = Vec::new();
        let mut visited = 0;
        while let Some((node, parent, index, depth)) = pending.pop() {
            visited += 1;
            if depth > MAX_DEPTH || visited > MAX_NODES {
                return Err("tree_limit");
            }
            if !allowed::<true>(&node, hwnd, pid) && !self.renderer_hit(&node, hwnd, pid) {
                if depth == 0 {
                    return Err("window_changed");
                }
                continue;
            }
            let mut children = Vec::new();
            let mut next = optional(unsafe {
                self.walker
                    .GetFirstChildElementBuildCache(&node, &self.cache)
            })?;
            while let Some(child) = next {
                if visited + pending.len() + children.len() >= MAX_NODES {
                    return Err("tree_limit");
                }
                next = optional(unsafe {
                    self.walker
                        .GetNextSiblingElementBuildCache(&child, &self.cache)
                })?;
                children.push(child);
            }
            let (id, mut row, _) = describe::<true>(
                &node,
                pid,
                hwnd,
                parent.as_deref(),
                index,
                depth,
                !children.is_empty(),
            )?;
            self.composite::<true>(&node, hwnd, pid, &mut row);
            for (i, child) in children.into_iter().enumerate().rev() {
                pending.push((child, Some(id.clone()), i, depth + 1));
            }
            rows.push(row.clone());
            if items.insert(id, Item { element: node, row }).is_some() {
                return Err("ambiguous_control");
            }
        }
        if !owns(hwnd, pid) {
            return Err("window_changed");
        }
        // Keep the raw items for ancestry checks. Expose each merged caption
        // once so name-based consumers see one button, not a second label.
        let captions: std::collections::HashSet<_> = items
            .values()
            .filter_map(|item| item.row["caption_id"].as_str())
            .collect();
        rows.retain(|r| !captions.contains(r["id"].as_str().unwrap_or_default()));
        self.items = items;
        Ok(rows)
    }

    pub fn act(
        &self,
        id: &str,
        op: &str,
        value: Option<&str>,
        background: bool,
        guard: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let (hwnd, pid) = self.target.ok_or(STALE)?;
        if !owns(hwnd, pid) {
            return Err("window_changed");
        }
        let target = self.items.get(id).ok_or(STALE)?;
        // Re-walk the current ancestry, rejecting moved controls and any
        // newly protected parent, even for elements with no native HWND.
        let mut current = target.element.clone();
        let mut key = id;
        loop {
            let saved = self.items.get(key).ok_or(STALE)?;
            if (!allowed::<false>(&current, hwnd, pid)
                && (background || !self.renderer_hit(&current, hwnd, pid)))
                || id_of(&current, hwnd, pid)? != key
            {
                return Err(STALE);
            }
            if let Some(parent) = saved.row["parent"].as_str() {
                key = parent;
                current = unsafe { self.walker.GetParentElement(&current) }.map_err(|_| STALE)?;
            } else {
                let root = unsafe { self.uia.ElementFromHandle(hwnd) }.map_err(|_| STALE)?;
                if !unsafe { self.uia.CompareElements(&root, &current) }.is_ok_and(|v| v.as_bool())
                {
                    return Err(STALE);
                }
                break;
            }
        }
        let row = &target.row;
        let (_, mut fresh, action) = describe::<false>(
            &target.element,
            pid,
            hwnd,
            row["parent"].as_str(),
            row["index"].as_u64().ok_or(STALE)? as usize,
            row["depth"].as_u64().ok_or(STALE)? as usize,
            row["container"].as_bool().ok_or(STALE)?,
        )?;
        let action =
            action.or_else(|| self.composite::<false>(&target.element, hwnd, pid, &mut fresh));
        if &fresh != row || !allowed::<false>(&target.element, hwnd, pid) {
            return Err(STALE);
        }
        let action = action.filter(|a| a.op() == op).ok_or("invalid_action")?;
        if background {
            let edit = match (action, value) {
                (Action::Edit(_), Some(s))
                    if !s.is_empty()
                        && s.chars().count() <= 256
                        && !s.chars().any(char::is_control) =>
                {
                    Some(s)
                }
                (Action::Press(_), None) if row["role"] == "push-button" => None,
                _ => return Err("unsupported_control"),
            };
            return background_action(&target.element, hwnd, pid, edit, guard);
        }
        guard()?;
        action.run(value)
    }
}

// The WinForms UIA proxy can focus the editor during SetValue. Only message
// verified native child controls. Never retry a timed-out write via another path.
fn background_action(
    node: &IUIAutomationElement,
    root: HWND,
    pid: u32,
    value: Option<&str>,
    guard: impl FnOnce() -> Result<()>,
) -> Result<()> {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    };

    // SAFETY: USER marshals WM_SETTEXT across processes. The buffer is live
    // throughout the bounded call and contains a trailing NUL.
    unsafe {
        let child = node.CurrentNativeWindowHandle().map_err(|_| STALE)?;
        let valid = || owns(child, pid) && IsChild(root, child).as_bool();
        if !valid() {
            return Err("unsupported_control");
        }
        let mut name = [0u16; 128];
        let n = GetClassNameW(child, &mut name);
        let class = String::from_utf16_lossy(&name[..n as usize]);
        let send = |to, msg, w, param| {
            let mut result = 0;
            if SendMessageTimeoutW(
                to,
                msg,
                WPARAM(w),
                LPARAM(param),
                SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                500,
                Some(&mut result),
            )
            .0 == 0
            {
                Err("action_failed")
            } else {
                Ok(result)
            }
        };
        let style = GetWindowLongW(child, GWL_STYLE);
        let Some(value) = value else {
            // Notify the verified button's own parent without BM_CLICK,
            // which can activate the background form.
            if !(class.eq_ignore_ascii_case("Button")
                || class.starts_with("WindowsForms10.BUTTON."))
                || style == 0
            {
                return Err("unsupported_control");
            }
            let parent = GetParent(child).map_err(|_| STALE)?;
            let id = GetDlgCtrlID(child);
            if !owns(parent, pid)
                || !(parent == root || IsChild(root, parent).as_bool())
                || !valid()
                || GetDlgItem(Some(parent), id).ok() != Some(child)
            {
                return Err(STALE);
            }
            guard()?;
            send(
                parent,
                WM_COMMAND,
                (id as u16) as usize | ((BN_CLICKED as usize) << 16),
                child.0 as isize,
            )?;
            return Ok(());
        };
        if !(class.eq_ignore_ascii_case("Edit") || class.starts_with("WindowsForms10.EDIT.")) {
            return Err("unsupported_control");
        }
        let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
        if style == 0
            || style & (ES_READONLY | ES_PASSWORD) != 0
            || send(child, WM_GETTEXTLENGTH, 0, 0)? != 0
            || !valid()
        {
            return Err(STALE);
        }
        guard()?;
        if send(child, WM_SETTEXT, 0, wide.as_ptr() as isize)? == 0 {
            return Err("action_failed");
        }
    }
    Ok(())
}
