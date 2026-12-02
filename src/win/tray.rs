//! Notification-area icon and its context menu.

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// Callback message posted by the shell to the frame.
pub const WM_TRAY: u32 = WM_APP + 2;

pub const ID_RELEASE_ALL: usize = 1;
pub const ID_QUIT: usize = 2;
pub const ID_PANIC_TEST: usize = 3;

const TRAY_UID: u32 = 1;

/// The exe's icon (resource #1) if any, else the stock application icon.
pub fn app_icon() -> HICON {
    unsafe {
        let inst: Option<HINSTANCE> = GetModuleHandleW(None).ok().map(Into::into);
        // MAKEINTRESOURCEW(1)
        LoadIconW(inst, PCWSTR(std::ptr::without_provenance::<u16>(1)))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    }
}

pub struct Tray {
    frame: HWND,
    added: bool,
}

fn data(frame: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: frame,
        uID: TRAY_UID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: app_icon(),
        ..Default::default()
    };
    let tip: Vec<u16> = "DockEveryThing".encode_utf16().collect();
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    nid
}

impl Tray {
    pub fn new(frame: HWND) -> Tray {
        let mut t = Tray { frame, added: false };
        t.add();
        t
    }

    /// (Re)adds the icon, e.g. after `TaskbarCreated` (Explorer restarted).
    pub fn add(&mut self) {
        let nid = data(self.frame);
        self.added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
    }

    pub fn remove(&mut self) {
        if self.added {
            let nid = data(self.frame);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
    }
}

/// `RegisterWindowMessageW("TaskbarCreated")`.
pub fn taskbar_created_msg() -> u32 {
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

/// Shows the context menu at the cursor (modal) and returns the chosen command id (0 = none).
/// Must be called WITHOUT holding the app state borrow: it runs a nested message loop.
pub fn show_menu(frame: HWND, panic_test: bool) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        let _ = AppendMenuW(menu, MF_STRING, ID_RELEASE_ALL, w!("Libérer toutes les fenêtres"));
        if panic_test {
            let _ = AppendMenuW(menu, MF_STRING, ID_PANIC_TEST, w!("Panic test"));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Quitter"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // Required so the menu closes when the user clicks elsewhere.
        let _ = SetForegroundWindow(frame);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            p.x,
            p.y,
            None,
            frame,
            None,
        );
        let _ = PostMessageW(Some(frame), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0.max(0) as usize
    }
}
