//! Explicit single-window mode for standard, flat HWND forms. Only read-only
//! static labels use MSAA. All writable nodes keep the normal UIA contract.
use super::*;
use windows::{
    Win32::{
        Foundation::{LPARAM, RECT},
        System::Variant::VARIANT,
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, Interface},
};
const UNSUPPORTED: &str = "unsupported_form";

fn children(root: HWND) -> Result<Vec<HWND>> {
    unsafe extern "system" fn collect(h: HWND, p: LPARAM) -> BOOL {
        // EnumChildWindows calls us synchronously and exclusively.
        let list = unsafe { &mut *(p.0 as *mut Vec<HWND>) };
        list.push(h);
        BOOL::from(list.len() < MAX_NODES)
    }
    let mut list = Vec::<HWND>::new();
    // EnumChildWindows also enumerates nested HWNDs. Reject those below,
    // including hidden children, instead of silently omitting a subtree.
    unsafe {
        let _ = EnumChildWindows(
            Some(root),
            Some(collect),
            LPARAM(std::ptr::from_mut(&mut list) as isize),
        );
    }
    if list.len() >= MAX_NODES {
        return Err("tree_limit");
    }
    if list.is_empty() {
        return Err(UNSUPPORTED);
    }
    Ok(list)
}

fn class_type(class: &str, style: i32) -> Result<UIA_CONTROLTYPE_ID> {
    let is = |c: &str| {
        class.eq_ignore_ascii_case(c) || class.starts_with(&format!("WindowsForms10.{c}."))
    };
    if style == 0 {
        return Err(STALE);
    }
    if is("STATIC") {
        Ok(UIA_TextControlTypeId)
    } else if is("EDIT") && style & (ES_PASSWORD | ES_READONLY) == 0 {
        Ok(UIA_EditControlTypeId)
    } else if is("BUTTON")
        && matches!(
            style & BS_TYPEMASK,
            BS_PUSHBUTTON | BS_DEFPUSHBUTTON | BS_OWNERDRAW
        )
    {
        Ok(UIA_ButtonControlTypeId)
    } else {
        Err(UNSUPPORTED)
    }
}

fn label(h: HWND, pid: u32, parent: &str, index: usize, style: i32) -> Result<Value> {
    // SAFETY: COM is initialized by Tree. The out pointer is owned by acc.
    // Read only the name of the validated static object, never a value.
    unsafe {
        let mut acc: Option<IAccessible> = None;
        AccessibleObjectFromWindow(
            h,
            OBJID_CLIENT.0 as u32,
            &IAccessible::IID,
            (&raw mut acc).cast(),
        )
        .map_err(|_| STALE)?;
        let acc = acc.ok_or(STALE)?;
        let me = VARIANT::from(0i32);
        let state = acc.get_accState(&me).map_err(|_| STALE)?;
        let flags = i32::try_from(&state).map_err(|_| STALE)? as u32;
        let role = acc.get_accRole(&me).map_err(|_| STALE)?;
        if flags & STATE_SYSTEM_PROTECTED != 0
            || i32::try_from(&role).ok() != Some(ROLE_SYSTEM_STATICTEXT as i32)
        {
            return Err(UNSUPPORTED);
        }
        let name: String = acc
            .get_accName(&me)
            .map_err(|_| STALE)?
            .to_string()
            .chars()
            .take(256)
            .collect();
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).map_err(|_| STALE)?;
        let rect = [
            r.left,
            r.top,
            r.right.saturating_sub(r.left),
            r.bottom.saturating_sub(r.top),
        ];
        Ok(
            json!({"id":format!("label:{pid}:{:x}",h.0 as usize),"role":"label","name":name,"rect":rect,
            "enabled":style & WS_DISABLED.0 as i32==0,"visible":true,"focused":false,"checked":false,
            "actions":[],"parent":parent,"index":index,"depth":1,"container":false}),
        )
    }
}

impl Tree {
    pub(crate) fn flat_form(&mut self, handle: isize, pid: u32) -> Result<Vec<Value>> {
        let hwnd = HWND(handle as *mut _);
        self.items.clear();
        if !owns(hwnd, pid) || self.target.is_some_and(|t| t != (hwnd, pid)) {
            return Err("window_changed");
        }
        self.target = Some((hwnd, pid));
        let mut items = HashMap::new();
        let mut rows = Vec::new();
        // SAFETY: all HWNDs are checked against the pinned window and PID.
        // The cache is fresh for this observation, including on every action.
        unsafe {
            let root = self
                .uia
                .ElementFromHandleBuildCache(hwnd, &self.cache)
                .map_err(|_| STALE)?;
            if !allowed::<true>(&root, hwnd, pid) {
                return Err(STALE);
            }
            let (parent, row, _) = describe::<true>(&root, pid, hwnd, None, 0, 0, true)?;
            rows.push(row.clone());
            items.insert(parent.clone(), Item { element: root, row });
            let tid = GetWindowThreadProcessId(hwnd, None);
            let list = children(hwnd)?;
            for (i, &h) in list.iter().enumerate() {
                if !owns(h, pid)
                    || GetParent(h).ok() != Some(hwnd)
                    || GetWindowThreadProcessId(h, None) != tid
                    || !IsWindowVisible(h).as_bool()
                {
                    return Err(UNSUPPORTED);
                }
                let mut buf = [0u16; 128];
                let n = GetClassNameW(h, &mut buf);
                let style = GetWindowLongW(h, GWL_STYLE);
                let kind = class_type(&String::from_utf16_lossy(&buf[..n as usize]), style)?;
                if kind == UIA_TextControlTypeId {
                    rows.push(label(h, pid, &parent, i, style)?);
                    continue;
                }
                let element = self
                    .uia
                    .ElementFromHandleBuildCache(h, &self.cache)
                    .map_err(|_| STALE)?;
                if !allowed::<true>(&element, hwnd, pid)
                    || element.CachedNativeWindowHandle().ok() != Some(h)
                    || element.CachedControlType().ok() != Some(kind)
                {
                    return Err(STALE);
                }
                let (id, row, _) =
                    describe::<true>(&element, pid, hwnd, Some(&parent), i, 1, false)?;
                rows.push(row.clone());
                if items.insert(id, Item { element, row }).is_some() {
                    return Err("ambiguous_control");
                }
            }
            if !owns(hwnd, pid) || list != children(hwnd)? {
                return Err("unstable_window");
            }
        }
        self.items = items;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flat_form_class_gate() {
        let child = WS_CHILD.0 as i32;
        assert_eq!(
            class_type("WindowsForms10.EDIT.app.0", child),
            Ok(UIA_EditControlTypeId)
        );
        assert_eq!(class_type("Static", child), Ok(UIA_TextControlTypeId));
        assert_eq!(
            class_type("Button", child | BS_DEFPUSHBUTTON),
            Ok(UIA_ButtonControlTypeId)
        );
        for (name, extra) in [
            ("Edit", ES_PASSWORD),
            ("Edit", ES_READONLY),
            ("Button", BS_CHECKBOX),
            ("CustomEdit", 0),
            ("ComboBox", 0),
        ] {
            assert_eq!(class_type(name, child | extra), Err(UNSUPPORTED));
        }
    }
}
