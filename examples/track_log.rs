//! Manual check of the Win32 layer (task 6): logs the `TrackEvent`s of a Notepad
//! window that this example launches itself, while a title-bar drag is simulated
//! with SendInput, then exercises `Win32Ops` and `read_attrs` on that same window.
//!
//! Usage: `cargo run --example track_log`
//! Only the Notepad window launched here is touched; it is closed at the end.
//! Other top-level windows are only READ (attributes summary).

mod common;

// The engine is a binary crate: pull the modules in by path.
#[path = "../src/candidate.rs"]
mod candidate;
#[path = "../src/config.rs"]
mod config;
#[path = "../src/controller.rs"]
mod controller;
#[path = "../src/framehit.rs"]
mod framehit;
#[path = "../src/guides.rs"]
mod guides;
#[path = "../src/layout.rs"]
mod layout;
#[path = "../src/safety.rs"]
mod safety;
#[path = "../src/geom.rs"]
mod geom;
#[path = "../src/ops.rs"]
mod ops;
#[path = "../src/win/mod.rs"]
mod win;

use std::cell::{Cell, RefCell};
use std::time::Instant;

use common::*;
use geom::Rect;
use ops::{Hwnd, WindowOps};
use win::attrs::read_attrs;
use win::ops_win32::{Win32Ops, frame_bounds, window_rect as rect_of};
use win::tracker::{TrackEvent, WM_TRACK, drain_events, start_tracker};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_RETURN, VK_RIGHT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

thread_local! {
    static TARGET: Cell<Hwnd> = const { Cell::new(0) };
    static T0: Cell<Option<Instant>> = const { Cell::new(None) };
    static LOG: RefCell<Vec<TrackEvent>> = const { RefCell::new(Vec::new()) };
    static OTHERS: Cell<usize> = const { Cell::new(0) };
}

fn ev_hwnd(e: &TrackEvent) -> Hwnd {
    match *e {
        TrackEvent::DragStart(h)
        | TrackEvent::DragEnd(h)
        | TrackEvent::Moved(h)
        | TrackEvent::Destroyed(h)
        | TrackEvent::TitleChanged(h)
        | TrackEvent::Minimized(h)
        | TrackEvent::Foreground(h) => h,
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TRACK {
        let target = TARGET.get();
        let ms = T0.get().map(|t| t.elapsed().as_millis()).unwrap_or(0);
        for e in drain_events() {
            if target != 0 && ev_hwnd(&e) == target {
                println!("  [{ms:>6} ms] {e:?}");
                LOG.with_borrow_mut(|l| l.push(e));
            } else {
                OTHERS.set(OTHERS.get() + 1);
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

fn create_frame() -> HWND {
    unsafe {
        let class = w!("TrackLogFrame");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        // Hidden top-level popup: WM_TRACK target and owner for the set_owner check.
        CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("track_log"), WS_POPUP, 0, 0, 10, 10, None, None, None, None)
            .expect("CreateWindowExW")
    }
}

fn check(results: &mut Vec<(String, bool)>, name: &str, ok: bool, detail: String) {
    println!("{} {name}: {detail}", if ok { "PASS" } else { "FAIL" });
    results.push((name.to_string(), ok));
}

fn take_log() -> Vec<TrackEvent> {
    LOG.with_borrow_mut(std::mem::take)
}

fn near(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() <= 1 && (a.y - b.y).abs() <= 1 && (a.w - b.w).abs() <= 1 && (a.h - b.h).abs() <= 1
}

/// Native move-size loop driven by posted keys (works without input access).
fn keyboard_move(app: HWND) {
    unsafe {
        let _ = PostMessageW(Some(app), WM_SYSCOMMAND, WPARAM(SC_MOVE as usize), LPARAM(0));
    }
    pump(300);
    for _ in 0..8 {
        unsafe {
            let _ = PostMessageW(Some(app), WM_KEYDOWN, WPARAM(VK_RIGHT.0 as usize), LPARAM(1));
            let _ = PostMessageW(Some(app), WM_KEYUP, WPARAM(VK_RIGHT.0 as usize), LPARAM(0xC000_0001u32 as isize));
        }
        pump(40);
    }
    unsafe {
        let _ = PostMessageW(Some(app), WM_KEYDOWN, WPARAM(VK_RETURN.0 as usize), LPARAM(1));
        let _ = PostMessageW(Some(app), WM_KEYUP, WPARAM(VK_RETURN.0 as usize), LPARAM(0xC000_0001u32 as isize));
    }
    pump(500);
}

fn check_drag(results: &mut Vec<(String, bool)>, h: Hwnd, log: &[TrackEvent], how: &str) {
    let start = log.iter().position(|e| *e == TrackEvent::DragStart(h));
    let end = log.iter().position(|e| *e == TrackEvent::DragEnd(h));
    let moved_between = match (start, end) {
        (Some(s), Some(e)) if s < e => log[s..e].iter().filter(|x| **x == TrackEvent::Moved(h)).count(),
        _ => 0,
    };
    check(
        results,
        &format!("{how} logs DragStart, Moved*, DragEnd"),
        start.is_some() && end.is_some() && moved_between > 0,
        format!("start={start:?} end={end:?} moved_between={moved_between}"),
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 3 && args[1] == "--settext" {
        let h: Hwnd = args[2].parse().unwrap();
        unsafe {
            let _ = SetWindowTextW(HWND(h as *mut _), w!("track_log title test"));
        }
        return;
    }
    init_dpi();
    let frame = create_frame();
    let fh = frame.0 as Hwnd;
    let tracker = start_tracker(frame);
    assert!(tracker.is_ok(), "SetWinEventHook failed");
    T0.set(Some(Instant::now()));
    let mut results = Vec::new();

    // Read-only attribute survey of the existing top-level windows.
    let our_pid = std::process::id();
    let mut cands = Vec::new();
    let mut inacc = Vec::new();
    for h in top_windows() {
        let a = read_attrs(h.0 as Hwnd, our_pid);
        if a.visible && !a.cloaked && a.has_caption && a.inaccessible {
            inacc.push(format!("{}({})", a.class, process_name(h)));
        }
        if candidate::is_dock_candidate(&a) {
            cands.push(format!("{}({})", a.class, process_name(h)));
        }
    }
    println!("SURVEY candidates={} {:?}", cands.len(), cands);
    println!("SURVEY visible captioned but inaccessible={} {:?}", inacc.len(), inacc);

    let spec = Spec { name: "Notepad", cmd: vec!["notepad.exe".into()], class: "Notepad", title_contains: None };
    let Some(app) = launch(&spec) else {
        println!("FAIL could not launch Notepad");
        std::process::exit(1);
    };
    let h = app.hwnd.0 as Hwnd;
    TARGET.set(h);
    pump(300);
    take_log();

    // --- read_attrs ------------------------------------------------------------
    let a = read_attrs(h, our_pid);
    check(
        &mut results,
        "read_attrs(notepad) is candidate",
        candidate::is_dock_candidate(&a),
        format!("{a:?}"),
    );
    let ours = read_attrs(fh, our_pid);
    check(&mut results, "read_attrs(our frame).is_ours", ours.is_ours, format!("{ours:?}"));

    // --- tracker: simulated title-bar drag -----------------------------------
    println!("TRACKER drag (events of hwnd {}):", hx(app.hwnd));
    match caption_point(app.hwnd) {
        None => {
            // Locked session / covered title bar: SendInput cannot drag. Drive the same
            // native move-size loop from the keyboard instead (SC_MOVE + arrows + Enter).
            println!("  no HTCAPTION point: falling back to WM_SYSCOMMAND SC_MOVE + keyboard");
            take_log();
            keyboard_move(app.hwnd);
            let log = take_log();
            check_drag(&mut results, h, &log, "keyboard move loop");
        }
        Some((p, _)) => {
            take_log();
            drag(p, 120, 40, 12, 20);
            pump(500);
            let log = take_log();
            check_drag(&mut results, h, &log, "SendInput title-bar drag");
        }
    }

    // --- tracker: title change -----------------------------------------------
    let t_before = title(app.hwnd);
    // From a child process: WINEVENT_SKIPOWNPROCESS drops events our own process causes.
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--settext", &h.to_string()])
        .spawn();
    if let Ok(mut c) = child {
        while matches!(c.try_wait(), Ok(None)) {
            pump(20);
        }
    }
    pump(300);
    let t_after = title(app.hwnd);
    let log = take_log();
    check(
        &mut results,
        "SetWindowText logs TitleChanged",
        log.contains(&TrackEvent::TitleChanged(h)),
        format!("{} events, title {t_before:?} -> {t_after:?}", log.len()),
    );

    // --- Win32Ops ----------------------------------------------------------------
    let mut ops = Win32Ops::new(fh, config::HIDE_MODE);
    let target = Rect::new(200, 150, 700, 500);
    ops.place(&[(h, target)]);
    pump(200);
    let vis = frame_bounds(h).unwrap_or_default();
    check(&mut results, "place: visible bounds == target", near(vis, target), format!("{vis:?} vs {target:?}"));
    take_log();

    ops.set_visible(h, false);
    pump(200);
    let hidden = unsafe { !IsWindowVisible(app.hwnd).as_bool() };
    ops.set_visible(h, true);
    pump(200);
    let shown = unsafe { IsWindowVisible(app.hwnd).as_bool() };
    check(&mut results, "set_visible ShowHide", hidden && shown, format!("hidden={hidden} shown={shown}"));

    let mut off = Win32Ops::new(fh, config::HideMode::OffScreen);
    let before = rect_of(h).unwrap_or_default();
    off.set_visible(h, false);
    pump(200);
    let parked = rect_of(h).unwrap_or_default();
    let target2 = Rect::new(240, 180, 640, 460);
    off.place(&[(h, target2)]); // parked: only remembered
    let still_parked = rect_of(h).unwrap_or_default();
    off.set_visible(h, true);
    pump(200);
    let back = frame_bounds(h).unwrap_or_default();
    check(
        &mut results,
        "set_visible OffScreen (+place while parked)",
        parked.x == -32000 && still_parked.x == -32000 && near(back, target2),
        format!("before={before:?} parked={parked:?} back(visible)={back:?} want {target2:?}"),
    );

    let set = ops.set_owner(h, Some(fh));
    let owned = ops.owner(h);
    let unset = ops.set_owner(h, None);
    pump(200);
    let after = ops.owner(h);
    let vis_after = unsafe { IsWindowVisible(app.hwnd).as_bool() };
    check(
        &mut results,
        "set_owner frame then None",
        set.is_ok() && owned == Some(fh) && unset.is_ok() && after.is_none() && vis_after,
        format!("set={set:?} owner={owned:?} unset={unset:?} owner_after={after:?} visible={vis_after}"),
    );

    unsafe {
        let _ = ShowWindow(app.hwnd, SW_MAXIMIZE);
    }
    pump(300);
    let was_zoomed = unsafe { IsZoomed(app.hwnd).as_bool() };
    ops.restore_if_minmax(h);
    pump(300);
    let zoomed = unsafe { IsZoomed(app.hwnd).as_bool() };
    unsafe {
        let _ = ShowWindow(app.hwnd, SW_SHOWMINNOACTIVE);
    }
    pump(300);
    let was_iconic = unsafe { IsIconic(app.hwnd).as_bool() };
    ops.restore_if_minmax(h);
    pump(300);
    let iconic = unsafe { IsIconic(app.hwnd).as_bool() };
    check(
        &mut results,
        "restore_if_minmax",
        was_zoomed && !zoomed && was_iconic && !iconic,
        format!("zoomed {was_zoomed}->{zoomed} iconic {was_iconic}->{iconic}"),
    );

    ops.set_tool_window(h, true);
    let ex_on = unsafe { GetWindowLongPtrW(app.hwnd, GWL_EXSTYLE) } & WS_EX_TOOLWINDOW.0 as isize != 0;
    ops.set_tool_window(h, false);
    let ex_off = unsafe { GetWindowLongPtrW(app.hwnd, GWL_EXSTYLE) } & WS_EX_TOOLWINDOW.0 as isize != 0;
    check(&mut results, "set_tool_window on/off", ex_on && !ex_off, format!("on={ex_on} off={ex_off}"));
    pump(200);
    take_log();

    // --- post_close + Destroyed -----------------------------------------------
    ops.post_close(h);
    for _ in 0..40 {
        if !ops.is_alive(h) {
            break;
        }
        pump(250);
    }
    pump(300);
    let log = take_log();
    let alive = ops.is_alive(h);
    check(
        &mut results,
        "post_close -> Destroyed",
        !alive && log.contains(&TrackEvent::Destroyed(h)),
        format!("alive={alive} events={log:?}"),
    );
    if alive {
        close(&app);
    }

    drop(tracker);
    println!("({} events of other windows ignored)", OTHERS.get());
    let failed: Vec<_> = results.iter().filter(|(_, ok)| !ok).map(|(n, _)| n.as_str()).collect();
    println!("\nSUMMARY {}/{} passed{}", results.len() - failed.len(), results.len(), if failed.is_empty() {
        String::new()
    } else {
        format!(", failed: {failed:?}")
    });
    if !failed.is_empty() {
        std::process::exit(1);
    }
}
