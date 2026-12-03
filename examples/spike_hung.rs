//! Spike (I5): which Win32 calls used on third-party windows block on a HUNG window?
//!
//! Usage: cargo run --example spike_hung
//! Spawns ITSELF with `--hung`: that child creates a visible window, then stops pumping
//! messages for 20 s (a hung app, in another process like a real third-party one).
//! The parent creates an owner window, waits until `IsHungAppWindow` is true, then
//! times each call. Only touches the windows it creates; the child exits by itself.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

unsafe extern "system" fn proc_(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

fn make_window(title: windows::core::PCWSTR) -> HWND {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: inst,
            lpszClassName: w!("SpikeHung"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("SpikeHung"),
            title,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100,
            100,
            400,
            300,
            None,
            None,
            Some(inst),
            None,
        )
        .unwrap()
    }
}

fn pump(ms: u64) {
    let t0 = Instant::now();
    let mut msg = MSG::default();
    while t0.elapsed() < Duration::from_millis(ms) {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn timed(what: &str, f: impl FnOnce()) {
    let t0 = Instant::now();
    f();
    println!("  {what}: {} ms", t0.elapsed().as_millis());
}

fn main() {
    if std::env::args().any(|a| a == "--hung") {
        let _h = make_window(w!("Spike hung child"));
        pump(500);
        std::thread::sleep(Duration::from_secs(20)); // hung: no message pumping
        return;
    }
    let mut child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--hung").spawn().unwrap();
    let owner = make_window(w!("Spike owner"));
    let mut target = HWND::default();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) && target.is_invalid() {
        pump(100);
        target = unsafe { FindWindowW(w!("SpikeHung"), w!("Spike hung child")) }.unwrap_or_default();
    }
    assert!(!target.is_invalid(), "child window not found");
    let t0 = Instant::now();
    while !unsafe { IsHungAppWindow(target) }.as_bool() {
        pump(200);
        assert!(t0.elapsed() < Duration::from_secs(12), "child never reported hung");
    }
    println!("child window is hung after {} ms", t0.elapsed().as_millis());
    unsafe {
        timed("SetWindowLongPtrW(GWLP_HWNDPARENT, owner)", || {
            SetWindowLongPtrW(target, GWLP_HWNDPARENT, owner.0 as isize);
        });
        timed("SetWindowLongPtrW(GWLP_HWNDPARENT, 0)", || {
            SetWindowLongPtrW(target, GWLP_HWNDPARENT, 0);
        });
        timed("ShowWindowAsync(SW_HIDE)+(SW_SHOWNA)", || {
            let _ = ShowWindowAsync(target, SW_HIDE);
            let _ = ShowWindowAsync(target, SW_SHOWNA);
        });
        timed("SetWindowPos(SWP_ASYNCWINDOWPOS)", || {
            let _ = SetWindowPos(
                target,
                None,
                150,
                150,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        });
        timed("IsWindowVisible + IsIconic + IsZoomed + GetClassNameW", || {
            let _ = IsWindowVisible(target);
            let _ = IsIconic(target);
            let _ = IsZoomed(target);
            let mut b = [0u16; 64];
            let _ = GetClassNameW(target, &mut b);
        });
        timed("PostMessageW(WM_NULL)", || {
            let _ = PostMessageW(Some(target), WM_NULL, WPARAM(0), LPARAM(0));
        });
        timed("SetWindowPos SYNC (expected to block until the child pumps again)", || {
            let _ = SetWindowPos(target, None, 160, 160, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        });
        let _ = DestroyWindow(owner);
    }
    let _ = child.wait();
}
