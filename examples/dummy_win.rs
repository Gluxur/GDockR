//! Harness-owned throwaway top-level window, in its own process, used by the smoke
//! test instead of a real application (a real app such as Win11 Notepad may restore
//! the user's own session/unsaved content, which a test must never touch).
//!
//! Usage: dummy_win [title] [--icon=class|seticon|both]   (normal caption, closes and exits
//! on WM_CLOSE). Icon (tab icon tests): `class` = class icon (`hIcon`/`hIconSm`),
//! `seticon` = `WM_SETICON` only (class icon null, like Chrome / Win11 apps), `both` =
//! class "information" icon + window "warning" icon (the tab must show the window's); default:
//! none at all (the frame falls back to the exe's icon, which this exe does not have).

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        DefWindowProcW(h, msg, wp, lp)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let icon = args.iter().find_map(|a| a.strip_prefix("--icon=")).unwrap_or("").to_string();
    let title = args.iter().find(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| "Smoke dummy".into());
    unsafe {
        let class_icon = if icon == "class" || icon == "both" {
            LoadIconW(None, IDI_INFORMATION).unwrap_or_default()
        } else {
            HICON::default()
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: inst,
            hIcon: class_icon,
            hIconSm: class_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
            lpszClassName: w!("SmokeDummy"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(h) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("SmokeDummy"),
            &HSTRING::from(title),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            640,
            460,
            None,
            None,
            Some(inst),
            None,
        ) else {
            std::process::exit(1);
        };
        if icon == "seticon" || icon == "both" {
            let i = LoadIconW(None, IDI_WARNING).unwrap_or_default();
            SendMessageW(h, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(i.0 as isize)));
            SendMessageW(h, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(i.0 as isize)));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
