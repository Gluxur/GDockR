#![allow(dead_code)]

#[derive(Clone, Debug)]
pub struct WinAttrs {
    pub visible: bool,
    pub cloaked: bool,
    pub has_caption: bool,
    pub tool_window: bool,
    pub has_owner: bool,
    pub is_ours: bool,
    pub inaccessible: bool,
    pub class: String,
    pub w: i32,
    pub h: i32,
}

const EXCLUDED_CLASSES: [&str; 4] = ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW"];

pub fn is_dock_candidate(a: &WinAttrs) -> bool {
    a.visible
        && !a.cloaked
        && a.has_caption
        && !a.tool_window
        && !a.has_owner
        && !a.is_ours
        && !a.inaccessible
        && a.w >= 100
        && a.h >= 100
        && !EXCLUDED_CLASSES.contains(&a.class.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> WinAttrs {
        WinAttrs {
            visible: true,
            cloaked: false,
            has_caption: true,
            tool_window: false,
            has_owner: false,
            is_ours: false,
            inaccessible: false,
            class: "Notepad".into(),
            w: 800,
            h: 600,
        }
    }

    #[test]
    fn normal_app_is_candidate() {
        assert!(is_dock_candidate(&app()));
    }

    #[test]
    fn taskbar_is_not_candidate() {
        for c in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW"] {
            let mut a = app();
            a.class = c.into();
            assert!(!is_dock_candidate(&a), "{c}");
        }
    }

    #[test]
    fn owned_or_tool_window_is_not_candidate() {
        let mut a = app();
        a.has_owner = true;
        assert!(!is_dock_candidate(&a));
        let mut a = app();
        a.tool_window = true;
        assert!(!is_dock_candidate(&a));
        let mut a = app();
        a.visible = false;
        assert!(!is_dock_candidate(&a));
        let mut a = app();
        a.cloaked = true;
        assert!(!is_dock_candidate(&a));
        let mut a = app();
        a.has_caption = false;
        assert!(!is_dock_candidate(&a));
        let mut a = app();
        a.is_ours = true;
        assert!(!is_dock_candidate(&a));
        let mut a = app();
        a.inaccessible = true;
        assert!(!is_dock_candidate(&a));
    }

    #[test]
    fn tiny_window_is_not_candidate() {
        let mut a = app();
        a.w = 99;
        assert!(!is_dock_candidate(&a));
        let mut a = app();
        a.h = 99;
        assert!(!is_dock_candidate(&a));
        let mut a = app();
        a.w = 100;
        a.h = 100;
        assert!(is_dock_candidate(&a));
    }
}
