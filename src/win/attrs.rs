#![allow(dead_code)]
//! Reads a window's attributes for the dock-candidate filter (`candidate::is_dock_candidate`).

use std::sync::OnceLock;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::hwnd;
use crate::candidate::WinAttrs;
use crate::ops::Hwnd;

pub fn read_attrs(h: Hwnd, our_pid: u32) -> WinAttrs {
    let w = hwnd(h);
    unsafe {
        let style = GetWindowLongPtrW(w, GWL_STYLE) as u32;
        let ex = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32;
        let mut cloaked = 0u32;
        let cloaked = DwmGetWindowAttribute(w, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4).is_ok()
            && cloaked != 0;
        let has_owner = GetWindow(w, GW_OWNER).map(|o| !o.is_invalid()).unwrap_or(false);
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, Some(&mut pid));
        let mut r = RECT::default();
        let _ = GetWindowRect(w, &mut r);
        let is_ours = pid == our_pid;
        WinAttrs {
            visible: IsWindowVisible(w).as_bool(),
            cloaked,
            has_caption: style & WS_CAPTION.0 == WS_CAPTION.0,
            tool_window: ex & WS_EX_TOOLWINDOW.0 != 0,
            has_owner,
            is_ours,
            inaccessible: !is_ours && inaccessible(pid),
            class: class_name(h),
            w: r.right - r.left,
            h: r.bottom - r.top,
        }
    }
}

pub fn class_name(h: Hwnd) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd(h), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Title of a (possibly third-party) window via `WM_GETTEXT` with a 200 ms timeout:
/// `None` if the window is hung or does not answer in time (keep the previous title).
pub fn window_title(h: Hwnd) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut copied = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd(h),
            WM_GETTEXT,
            WPARAM(buf.len()),
            LPARAM(buf.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            200,
            Some(&mut copied),
        )
    };
    if ok.0 == 0 {
        return None;
    }
    let n = copied.min(buf.len() - 1);
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// `Some(elevated)` for a process handle's token, `None` if the token cannot be queried.
fn token_elevated(process: HANDLE) -> Option<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let mut elev = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let r = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        r.ok().map(|_| elev.TokenIsElevated != 0)
    }
}

fn we_are_elevated() -> bool {
    static ELEVATED: OnceLock<bool> = OnceLock::new();
    *ELEVATED.get_or_init(|| token_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false))
}

/// We cannot drive the window's process: `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)`
/// fails, or the process is elevated while we are not (UIPI would block us).
/// If the target token cannot be queried while we are not elevated, it is treated
/// as elevated (an elevated token denies TOKEN_QUERY to a medium-integrity caller).
fn inaccessible(pid: u32) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return true;
        };
        let elevated = token_elevated(process);
        let _ = CloseHandle(process);
        !we_are_elevated() && elevated.unwrap_or(true)
    }
}
