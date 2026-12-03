//! Spike 2 (throwaway): cross-process owner + DeferWindowPos docking, measured
//! programmatically on each palette app.
//!
//! Usage:
//!   cargo run --example spike_owner            # launches the palette itself
//!   cargo run --example spike_owner -- 0x1234  # tests one existing HWND (manual use)
//!
//! Per app: (a) minimize/restore the frame, (b) z-order after clicking the frame,
//! (c) taskbar / Alt-Tab (style rule + UI Automation snapshot of the taskbar),
//! (d) follow while the frame moves (re-place in WM_WINDOWPOSCHANGED vs
//! WM_WINDOWPOSCHANGING; programmatic steps + a real SendInput drag of the frame),
//! (e) SW_HIDE then SW_SHOW, (f) restoring the original owner,
//! (g) extra: what happens to the app if the owner frame is destroyed (crash safety).
//! Only windows launched by the spike are touched (unless an HWND is passed).

#![allow(clippy::collapsible_if)]
mod common;

use std::cell::RefCell;
use std::time::Instant;

use common::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const FRAME_W: i32 = 560;
const FRAME_H: i32 = 480;
const APP_W: i32 = 520;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Off,
    Changed,
    Changing,
}

#[derive(Default, Clone, Copy)]
struct Margins {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

fn margins(h: HWND) -> Margins {
    let w = window_rect(h);
    let v = visible_rect(h);
    Margins { l: v.left - w.left, t: v.top - w.top, r: w.right - v.right, b: w.bottom - v.bottom }
}

struct Follow {
    app: HWND,
    mode: Mode,
    fm: Margins,
    am: Margins,
    calls: usize,
    in_sync: usize,
    total_us: u128,
    max_us: u128,
}

thread_local! {
    static FOLLOW: RefCell<Option<Follow>> = const { RefCell::new(None) };
}

/// Window rect the app must have so its VISIBLE bounds sit right of the frame's
/// visible bounds (DWMWA_EXTENDED_FRAME_BOUNDS compensation on both sides).
fn target_for(frame_wr: RECT, fm: Margins, am: Margins) -> RECT {
    let fv_right = frame_wr.right - fm.r;
    let fv_top = frame_wr.top + fm.t;
    let fv_bottom = frame_wr.bottom - fm.b;
    RECT { left: fv_right - am.l, top: fv_top - am.t, right: fv_right + APP_W + am.r, bottom: fv_bottom + am.b }
}

fn defer_move(app: HWND, r: RECT) {
    unsafe {
        if let Ok(hdwp) = BeginDeferWindowPos(1) {
            if let Ok(hdwp) = DeferWindowPos(
                hdwp,
                app,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            ) {
                let _ = EndDeferWindowPos(hdwp);
            }
        }
    }
}

fn same_pos(a: &RECT, b: &RECT) -> bool {
    (a.left - b.left).abs() <= 1 && (a.top - b.top).abs() <= 1
}

fn follow_to(frame_wr: RECT) {
    let Some((app, fm, am)) = FOLLOW.with_borrow(|f| f.as_ref().map(|f| (f.app, f.fm, f.am))) else {
        return;
    };
    let target = target_for(frame_wr, fm, am);
    let t0 = Instant::now();
    defer_move(app, target);
    let us = t0.elapsed().as_micros();
    let ok = same_pos(&window_rect(app), &target);
    FOLLOW.with_borrow_mut(|f| {
        if let Some(f) = f {
            f.calls += 1;
            f.in_sync += ok as usize;
            f.total_us += us;
            f.max_us = f.max_us.max(us);
        }
    });
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGING || msg == WM_WINDOWPOSCHANGED {
        let mode = FOLLOW.with_borrow(|f| f.as_ref().map(|f| f.mode).unwrap_or(Mode::Off));
        let pos = unsafe { &*(lp.0 as *const WINDOWPOS) };
        let moving = (pos.flags & SWP_NOMOVE).0 == 0 || (pos.flags & SWP_NOSIZE).0 == 0;
        if msg == WM_WINDOWPOSCHANGING && mode == Mode::Changing && moving {
            let cur = window_rect(h);
            let (x, y) = if (pos.flags & SWP_NOMOVE).0 == 0 { (pos.x, pos.y) } else { (cur.left, cur.top) };
            let (cx, cy) = if (pos.flags & SWP_NOSIZE).0 == 0 {
                (pos.cx, pos.cy)
            } else {
                (cur.right - cur.left, cur.bottom - cur.top)
            };
            if x > -30000 {
                follow_to(RECT { left: x, top: y, right: x + cx, bottom: y + cy });
            }
        } else if msg == WM_WINDOWPOSCHANGED && mode == Mode::Changed && moving {
            let r = window_rect(h);
            if r.left > -30000 {
                follow_to(r);
            }
        }
    }
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

fn create_frame(title: PCWSTR) -> HWND {
    unsafe {
        let class = w!("DockSpikeFrame");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_APPWORKSPACE.0 + 1) as usize as *mut _),
            ..Default::default()
        };
        RegisterClassW(&wc); // fails harmlessly on the 2nd call
        let wa = work_area();
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            title,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            wa.left + 40,
            wa.top + 40,
            FRAME_W,
            FRAME_H,
            None,
            None,
            None,
            None,
        )
        .expect("CreateWindowExW");
        pump(300);
        h
    }
}

fn owner_of(h: HWND) -> HWND {
    unsafe { GetWindow(h, GW_OWNER).unwrap_or_default() }
}

fn set_owner(app: HWND, owner: HWND) -> bool {
    unsafe {
        SetLastError(WIN32_ERROR(0));
        let prev = SetWindowLongPtrW(app, GWLP_HWNDPARENT, owner.0 as isize);
        let err = GetLastError();
        if prev == 0 && err.0 != 0 {
            println!("  SetWindowLongPtrW(GWLP_HWNDPARENT) failed: {err:?}");
        }
    }
    owner_of(app) == owner
}

fn taskbar_buttons(uia: &IUIAutomation) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) else {
            return out;
        };
        let Ok(el) = uia.ElementFromHandle(tray) else {
            return out;
        };
        let Ok(cond) = uia.CreateTrueCondition() else {
            return out;
        };
        let Ok(arr) = el.FindAll(TreeScope_Descendants, &cond) else {
            return out;
        };
        for i in 0..arr.Length().unwrap_or(0) {
            if let Ok(e) = arr.GetElement(i) {
                if e.CurrentControlType().map(|t| t == UIA_ButtonControlTypeId).unwrap_or(false) {
                    out.push(e.CurrentName().map(|b| String::from_utf16_lossy(&b)).unwrap_or_default());
                }
            }
        }
    }
    // Keep only running-app buttons ("<app> - N fenêtre(s) en cours d'exécution");
    // the clock / battery buttons change on their own.
    out.retain(|n| n.contains("fenêtre") || n.to_lowercase().contains("window"));
    out.sort();
    out
}

/// Multiset difference, rendered as "-removed / +added".
fn diff(before: &[String], after: &[String]) -> String {
    let mut a = after.to_vec();
    let mut removed = Vec::new();
    for b in before {
        if let Some(i) = a.iter().position(|x| x == b) {
            a.remove(i);
        } else {
            removed.push(b.clone());
        }
    }
    if removed.is_empty() && a.is_empty() { "(no change)".into() } else { format!("-{removed:?} +{a:?}") }
}

#[derive(Default)]
struct Res {
    name: String,
    class: String,
    owner_set: bool,
    a: Option<bool>,
    a_note: String,
    b: Option<bool>,
    b_note: String,
    c: Option<bool>,
    c_note: String,
    d_changed: String,
    d_changing: String,
    d_drag_changed: String,
    d_drag_changing: String,
    lag_changed: String,
    lag_changing: String,
    e: Option<bool>,
    e_note: String,
    f: Option<bool>,
    f_note: String,
    g_note: String,
}

/// Real lag measurement for (d): while the frame is dragged by its caption with
/// SendInput (modal move loop), a separate thread samples GetWindowRect of the
/// frame AND the app as fast as it can (spin, ~0.1-0.3 ms). A sample is
/// "diverged" when the app's offset to the frame differs from the docked offset.
/// Returns (summary, diverged %, p95 episode ms, max episode ms).
fn lag_run(frame: HWND, app: HWND, mode: Mode, runs: i32) -> (String, f64, f64, f64) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let fm = margins(frame);
    let am = margins(app);
    let wa = work_area();
    let mut total = 0usize;
    let mut diverged = 0usize;
    let mut episodes: Vec<f64> = Vec::new();
    let mut calls = 0usize;
    for _ in 0..runs {
        unsafe {
            let _ =
                SetWindowPos(frame, None, wa.left + 40, wa.top + 40, FRAME_W, FRAME_H, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        defer_move(app, target_for(window_rect(frame), fm, am));
        pump(300);
        let (f0, a0) = (window_rect(frame), window_rect(app));
        let (dx0, dy0) = (a0.left - f0.right, a0.top - f0.top);
        FOLLOW
            .with_borrow_mut(|f| *f = Some(Follow { app, mode, fm, am, calls: 0, in_sync: 0, total_us: 0, max_us: 0 }));
        let stop = Arc::new(AtomicBool::new(false));
        let (fh, ah) = (frame.0 as isize, app.0 as isize);
        let st = stop.clone();
        let sampler = std::thread::spawn(move || {
            let (frame, app) = (HWND(fh as *mut _), HWND(ah as *mut _));
            let t0 = Instant::now();
            let mut samples: Vec<(f64, bool, bool)> = Vec::with_capacity(20000); // (ms, diverged, frame moved)
            let mut next = 0.0f64;
            while !st.load(Ordering::Relaxed) {
                let now = t0.elapsed().as_secs_f64() * 1000.0;
                if now < next {
                    std::hint::spin_loop();
                    continue;
                }
                next = now + 0.25;
                let f = window_rect(frame);
                let a = window_rect(app);
                let d = (a.left - f.right - dx0).abs() > 1 || (a.top - f.top - dy0).abs() > 1;
                samples.push((now, d, f.left != f0.left || f.top != f0.top));
            }
            samples
        });
        let fv = visible_rect(frame);
        let p = POINT { x: (fv.left + fv.right) / 2, y: fv.top + 15 };
        drag_threaded(p, 320, 60, 30, 8);
        stop.store(true, Ordering::Relaxed);
        let samples = sampler.join().unwrap();
        calls += FOLLOW.with_borrow_mut(|f| f.take()).map(|f| f.calls).unwrap_or(0);
        // Only count from the first frame move on (before that nothing moves).
        let start = samples.iter().position(|s| s.2).unwrap_or(samples.len());
        let mut ep_start: Option<f64> = None;
        for s in &samples[start..] {
            total += 1;
            if s.1 {
                diverged += 1;
                if ep_start.is_none() {
                    ep_start = Some(s.0);
                }
            } else if let Some(b) = ep_start.take() {
                episodes.push(s.0 - b);
            }
        }
        if let (Some(b), Some(last)) = (ep_start, samples.last()) {
            episodes.push(last.0 - b);
        }
    }
    episodes.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = if total > 0 { 100.0 * diverged as f64 / total as f64 } else { 0.0 };
    let p95 =
        if episodes.is_empty() { 0.0 } else { episodes[((episodes.len() as f64 * 0.95).ceil() as usize).max(1) - 1] };
    let max = episodes.last().copied().unwrap_or(0.0);
    let med = if episodes.is_empty() { 0.0 } else { episodes[episodes.len() / 2] };
    let s = format!(
        "{runs} drags, {calls} re-placements, {total} samples, diverged {diverged} ({pct:.2}%), {} episodes, median {med:.2} ms, p95 {p95:.2} ms, max {max:.2} ms",
        episodes.len()
    );
    (s, pct, p95, max)
}

fn follow_run(frame: HWND, app: HWND, mode: Mode, drag: bool) -> String {
    let fm = margins(frame);
    let am = margins(app);
    let wa = work_area();
    // Reset frame and app to the start layout.
    unsafe {
        let _ = SetWindowPos(frame, None, wa.left + 40, wa.top + 40, FRAME_W, FRAME_H, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    defer_move(app, target_for(window_rect(frame), fm, am));
    pump(300);
    FOLLOW.with_borrow_mut(|f| *f = Some(Follow { app, mode, fm, am, calls: 0, in_sync: 0, total_us: 0, max_us: 0 }));
    let mut post_ok = 0;
    let mut post_n = 0;
    let t0 = Instant::now();
    if drag {
        let fv = visible_rect(frame);
        let p = POINT { x: (fv.left + fv.right) / 2, y: fv.top + 15 };
        drag_threaded(p, 320, 60, 30, 8);
    } else {
        // "Fast" programmatic move: 40 steps of 12 px, ~8 ms apart.
        for i in 1..=40 {
            unsafe {
                let _ = SetWindowPos(
                    frame,
                    None,
                    wa.left + 40 + i * 12,
                    wa.top + 40 + i * 2,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            post_n += 1;
            post_ok += same_pos(&window_rect(app), &target_for(window_rect(frame), fm, am)) as i32;
            pump(8);
        }
    }
    let elapsed = t0.elapsed().as_millis();
    pump(300);
    let final_ok = same_pos(&window_rect(app), &target_for(window_rect(frame), fm, am));
    let f = FOLLOW.with_borrow_mut(|f| f.take()).unwrap();
    let avg = if f.calls > 0 { f.total_us / f.calls as u128 } else { 0 };
    let mut s = format!(
        "{} re-placements, app in sync right after DeferWindowPos {}/{}, avg {} µs, max {} µs",
        f.calls, f.in_sync, f.calls, avg, f.max_us
    );
    if !drag {
        s += &format!(", in sync after each frame step {post_ok}/{post_n}");
    }
    s += &format!(", final {}, total {elapsed} ms", if final_ok { "OK" } else { "OFF" });
    s
}

fn test_app(uia: &IUIAutomation, name: &str, app: HWND) -> Res {
    let mut r = Res { name: name.into(), class: class_name(app), ..Default::default() };
    let orig_owner = owner_of(app);
    let orig_rect = window_rect(app);
    let ex = unsafe { WINDOW_EX_STYLE(GetWindowLongPtrW(app, GWL_EXSTYLE) as u32) };
    println!("TEST {name} hwnd={} orig_owner={} exstyle={:#x}", hx(app), hx(orig_owner), ex.0);

    let frame = create_frame(w!("DockSpike frame"));
    let tb0 = taskbar_buttons(uia);

    // Own + place beside the frame.
    r.owner_set = set_owner(app, frame);
    defer_move(app, target_for(window_rect(frame), margins(frame), margins(app)));
    pump(1200);
    println!("  owner set: {} (GW_OWNER={})", r.owner_set, hx(owner_of(app)));
    if !r.owner_set {
        r.a_note = "owner could not be set".into();
    }

    // (c) taskbar / Alt-Tab
    let tb1 = taskbar_buttons(uia);
    let appwindow = (ex & WS_EX_APPWINDOW).0 != 0;
    let tb_diff_own = diff(&tb0, &tb1);
    println!("  (c) WS_EX_APPWINDOW={appwindow} taskbar diff after owning: {tb_diff_own}");

    // (a) minimize / restore the frame
    unsafe {
        let _ = ShowWindow(frame, SW_MINIMIZE);
    }
    pump(800);
    let vis_min = unsafe { IsWindowVisible(app).as_bool() };
    let cloak_min = is_cloaked(app);
    unsafe {
        let _ = ShowWindow(frame, SW_RESTORE);
    }
    pump(800);
    let vis_rest = unsafe { IsWindowVisible(app).as_bool() };
    let iconic_rest = unsafe { IsIconic(app).as_bool() };
    let cloak_rest = is_cloaked(app);
    r.a = Some(r.owner_set && !vis_min && vis_rest && !iconic_rest && !cloak_rest);
    r.a_note = format!(
        "frame minimized → app visible={vis_min} cloaked={cloak_min}; restored → visible={vis_rest} iconic={iconic_rest} cloaked={cloak_rest}"
    );
    println!("  (a) {}", r.a_note);

    // (b) z-order after clicking the frame
    let fv = visible_rect(frame);
    let p = POINT { x: (fv.left + fv.right) / 2, y: (fv.top + fv.bottom) / 2 };
    if unsafe { root(WindowFromPoint(p)) } == frame {
        click(p);
        pump(400);
        let fg = unsafe { GetForegroundWindow() };
        let above = is_above(app, frame);
        let just_above = unsafe { GetWindow(frame, GW_HWNDPREV).unwrap_or_default() };
        r.b = Some(above);
        r.b_note = format!(
            "foreground is frame={}, app above frame={above}, window right above frame={} ({})",
            fg == frame,
            hx(just_above),
            class_name(just_above)
        );
    } else {
        r.b_note = "frame centre covered, could not click".into();
    }
    println!("  (b) {}", r.b_note);

    // (d) follow
    r.d_changed = follow_run(frame, app, Mode::Changed, false);
    r.d_changing = follow_run(frame, app, Mode::Changing, false);
    r.d_drag_changed = follow_run(frame, app, Mode::Changed, true);
    r.d_drag_changing = follow_run(frame, app, Mode::Changing, true);
    println!("  (d) CHANGED  steps: {}", r.d_changed);
    println!("  (d) CHANGING steps: {}", r.d_changing);
    println!("  (d) CHANGED  drag : {}", r.d_drag_changed);
    println!("  (d) CHANGING drag : {}", r.d_drag_changing);
    if std::env::var_os("SPIKE_LAG").is_some() {
        r.lag_changed = lag_run(frame, app, Mode::Changed, 3).0;
        r.lag_changing = lag_run(frame, app, Mode::Changing, 3).0;
        println!("  (d) LAG CHANGED : {}", r.lag_changed);
        println!("  (d) LAG CHANGING: {}", r.lag_changing);
    }

    // (e) SW_HIDE then SW_SHOW
    let rect_before = window_rect(app);
    let core_before =
        unsafe { FindWindowExW(Some(app), None, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null()).is_ok() };
    unsafe {
        let _ = ShowWindow(app, SW_HIDE);
    }
    pump(700);
    let hidden = unsafe { !IsWindowVisible(app).as_bool() };
    let tb_hidden = taskbar_buttons(uia);
    unsafe {
        let _ = ShowWindow(app, SW_SHOW);
    }
    pump(1200);
    let vis = unsafe { IsWindowVisible(app).as_bool() };
    let cloaked = is_cloaked(app);
    let resp = responsive(app);
    let rect_same = window_rect(app) == rect_before;
    let still_owned = owner_of(app) == frame || !r.owner_set; // n/a if it could never be owned
    let core_after =
        unsafe { FindWindowExW(Some(app), None, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null()).is_ok() };
    let tb2 = taskbar_buttons(uia);
    r.e = Some(hidden && vis && !cloaked && resp && rect_same && still_owned && core_after == core_before);
    r.e_note = format!(
        "hidden={hidden}; after SW_SHOW visible={vis} cloaked={cloaked} responsive={resp} rect unchanged={rect_same} still owned={still_owned} CoreWindow child before/after={core_before}/{core_after}"
    );
    println!("  (e) {}", r.e_note);
    let tb_diff_hidden = diff(&tb0, &tb_hidden);
    let tb_diff_show = diff(&tb0, &tb2);
    println!("  (c) taskbar diff while hidden: {tb_diff_hidden}; after hide+show while owned: {tb_diff_show}");
    let removed_now = tb_diff_own != "(no change)";
    let removed_after_cycle = tb_diff_show != "(no change)";
    r.c = Some(r.owner_set && !appwindow && (removed_now || removed_after_cycle));
    r.c_note =
        format!("WS_EX_APPWINDOW={appwindow}; taskbar after owning: {tb_diff_own}; after hide+show: {tb_diff_show}");

    // (f) restore original owner + rect
    let restored = set_owner(app, orig_owner);
    unsafe {
        let _ = SetWindowPos(
            app,
            None,
            orig_rect.left,
            orig_rect.top,
            orig_rect.right - orig_rect.left,
            orig_rect.bottom - orig_rect.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    pump(1200);
    let tb3 = taskbar_buttons(uia);
    let back_in_tb = diff(&tb0, &tb3);
    let mut f_note = format!(
        "GW_OWNER back to {} ({restored}); rect restored={}; taskbar vs before owning: {back_in_tb}",
        hx(owner_of(app)),
        window_rect(app) == orig_rect
    );
    if back_in_tb != "(no change)" {
        unsafe {
            let _ = ShowWindow(app, SW_HIDE);
        }
        pump(500);
        unsafe {
            let _ = ShowWindow(app, SW_SHOWNA);
        }
        pump(1200);
        f_note += &format!("; after an extra hide+show: {}", diff(&tb0, &taskbar_buttons(uia)));
    }
    r.f = Some(restored);
    r.f_note = f_note;
    println!("  (f) {}", r.f_note);

    unsafe {
        let _ = DestroyWindow(frame);
    }
    pump(300);

    // (g) crash safety: owner destroyed while still owning the app.
    let frame2 = create_frame(w!("DockSpike frame (destroy test)"));
    if set_owner(app, frame2) {
        unsafe {
            let _ = DestroyWindow(frame2);
        }
        pump(1500);
        let alive = unsafe { IsWindow(Some(app)).as_bool() };
        let vis = alive && unsafe { IsWindowVisible(app).as_bool() };
        r.g_note = format!(
            "app alive={alive} visible={vis} GW_OWNER={} after its owner frame was destroyed",
            hx(owner_of(app))
        );
        if alive {
            set_owner(app, orig_owner);
            pump(800);
            let before_cycle = diff(&tb0, &taskbar_buttons(uia));
            // Same as (f): a hide/show cycle brings the taskbar button back.
            unsafe {
                let _ = ShowWindow(app, SW_HIDE);
            }
            pump(500);
            unsafe {
                let _ = ShowWindow(app, SW_SHOWNA);
            }
            pump(1200);
            r.g_note += &format!(
                "; owner restored, taskbar vs before owning: {before_cycle}; after hide+show: {}",
                diff(&tb0, &taskbar_buttons(uia))
            );
        }
    } else {
        unsafe {
            let _ = DestroyWindow(frame2);
        }
        r.g_note = "owner could not be set".into();
    }
    println!("  (g) {}", r.g_note);
    r
}

fn mark(b: Option<bool>) -> &'static str {
    match b {
        Some(true) => "✅",
        Some(false) => "❌",
        None => "—",
    }
}

fn main() {
    init_dpi();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let uia: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.expect("CUIAutomation");

    let mut results = Vec::new();
    let arg = std::env::args().nth(1);
    if let Some(a) = arg {
        let v = isize::from_str_radix(a.trim_start_matches("0x"), 16).expect("HWND in hex");
        let h = HWND(v as *mut _);
        results.push(test_app(&uia, "manual", h));
    } else {
        for spec in palette() {
            let Some(app) = launch(&spec) else { continue };
            results.push(test_app(&uia, app.name, app.hwnd));
            close(&app);
        }
    }

    println!(
        "\n| App | owner set | (a) min/restore | (b) z-order | (c) taskbar/Alt-Tab | (e) hide/show | (f) owner restored |"
    );
    println!("|---|---|---|---|---|---|---|");
    for r in &results {
        println!(
            "| {} ({}) | {} | {} | {} | {} | {} | {} |",
            r.name,
            r.class,
            mark(Some(r.owner_set)),
            mark(r.a),
            mark(r.b),
            mark(r.c),
            mark(r.e),
            mark(r.f)
        );
    }
    println!("\nNotes:");
    for r in &results {
        println!(
            "- {}:\n  a: {}\n  b: {}\n  c: {}\n  d CHANGED steps: {}\n  d CHANGING steps: {}\n  d CHANGED drag: {}\n  d CHANGING drag: {}\n  d LAG CHANGED: {}\n  d LAG CHANGING: {}\n  e: {}\n  f: {}\n  g: {}",
            r.name,
            r.a_note,
            r.b_note,
            r.c_note,
            r.d_changed,
            r.d_changing,
            r.d_drag_changed,
            r.d_drag_changing,
            r.lag_changed,
            r.lag_changing,
            r.e_note,
            r.f_note,
            r.g_note
        );
    }
    let fails = |f: &dyn Fn(&Res) -> Option<bool>| results.iter().filter(|r| f(r) == Some(false)).count();
    let abc = results.iter().filter(|r| r.a == Some(false) || r.b == Some(false) || r.c == Some(false)).count();
    println!(
        "\nfails: a={} b={} c={} (apps failing any of a/b/c: {abc}) e={} f={}",
        fails(&|r| r.a),
        fails(&|r| r.b),
        fails(&|r| r.c),
        fails(&|r| r.e),
        fails(&|r| r.f)
    );
    println!(
        "OWNER_MODE suggestion: {}; HIDE_MODE suggestion: {}",
        if abc >= 2 { "Manual" } else { "Native" },
        if fails(&|r| r.e) >= 1 { "OffScreen" } else { "ShowHide" }
    );
}
