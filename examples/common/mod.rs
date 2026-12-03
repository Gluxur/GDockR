//! Shared helpers for the throwaway spikes (not a spike itself).
//! Launches the test palette, finds the NEW window each launch creates,
//! synthesizes mouse drags with SendInput, and closes only what it launched.
#![allow(dead_code, clippy::collapsible_if)]

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PWSTR;

pub struct Spec {
    pub name: &'static str,
    pub cmd: Vec<String>,
    pub class: &'static str,
    pub title_contains: Option<&'static str>,
}

pub struct App {
    pub name: &'static str,
    pub hwnd: HWND,
}

pub fn init_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn scratch_dir() -> PathBuf {
    let d = std::env::var_os("SPIKE_SCRATCH")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("gdockr-spike"));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Palette (brief): Notepad, Explorer, Windows Terminal, Chrome, VS Code, Office, Calculator.
/// VS Code: not installed (skipped). Office: Word (new blank doc) instead of Outlook
/// (Outlook would touch the user's mail profile).
pub fn palette() -> Vec<Spec> {
    let scratch = scratch_dir();
    let explorer_dir = scratch.join("explorer-target");
    let _ = std::fs::create_dir_all(&explorer_dir);
    let chrome_profile = scratch.join("chrome-profile");
    let mut v = vec![
        Spec { name: "Notepad", cmd: vec!["notepad.exe".into()], class: "Notepad", title_contains: None },
        Spec {
            name: "Explorer",
            cmd: vec!["explorer.exe".into(), explorer_dir.display().to_string()],
            class: "CabinetWClass",
            title_contains: None,
        },
        Spec {
            name: "Windows Terminal",
            cmd: vec!["wt.exe".into(), "-w".into(), "new".into()],
            class: "CASCADIA_HOSTING_WINDOW_CLASS",
            title_contains: None,
        },
    ];
    let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
    if std::path::Path::new(chrome).exists() {
        v.push(Spec {
            name: "Chrome",
            cmd: vec![
                chrome.into(),
                "--new-window".into(),
                format!("--user-data-dir={}", chrome_profile.display()),
                "--no-first-run".into(),
                "--no-default-browser-check".into(),
                "about:blank".into(),
            ],
            class: "Chrome_WidgetWin_1",
            title_contains: None,
        });
    } else {
        println!("SKIP Chrome: not installed");
    }
    println!("SKIP VS Code: not installed");
    let word = r"C:\Program Files\Microsoft Office\root\Office16\WINWORD.EXE";
    if std::path::Path::new(word).exists() {
        v.push(Spec {
            name: "Word (Office)",
            cmd: vec![word.into(), "/q".into(), "/w".into()],
            class: "OpusApp",
            title_contains: None,
        });
    } else {
        println!("SKIP Office: Word not found");
    }
    v.push(Spec {
        name: "Calculator (Store)",
        cmd: vec!["calc.exe".into()],
        class: "ApplicationFrameWindow",
        title_contains: Some("Calc"),
    });
    // Optional filter: SPIKE_ONLY=Notepad,Chrome
    if let Ok(only) = std::env::var("SPIKE_ONLY") {
        let keys: Vec<String> = only.split(',').map(|s| s.trim().to_lowercase()).collect();
        v.retain(|s| keys.iter().any(|k| s.name.to_lowercase().contains(k)));
    }
    v
}

pub fn top_windows() -> Vec<HWND> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let v = unsafe { &mut *(lp.0 as *mut Vec<HWND>) };
        v.push(h);
        true.into()
    }
    let mut v: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

pub fn process_name(h: HWND) -> String {
    let pid = pid_of(h);
    unsafe {
        let Ok(hp) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return format!("pid{pid}");
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(hp, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(hp);
        if r.is_err() {
            return format!("pid{pid}");
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit('\\').next().unwrap_or(&full).to_string()
    }
}

pub fn is_cloaked(h: HWND) -> bool {
    let mut c = 0u32;
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut c as *mut _ as *mut _, 4).is_ok() && c != 0 }
}

pub fn window_rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    r
}

/// Visible bounds (without the invisible resize borders).
pub fn visible_rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32)
            .is_err()
        {
            let _ = GetWindowRect(h, &mut r);
        }
    }
    r
}

pub fn root(h: HWND) -> HWND {
    unsafe { GetAncestor(h, GA_ROOT) }
}

pub fn hx(h: HWND) -> String {
    format!("0x{:X}", h.0 as usize)
}

pub fn fmt_rect(r: &RECT) -> String {
    format!("({},{} {}x{})", r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// Pump this thread's messages for `ms` milliseconds (out-of-context WinEvents are
/// delivered through the message loop).
pub fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if Instant::now() >= end {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Launch a palette app and wait for the NEW top-level window it creates.
pub fn launch(spec: &Spec) -> Option<App> {
    let before: HashSet<isize> = top_windows().iter().map(|h| h.0 as isize).collect();
    let mut cmd = std::process::Command::new(&spec.cmd[0]);
    cmd.args(&spec.cmd[1..]);
    if let Err(e) = cmd.spawn() {
        println!("SKIP {}: spawn failed: {e}", spec.name);
        return None;
    }
    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        pump(250);
        for h in top_windows() {
            if before.contains(&(h.0 as isize)) {
                continue;
            }
            unsafe {
                if !IsWindowVisible(h).as_bool() || is_cloaked(h) {
                    continue;
                }
                if GetWindow(h, GW_OWNER).map(|o| !o.is_invalid()).unwrap_or(false) {
                    continue;
                }
            }
            if class_name(h) != spec.class {
                continue;
            }
            let t = title(h);
            if t.is_empty() {
                continue;
            }
            if let Some(s) = spec.title_contains {
                if !t.contains(s) {
                    continue;
                }
            }
            pump(2500); // let it finish painting / settle
            if !unsafe { IsWindow(Some(h)).as_bool() && IsWindowVisible(h).as_bool() } {
                // e.g. Win11 Notepad merges a new window into an existing one as a tab
                println!("  {}: new window {} vanished while settling, still waiting", spec.name, hx(h));
                continue;
            }
            println!(
                "LAUNCHED {}: hwnd={} class={} proc={} title={:?} rect={}",
                spec.name,
                hx(h),
                class_name(h),
                process_name(h),
                title(h),
                fmt_rect(&window_rect(h))
            );
            return Some(App { name: spec.name, hwnd: h });
        }
    }
    println!("SKIP {}: no new window appeared within 25 s", spec.name);
    None
}

/// Close a window WE launched.
pub fn close(app: &App) {
    unsafe {
        if IsWindow(Some(app.hwnd)).as_bool() {
            let _ = PostMessageW(Some(app.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    for _ in 0..40 {
        if !unsafe { IsWindow(Some(app.hwnd)).as_bool() } {
            break;
        }
        pump(250);
    }
    let still = unsafe { IsWindow(Some(app.hwnd)).as_bool() };
    println!("CLOSE {}: {}", app.name, if still { "STILL OPEN (close it manually)" } else { "closed" });
}

fn abs_input(x: i32, y: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2);
        let nx = (((x - vx) as i64 * 65535) / (vw - 1) as i64) as i32;
        let ny = (((y - vy) as i64 * 65535) / (vh - 1) as i64) as i32;
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: nx,
                    dy: ny,
                    mouseData: 0,
                    dwFlags: flags | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }
}

fn send(i: INPUT) {
    unsafe {
        SendInput(&[i], size_of::<INPUT>() as i32);
    }
}

/// Simulate a user drag: press at `from`, move by (dx,dy) in `steps`, release.
pub fn drag(from: POINT, dx: i32, dy: i32, steps: i32, step_ms: u64) {
    let mut saved = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut saved);
    }
    send(abs_input(from.x, from.y, MOUSE_EVENT_FLAGS(0)));
    pump(60);
    send(abs_input(from.x, from.y, MOUSEEVENTF_LEFTDOWN));
    pump(80);
    for i in 1..=steps {
        let x = from.x + dx * i / steps;
        let y = from.y + dy * i / steps;
        send(abs_input(x, y, MOUSE_EVENT_FLAGS(0)));
        pump(step_ms);
    }
    pump(60);
    send(abs_input(from.x + dx, from.y + dy, MOUSEEVENTF_LEFTUP));
    pump(300);
    unsafe {
        let _ = SetCursorPos(saved.x, saved.y);
    }
}

/// Moves the cursor (real input: the window under it gets WM_MOUSEMOVE), no button.
pub fn hover(p: POINT) {
    send(abs_input(p.x, p.y, MOUSE_EVENT_FLAGS(0)));
}

/// Total CPU time (user + kernel) of a process, in ms.
pub fn cpu_ms(pid: u32) -> Option<u64> {
    use windows::Win32::System::Threading::*;
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut c, mut e, mut k, mut u) = Default::default();
        let ok = GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u).is_ok();
        let _ = CloseHandle(p);
        let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        ok.then(|| (t(k) + t(u)) / 10_000)
    }
}

/// Screenshot of a screen rect to a PNG (debug aid, via PowerShell + System.Drawing).
pub fn screenshot(r: &RECT, path: &std::path::Path) {
    let cmd = format!(
        "Add-Type -AssemblyName System.Drawing; $b = New-Object Drawing.Bitmap({w},{h}); $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen({x},{y},0,0,$b.Size); $b.Save('{p}')",
        w = r.right - r.left,
        h = r.bottom - r.top,
        x = r.left,
        y = r.top,
        p = path.display()
    );
    let _ = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &cmd]).output();
}

pub fn click(p: POINT) {
    let mut saved = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut saved);
    }
    send(abs_input(p.x, p.y, MOUSE_EVENT_FLAGS(0)));
    pump(40);
    send(abs_input(p.x, p.y, MOUSEEVENTF_LEFTDOWN));
    pump(40);
    send(abs_input(p.x, p.y, MOUSEEVENTF_LEFTUP));
    pump(200);
    unsafe {
        let _ = SetCursorPos(saved.x, saved.y);
    }
}

fn hit_test(h: HWND, p: POINT) -> u32 {
    let lp = ((p.y as u32 & 0xFFFF) << 16) | (p.x as u32 & 0xFFFF);
    let mut res = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(
            h,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(lp as i32 as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut res),
        );
    }
    res as u32
}

/// Find a point in `h`'s title bar that answers HTCAPTION (asked to the top-level
/// window or to the child under the point) and is not covered by another window.
pub fn caption_point(h: HWND) -> Option<(POINT, bool)> {
    raise(h);
    let r = visible_rect(h);
    for dy in [14, 20, 10, 26, 32] {
        let mut x = r.right - 200;
        while x > r.left + 30 {
            let p = POINT { x, y: r.top + dy };
            let under = unsafe { WindowFromPoint(p) };
            if root(under) == h && (hit_test(h, p) == HTCAPTION || hit_test(under, p) == HTCAPTION) {
                return Some((p, true));
            }
            x -= 15;
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut x = r.left + 10;
    while x < r.right - 10 {
        let p = POINT { x, y: r.top + 14 };
        let under = unsafe { WindowFromPoint(p) };
        seen.insert(format!("{}:{}/{}", class_name(under), hit_test(h, p), hit_test(under, p)));
        x += 40;
    }
    println!("  caption_point scan (child class:top-level-hit/child-hit): {seen:?}");
    // No blind fallback: on tabbed title bars (Notepad, Explorer, Terminal, Chrome) a
    // non-HTCAPTION point is a tab, and dragging it tears the tab off.
    let p = POINT { x: (r.left + r.right) / 2, y: r.top + 12 };
    let under = unsafe { root(WindowFromPoint(p)) };
    println!(
        "  caption_point: top-centre of {} is covered by {} class={} proc={} (hittest there={})",
        hx(h),
        hx(under),
        class_name(under),
        process_name(under),
        hit_test(h, p)
    );
    None
}

/// Bring a window WE launched above other non-topmost windows without needing
/// foreground rights (TOPMOST then NOTOPMOST).
pub fn raise(h: HWND) {
    unsafe {
        let f = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, f);
        let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, f);
    }
    pump(200);
}

pub fn work_area() -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut r as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    r
}

pub fn responsive(h: HWND) -> bool {
    let mut res = 0usize;
    unsafe { SendMessageTimeoutW(h, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 2000, Some(&mut res)).0 != 0 }
}

/// Same as `drag`, but the input is injected from a helper thread while this
/// thread keeps pumping. Required when dragging a window owned by THIS thread:
/// the modal move loop runs inside our own DispatchMessage call.
pub fn drag_threaded(from: POINT, dx: i32, dy: i32, steps: i32, step_ms: u64) {
    let mut saved = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut saved);
    }
    let t = std::thread::spawn(move || {
        let s = |i: INPUT| unsafe {
            SendInput(&[i], size_of::<INPUT>() as i32);
        };
        s(abs_input(from.x, from.y, MOUSE_EVENT_FLAGS(0)));
        std::thread::sleep(Duration::from_millis(60));
        s(abs_input(from.x, from.y, MOUSEEVENTF_LEFTDOWN));
        std::thread::sleep(Duration::from_millis(80));
        for i in 1..=steps {
            s(abs_input(from.x + dx * i / steps, from.y + dy * i / steps, MOUSE_EVENT_FLAGS(0)));
            std::thread::sleep(Duration::from_millis(step_ms));
        }
        std::thread::sleep(Duration::from_millis(60));
        s(abs_input(from.x + dx, from.y + dy, MOUSEEVENTF_LEFTUP));
    });
    while !t.is_finished() {
        pump(5);
    }
    pump(300);
    unsafe {
        let _ = SetCursorPos(saved.x, saved.y);
    }
}

/// True if `a` is above `b` in the z-order.
pub fn is_above(a: HWND, b: HWND) -> bool {
    let mut cur = b;
    unsafe {
        while let Ok(prev) = GetWindow(cur, GW_HWNDPREV) {
            if prev.is_invalid() {
                break;
            }
            if prev == a {
                return true;
            }
            cur = prev;
        }
    }
    false
}
