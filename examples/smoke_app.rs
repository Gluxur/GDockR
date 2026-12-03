//! Automated smoke test of the real app (no human hands).
//!
//! Usage: cargo build --release --examples, then
//!        cargo run --release --example smoke_app [-- path\to\gdockr.exe]
//! (default: target\release\gdockr.exe; env SMOKE_ONLY=E runs part E alone)
//!
//! Only touches windows it creates: one throwaway "Dummy" window (examples/dummy_win.rs,
//! its own process, launched here) and one test window owned by this process. Refuses to run if GDockR is already running.
//!
//! Part A — dock + shutdown: Dummy dragged by its caption onto the Root guide, the
//!   test window dragged onto the centre guide of the same group (2 tabs: Dummy hidden).
//!   WM_CLOSE to the frame must close both and leave an empty journal.
//! Part B — crash rescue: same docking, the app is killed (taskkill /F), then restarted:
//!   both windows must be ownerless and visible again, journal empty.
//! Part D — tab drag out of the strip (frame mouse capture path): Dummy's tab
//!   (inactive) is pressed and dragged off the frame's strip and dropped away from any
//!   guide: Dummy must be undocked (ownerless, visible), the test window stays docked.
//! Part E — auto-hide: Dummy docked alone, its group's pin clicked (Dummy hidden,
//!   collapsed into a band on the nearest edge), band tab clicked (Dummy shown inside
//!   the panel area), click elsewhere in the frame (hidden again), panel reopened and its
//!   header popup's pin clicked (Dummy visible and docked), frame closed (Dummy
//!   closed, journal empty). Every position is derived from the frame client rect and
//!   the layout constants (strip 30, pin 16 @ 4 from the right, band 24, band tab 160,
//!   panel = 80 % of the inner width for a group that filled the client, in DIP).
//! Part F — minimized frame + close: Dummy and a STUBBORN test window (ignores
//!   WM_CLOSE) are docked, the frame is minimized (its owned windows are then hidden by
//!   the system), then WM_CLOSE is posted to the frame: within 12 s Dummy must be closed
//!   or visible, the stubborn window must be released ownerless AND visible, journal empty.
//! Part G — minimized frame + kill: same docking, frame minimized, taskkill /F, restart:
//!   both windows ownerless and visible (never alive-and-invisible), journal empty.
//! Part H — startup rescue without any input (runs even on a locked session): Dummy
//!   is given a minimized owner window of THIS process (so the system hides it, as with a
//!   minimized frame), a journal naming it (with its real identity) is written, plus an
//!   entry for a second test window with a WRONG pid (HWND-reuse case). Starting the app
//!   must make Dummy ownerless + visible and leave the mismatching window untouched.
//! Part R — box resize by a docked window's own edge: two Dummies docked side by side
//!   (Root, then the right frame-edge guide). The 6 DIP splitter gap between them is
//!   covered by the right Dummy's invisible resize border (WM_NCHITTEST = HTLEFT there),
//!   so the user grabs the window, not the frame splitter. That border is dragged 80 px
//!   to the left by SendInput: the left Dummy must shrink by ~80 px (box resized, VS
//!   behaviour), the right one grow, both still docked; frame closed, journal empty.
//! Parts whose docking drag cannot run (no caption reachable, e.g. locked session) are
//! counted as SKIPPED and the run ends INCONCLUSIVE instead of ALL PASS.
//! Part C — panic hook (only if target\debug\gdockr.exe exists): the debug app is
//!   started with `--panic-test`, both windows are docked, then the "Panic test" tray
//!   command (WM_COMMAND 3) is posted: the panic hook must release both windows.

#![allow(clippy::collapsible_if, clippy::zombie_processes)]
mod common;

use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use common::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

static FAILS: AtomicU32 = AtomicU32::new(0);
static SKIPS: AtomicU32 = AtomicU32::new(0);

fn check(ok: bool, what: &str) {
    println!("  [{}] {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        FAILS.fetch_add(1, Ordering::SeqCst);
    }
}

fn journal_entries() -> usize {
    let p = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("GDockR").join("state.json");
    let Ok(s) = std::fs::read_to_string(&p) else { return 0 };
    let v: serde_json::Value = serde_json::from_str(&s).unwrap_or_default();
    v.get("entries").and_then(|e| e.as_object()).map_or(0, |o| o.len())
}

/// (private bytes, working set) in MB of a process, via GetProcessMemoryInfo
/// (PROCESS_MEMORY_COUNTERS_EX: PrivateUsage / WorkingSetSize).
fn memory_mb(pid: u32) -> Option<(f64, f64)> {
    use windows::Win32::System::ProcessStatus::*;
    use windows::Win32::System::Threading::*;
    unsafe {
        let hp = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut c =
            PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        let r = GetProcessMemoryInfo(hp, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb);
        let _ = CloseHandle(hp);
        r.ok()?;
        let mb = |v: usize| v as f64 / (1024.0 * 1024.0);
        Some((mb(c.PrivateUsage), mb(c.WorkingSetSize)))
    }
}

fn report_memory(pid: u32, when: &str) {
    match memory_mb(pid) {
        Some((private, ws)) => {
            println!("  MEM {when}: private bytes {private:.1} MB, working set {ws:.1} MB");
            if private > 30.0 {
                println!("  WARN private bytes above the 30 MB budget ({when})");
            }
        }
        None => println!("  MEM {when}: unavailable"),
    }
}

/// Process creation time (FILETIME as u64) as the app records it, 0 if unreadable.
fn process_created(pid: u32) -> u64 {
    use windows::Win32::System::Threading::*;
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return 0 };
        let (mut c, mut e, mut k, mut u) = Default::default();
        let ok = GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u).is_ok();
        let _ = CloseHandle(p);
        let c: FILETIME = c;
        if ok { ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64 } else { 0 }
    }
}

fn find_frame(pid: u32) -> Option<HWND> {
    top_windows().into_iter().find(|&h| class_name(h) == "GDockRFrame" && pid_of(h) == pid)
}

fn start_app(exe: &PathBuf) -> (Child, HWND) {
    start_app_args(exe, &[])
}

fn start_app_args(exe: &PathBuf, args: &[&str]) -> (Child, HWND) {
    let child = Command::new(exe).args(args).spawn().expect("spawn app");
    let pid = child.id();
    let t0 = Instant::now();
    loop {
        pump(100);
        if let Some(h) = find_frame(pid) {
            if unsafe { IsWindowVisible(h).as_bool() } {
                pump(500);
                println!("APP pid={pid} frame={} title={:?}", hx(h), title(h));
                return (child, h);
            }
        }
        assert!(t0.elapsed() < Duration::from_secs(15), "frame did not appear");
    }
}

fn client_screen(h: HWND) -> RECT {
    let mut r = RECT::default();
    let mut tl = POINT::default();
    unsafe {
        let _ = GetClientRect(h, &mut r);
        let _ = ClientToScreen(h, &mut tl);
    }
    RECT { left: tl.x, top: tl.y, right: tl.x + r.right, bottom: tl.y + r.bottom }
}

fn owner(h: HWND) -> HWND {
    unsafe { GetWindow(h, GW_OWNER).unwrap_or_default() }
}

fn visible(h: HWND) -> bool {
    unsafe { IsWindowVisible(h).as_bool() }
}

fn inside(inner: &RECT, outer: &RECT, tol: i32) -> bool {
    inner.left >= outer.left - tol
        && inner.top >= outer.top - tol
        && inner.right <= outer.right + tol
        && inner.bottom <= outer.bottom + tol
}

/// Root guide = client centre. Centre guide of the single group = its content centre
/// (client minus the 30 DIP tab strip).
fn targets(frame: HWND) -> (POINT, POINT) {
    let c = client_screen(frame);
    let scale = unsafe { GetDpiForWindow(frame) } as f32 / 96.0;
    let strip = (30.0 * scale).round() as i32;
    let root = POINT { x: c.left + (c.right - c.left) / 2, y: c.top + (c.bottom - c.top) / 2 };
    let content_top = c.top + strip;
    let group = POINT { x: root.x, y: content_top + (c.bottom - content_top) / 2 };
    (root, group)
}

/// Caption drag of `h` so that the cursor is released at `to`.
fn drag_to(h: HWND, to: POINT, threaded: bool) -> bool {
    let Some((from, _)) = caption_point(h) else {
        println!("  no HTCAPTION point found for {} -> part SKIPPED", hx(h));
        SKIPS.fetch_add(1, Ordering::SeqCst);
        return false;
    };
    println!("  drag {} from ({},{}) to ({},{})", hx(h), from.x, from.y, to.x, to.y);
    if threaded {
        drag_threaded(from, to.x - from.x, to.y - from.y, 25, 15);
    } else {
        drag(from, to.x - from.x, to.y - from.y, 25, 15);
    }
    pump(800);
    true
}

// ---- test window owned by this process ------------------------------------

unsafe extern "system" fn test_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

/// Refuses WM_CLOSE (like an app whose "save?" prompt is never answered).
unsafe extern "system" fn stubborn_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_CLOSE {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

fn create_stubborn_window() -> HWND {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(stubborn_proc),
            hInstance: inst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                (windows::Win32::Graphics::Gdi::COLOR_WINDOW.0 + 1) as isize as *mut _,
            ),
            lpszClassName: w!("SmokeStubborn"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let wa = work_area();
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("SmokeStubborn"),
            w!("Smoke stubborn window"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            wa.right - 620,
            wa.top + 40,
            560,
            400,
            None,
            None,
            Some(inst),
            None,
        )
        .unwrap();
        pump(400);
        h
    }
}

fn minimize_frame(frame: HWND) {
    unsafe {
        let _ = ShowWindow(frame, SW_MINIMIZE);
    }
    pump(800);
    println!("  frame minimized: iconic={}", unsafe { IsIconic(frame).as_bool() });
}

fn create_test_window() -> HWND {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(test_proc),
            hInstance: inst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                (windows::Win32::Graphics::Gdi::COLOR_WINDOW.0 + 1) as isize as *mut _,
            ),
            lpszClassName: w!("SmokeTestTarget"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let wa = work_area();
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("SmokeTestTarget"),
            w!("Smoke test window"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            wa.right - 620,
            wa.top + 40,
            560,
            400,
            None,
            None,
            Some(inst),
            None,
        )
        .unwrap();
        pump(400);
        h
    }
}

fn wait_until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(secs) {
        if f() {
            return true;
        }
        pump(100);
    }
    f()
}

/// Harness-owned dummy window in its own process (`examples/dummy_win.rs`, built next
/// to this example by `cargo build --release --examples`). Never a real app: Win11
/// Notepad restores the user's own session tabs, which a test must not close.
fn launch_dummy() -> HWND {
    let exe = std::env::current_exe().unwrap().with_file_name("dummy_win.exe");
    assert!(exe.exists(), "missing {} (cargo build --release --examples)", exe.display());
    // SMOKE_DUMMY_ICON=class|seticon|both: the dummy shows an icon (tab icon check); the
    // in-process test window never has one (exe fallback, no icon in the smoke exe).
    let mut cmd = vec![exe.to_string_lossy().into_owned(), "Smoke dummy (own process)".into()];
    if let Ok(mode) = std::env::var("SMOKE_DUMMY_ICON") {
        cmd.push(format!("--icon={mode}"));
    }
    let spec = Spec { name: "Dummy", cmd, class: "SmokeDummy", title_contains: None };
    let app = launch(&spec).expect("dummy window");
    // Away from the frame centre so the caption is reachable.
    let wa = work_area();
    unsafe {
        let _ = SetWindowPos(app.hwnd, None, wa.left + 40, wa.top + 40, 640, 460, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    // Started from a background process it may not get the foreground: bring it up.
    raise(app.hwnd);
    pump(200);
    app.hwnd
}

/// Docks dummy (Root) then the test window (group centre). Returns success.
fn dock_both(frame: HWND, dummy: HWND, testw: HWND) -> bool {
    let (root, group) = targets(frame);
    if !drag_to(dummy, root, false) {
        return false;
    }
    check(owner(dummy) == frame, "dummy owned by the frame after Root drop");
    let client = client_screen(frame);
    let vr = visible_rect(dummy);
    check(
        inside(&vr, &client, 2),
        &format!("dummy visible rect {} inside frame client {}", fmt_rect(&vr), fmt_rect(&client)),
    );
    if !drag_to(testw, group, true) {
        return false;
    }
    let mut cur = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cur);
    }
    println!(
        "  after drag: test window rect {} owner {} (cursor now {},{})",
        fmt_rect(&visible_rect(testw)),
        hx(owner(testw)),
        cur.x,
        cur.y
    );
    check(owner(testw) == frame, "test window owned by the frame after centre drop (tab)");
    check(visible(testw) && !visible(dummy), "test window = active tab (visible), dummy = hidden tab");
    check(inside(&visible_rect(testw), &client, 2), "test window inside frame client");
    check(journal_entries() == 2, &format!("journal has 2 entries while docked (got {})", journal_entries()));
    true
}

/// Part E geometry (screen points), derived from the frame client and the layout rules.
struct AutoHideGeom {
    side: &'static str,
    /// Pin of the single group (strip at the client top).
    tree_pin: POINT,
    /// First (only) band tab.
    band_tab: POINT,
    /// Panel content rect (screen).
    panel_content: RECT,
    /// Pin in the panel header popup.
    panel_pin: POINT,
    /// A frame client point outside the panel, its grip and the band.
    elsewhere: POINT,
}

fn autohide_geom(frame: HWND) -> AutoHideGeom {
    let c = client_screen(frame);
    let scale = unsafe { GetDpiForWindow(frame) } as f32 / 96.0;
    let px = |v: f32| (v * scale).round() as i32;
    let (cw, ch) = (c.right - c.left, c.bottom - c.top);
    let (strip, pin, margin, band, tab_len, grip) = (px(30.0), px(16.0), px(4.0), px(24.0), px(160.0), px(6.0));
    let pin_in = |x: i32, y: i32, w: i32| POINT {
        x: c.left + x + w - margin - pin + pin / 2,
        y: c.top + y + (strip - pin) / 2 + pin / 2,
    };
    // Nearest edge of the group (it fills the client), as `layout::nearest_side`:
    // normalized distances from the integer centre, ties -> Left, Right, Top, Bottom.
    let (cx, cy) = (cw / 2, ch / 2);
    let cands = [
        ("Left", cx as f64 / cw as f64),
        ("Right", (cw - cx) as f64 / cw as f64),
        ("Top", cy as f64 / ch as f64),
        ("Bottom", (ch - cy) as f64 / ch as f64),
    ];
    let mut side = cands[0];
    for cand in &cands[1..] {
        if cand.1 < side.1 {
            side = *cand;
        }
    }
    let side = side.0;
    // Client coordinates from here. One band on `side`; inner = client minus the band.
    // The group filled the client (ratio 1.0): the panel is capped at 80 % of the axis.
    let (band_tab, inner) = match side {
        "Left" => ((band / 2, tab_len.min(ch) / 2), (band, 0, cw - band, ch)),
        "Right" => ((cw - band + band / 2, tab_len.min(ch) / 2), (0, 0, cw - band, ch)),
        "Top" => ((tab_len.min(cw) / 2, band / 2), (0, band, cw, ch - band)),
        _ => ((tab_len.min(cw) / 2, ch - band + band / 2), (0, 0, cw, ch - band)),
    };
    let (ix, iy, iw, ih) = inner;
    let t = |axis: i32| ((0.8 * axis as f64).round() as i32).min(axis);
    // Panel rect (x, y, w, h) and a point of `inner` beyond the panel and its grip.
    let (panel, elsewhere) = match side {
        "Left" => ((ix, iy, t(iw), ih), (ix + t(iw) + grip + (iw - t(iw) - grip) / 2, iy + ih / 2)),
        "Right" => ((ix + iw - t(iw), iy, t(iw), ih), (ix + (iw - t(iw) - grip) / 2, iy + ih / 2)),
        "Top" => ((ix, iy, iw, t(ih)), (ix + iw / 2, iy + t(ih) + grip + (ih - t(ih) - grip) / 2)),
        _ => ((ix, iy + ih - t(ih), iw, t(ih)), (ix + iw / 2, iy + (ih - t(ih) - grip) / 2)),
    };
    let (rx, ry, rw, rh) = panel;
    let sh = strip.min(rh);
    AutoHideGeom {
        side,
        tree_pin: pin_in(0, 0, cw),
        band_tab: POINT { x: c.left + band_tab.0, y: c.top + band_tab.1 },
        panel_content: RECT {
            left: c.left + rx,
            top: c.top + ry + sh,
            right: c.left + rx + rw,
            bottom: c.top + ry + rh,
        },
        panel_pin: pin_in(rx, ry, rw),
        elsewhere: POINT { x: c.left + elsewhere.0, y: c.top + elsewhere.1 },
    }
}

/// Frame screenshot into $SMOKE_SHOTS (if set), for a human look at the rendering.
fn shot(frame: HWND, name: &str) {
    let Some(dir) = std::env::var_os("SMOKE_SHOTS") else { return };
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(frame, &mut r);
    }
    let path = PathBuf::from(dir).join(format!("{name}.png"));
    screenshot(&r, &path);
    println!("  screenshot {}", path.display());
}

fn park_cursor_off(frame: HWND) {
    let wa = work_area();
    let fr = window_rect(frame);
    let mut p = POINT { x: wa.right - 4, y: wa.bottom - 4 };
    if p.x >= fr.left && p.x < fr.right && p.y >= fr.top && p.y < fr.bottom {
        p = POINT { x: wa.left + 4, y: wa.bottom - 4 };
    }
    unsafe {
        let _ = SetCursorPos(p.x, p.y);
    }
    pump(100);
}

fn part_e(exe: &PathBuf) {
    // ---------------- Part E: auto-hide (pin, band tab, panel) ----------------
    println!("== Part E: auto-hide pin / band / panel ==");
    pump(500);
    let (mut app, frame) = start_app(exe);
    let dummy = launch_dummy();
    let (root, _) = targets(frame);
    if drag_to(dummy, root, false) {
        check(owner(dummy) == frame && visible(dummy), "E: dummy docked alone (Root)");
        // SMOKE_E_EVEN=1: even client size -> exact centre tie -> LEFT band (vertical,
        // rotated tab text). Default: whatever the frame size gives (often Top).
        if std::env::var("SMOKE_E_EVEN").is_ok() {
            let c = client_screen(frame);
            let wr = window_rect(frame);
            let (dw, dh) = ((c.right - c.left) % 2, (c.bottom - c.top) % 2);
            unsafe {
                let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(frame, None, 0, 0, wr.right - wr.left + dw, wr.bottom - wr.top + dh, flags);
            }
            pump(500);
        }
        let g = autohide_geom(frame);
        raise(frame);
        // Park the cursor off the frame: every click()/hover restores it there, and a
        // cursor resting on a band tab would (rightly) hover-open the panel mid-test.
        park_cursor_off(frame);
        println!("  pin click at ({},{})", g.tree_pin.x, g.tree_pin.y);
        click(g.tree_pin);
        check(wait_until(3, || !visible(dummy)), "E: pin -> dummy hidden (collapsed into a band)");
        check(owner(dummy) == frame, "E: collapsed dummy still owned by the frame");
        // Idle with a band (no timer may run at rest).
        pump(500);
        let t0 = cpu_ms(app.id());
        pump(3000);
        if let (Some(t0), Some(t1)) = (t0, cpu_ms(app.id())) {
            check(t1 - t0 <= 60, &format!("E: idle CPU with a band: {} ms over 3 s", t1 - t0));
        }
        shot(frame, "e1-band");
        println!("  band on {}: tab click at ({},{})", g.side, g.band_tab.x, g.band_tab.y);
        click(g.band_tab);
        check(wait_until(3, || visible(dummy)), "E: band tab -> dummy visible (panel open)");
        pump(300);
        let vr = visible_rect(dummy);
        check(
            inside(&vr, &g.panel_content, 3) && inside(&g.panel_content, &vr, 3),
            &format!("E: dummy {} fills the panel area {}", fmt_rect(&vr), fmt_rect(&g.panel_content)),
        );
        shot(frame, "e2-panel");
        println!("  click elsewhere at ({},{})", g.elsewhere.x, g.elsewhere.y);
        click(g.elsewhere);
        check(wait_until(3, || !visible(dummy)), "E: click elsewhere in the frame -> dummy hidden");
        // Extra: resting 400 ms on the band tab opens the panel (no click).
        let mut saved = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut saved);
        }
        hover(g.band_tab);
        pump(150);
        let early = visible(dummy);
        let opened = wait_until(3, || visible(dummy));
        unsafe {
            let _ = SetCursorPos(saved.x, saved.y);
        }
        check(
            !early && opened,
            &format!("E: hover on the band tab opens the panel after the delay (at 150 ms: {early})"),
        );
        click(g.elsewhere);
        check(wait_until(3, || !visible(dummy)), "E: click elsewhere closes the hover-opened panel");
        click(g.band_tab);
        check(wait_until(3, || visible(dummy)), "E: band tab again -> panel reopened");
        pump(300);
        println!("  panel header pin click at ({},{})", g.panel_pin.x, g.panel_pin.y);
        click(g.panel_pin);
        pump(300);
        println!(
            "  after the panel pin: dummy alive={} visible={} owner={} rect {}",
            unsafe { IsWindow(Some(dummy)).as_bool() },
            visible(dummy),
            hx(owner(dummy)),
            fmt_rect(&visible_rect(dummy))
        );
        let client = client_screen(frame);
        let docked = wait_until(3, || {
            let vr = visible_rect(dummy);
            visible(dummy)
                && owner(dummy) == frame
                && inside(&vr, &client, 2)
                && vr.right - vr.left > (client.right - client.left) * 9 / 10
        });
        check(
            docked,
            &format!("E: panel pin -> dummy visible and docked in the tree ({})", fmt_rect(&visible_rect(dummy))),
        );
        check(journal_entries() == 1, &format!("E: journal has 1 entry (got {})", journal_entries()));
        unsafe {
            let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        check(wait_until(12, || unsafe { !IsWindow(Some(dummy)).as_bool() }), "E: dummy closed by the frame WM_CLOSE");
        check(wait_until(12, || matches!(app.try_wait(), Ok(Some(_)))), "E: app exited");
        check(journal_entries() == 0, "E: journal empty");
    }
    if !matches!(app.try_wait(), Ok(Some(_))) {
        let _ = app.kill();
    }
    unsafe {
        if IsWindow(Some(dummy)).as_bool() {
            close(&App { name: "Dummy (E)", hwnd: dummy });
        }
    }
}

fn part_r(exe: &PathBuf) {
    // ---------------- Part R: box resize by a docked window's own edge ----------------
    println!("== Part R: resize a box by the docked window's own edge ==");
    pump(500);
    let (mut app, frame) = start_app(exe);
    let left = launch_dummy();
    let (root, _) = targets(frame);
    let mut right = HWND::default();
    if drag_to(left, root, false) {
        check(owner(left) == frame, "R: left dummy docked (Root)");
        right = launch_dummy();
        let c = client_screen(frame);
        let scale = unsafe { GetDpiForWindow(frame) } as f32 / 96.0;
        let g = (32.0 * scale).round() as i32;
        let inset = (8.0 * scale).round() as i32;
        let edge = POINT { x: c.right - inset - g + g / 2, y: c.top + (c.bottom - c.top) / 2 };
        if drag_to(right, edge, false) {
            check(owner(right) == frame, "R: right dummy docked (right frame edge)");
            raise(frame);
            pump(300);
            let (a0, b0) = (visible_rect(left), visible_rect(right));
            println!("  before: left {} right {}", fmt_rect(&a0), fmt_rect(&b0));
            check(a0.right < b0.left, "R: side by side with a splitter gap");
            // Middle of the gap: who gets the mouse there?
            let p = POINT { x: (a0.right + b0.left) / 2, y: (b0.top + b0.bottom) / 2 };
            let (w, ht) = unsafe {
                let w = WindowFromPoint(p);
                let mut res = 0usize;
                let lp = LPARAM(((p.y as u16 as isize) << 16) | (p.x as u16 as isize));
                let _ = SendMessageTimeoutW(w, WM_NCHITTEST, WPARAM(0), lp, SMTO_ABORTIFHUNG, 500, Some(&mut res));
                (w, res as u32)
            };
            println!("  gap point ({},{}): window {} hit {}", p.x, p.y, hx(w), ht);
            if w == right && ht == HTLEFT {
                println!("  (the gap is the right dummy's invisible HTLEFT border, as in the user report)");
            }
            let grab = if w == right && ht == HTLEFT { p } else { POINT { x: b0.left, y: p.y } };
            println!("  drag the right dummy's left border from ({},{}) by -80", grab.x, grab.y);
            drag(grab, -80, 0, 25, 15);
            pump(600);
            let (a1, b1) = (visible_rect(left), visible_rect(right));
            println!("  after: left {} right {}", fmt_rect(&a1), fmt_rect(&b1));
            let dl = (a0.right - a0.left) - (a1.right - a1.left);
            check((dl - 80).abs() <= 4, &format!("R: left box shrank by ~80 px (got {dl})"));
            check(
                (b0.left - b1.left - 80).abs() <= 4,
                &format!("R: right box grew to the left by ~80 px (left edge moved {})", b0.left - b1.left),
            );
            check(b1.right == b0.right && a1.left == a0.left, "R: outer edges unchanged");
            check(owner(left) == frame && owner(right) == frame, "R: both still docked");
            shot(frame, "r-resized");
            unsafe {
                let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            check(
                wait_until(12, || unsafe { !IsWindow(Some(left)).as_bool() && !IsWindow(Some(right)).as_bool() }),
                "R: both dummies closed by the frame WM_CLOSE",
            );
            check(wait_until(12, || matches!(app.try_wait(), Ok(Some(_)))), "R: app exited");
            check(journal_entries() == 0, "R: journal empty");
        }
    }
    if !matches!(app.try_wait(), Ok(Some(_))) {
        let _ = app.kill();
    }
    for (h, n) in [(left, "Dummy (R left)"), (right, "Dummy (R right)")] {
        if !h.is_invalid() && unsafe { IsWindow(Some(h)).as_bool() } {
            close(&App { name: n, hwnd: h });
        }
    }
}

fn main() {
    init_dpi();
    let exe = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"target\release\gdockr.exe"));
    assert!(exe.exists(), "missing {}", exe.display());
    if top_windows().iter().any(|&h| class_name(h) == "GDockRFrame") {
        println!("ABORT: GDockR is already running (not ours to touch)");
        std::process::exit(2);
    }
    // SMOKE_ONLY=E / R: that part alone (quick iteration).
    if let Ok(only) = std::env::var("SMOKE_ONLY")
        && (only == "E" || only == "R")
    {
        if only == "E" {
            part_e(&exe);
        } else {
            part_r(&exe);
        }
        let fails = FAILS.load(Ordering::SeqCst);
        println!("== part {only}: {} ==", if fails == 0 { "PASS" } else { "FAILURE(S)" });
        std::process::exit(if fails > 0 { 1 } else { 0 });
    }

    // ---------------- Part A: dock + clean shutdown ----------------
    println!("== Part A: dock + shutdown ==");
    let (mut app, frame) = start_app(&exe);
    pump(2000);
    report_memory(app.id(), "idle, nothing docked");
    let dummy = launch_dummy();
    let testw = create_test_window();
    if dock_both(frame, dummy, testw) {
        report_memory(app.id(), "right after the 2 docking drags");
        raise(frame);
        park_cursor_off(frame);
        shot(frame, "a-tabs");
        pump(3000);
        report_memory(app.id(), "idle, 2 docked windows");
        unsafe {
            let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        let t0 = Instant::now();
        let closed = wait_until(12, || unsafe { !IsWindow(Some(dummy)).as_bool() && !IsWindow(Some(testw)).as_bool() });
        check(closed, &format!("both docked windows closed by the frame's WM_CLOSE ({} ms)", t0.elapsed().as_millis()));
        let exited = wait_until(12, || matches!(app.try_wait(), Ok(Some(_))));
        check(exited, &format!("app exited ({:?})", app.try_wait().ok().flatten()));
        check(journal_entries() == 0, "journal empty after shutdown");
    }
    // cleanup whatever is left of part A
    unsafe {
        if IsWindow(Some(dummy)).as_bool() {
            close(&App { name: "Dummy (A)", hwnd: dummy });
        }
        if IsWindow(Some(testw)).as_bool() {
            let _ = DestroyWindow(testw);
        }
    }
    if !matches!(app.try_wait(), Ok(Some(_))) {
        let _ = app.kill();
    }
    pump(500);

    // ---------------- Part B: crash + startup rescue ----------------
    println!("== Part B: kill + startup rescue ==");
    let (app, frame) = start_app(&exe);
    let dummy = launch_dummy();
    let testw = create_test_window();
    if dock_both(frame, dummy, testw) {
        let out = Command::new("taskkill").args(["/F", "/PID", &app.id().to_string()]).output().unwrap();
        println!("  taskkill: {}", String::from_utf8_lossy(&out.stdout).trim());
        let mut app = app;
        let _ = wait_until(5, || matches!(app.try_wait(), Ok(Some(_))));
        pump(500);
        check(unsafe { IsWindow(Some(dummy)).as_bool() }, "dummy still alive after the app was killed");
        println!(
            "  after kill: dummy owner={} visible={} | test window owner={} visible={}",
            hx(owner(dummy)),
            visible(dummy),
            hx(owner(testw)),
            visible(testw)
        );
        check(!visible(dummy), "inactive tab (dummy) still hidden after the kill (needs rescue)");
        check(journal_entries() == 2, "journal still holds 2 entries after the kill");

        let (mut app2, frame2) = start_app(&exe);
        pump(500);
        check(owner(dummy).is_invalid(), &format!("dummy owner restored to 0 (got {})", hx(owner(dummy))));
        check(visible(dummy), "dummy visible again after the rescue");
        check(owner(testw).is_invalid() && visible(testw), "test window ownerless and visible after the rescue");
        check(journal_entries() == 0, "journal empty after the rescue");

        close(&App { name: "Dummy (B)", hwnd: dummy });
        unsafe {
            let _ = DestroyWindow(testw);
            let _ = PostMessageW(Some(frame2), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        check(
            wait_until(5, || matches!(app2.try_wait(), Ok(Some(_)))),
            "restarted app exits on WM_CLOSE (nothing docked)",
        );
    } else {
        let mut app = app;
        let _ = app.kill();
    }
    unsafe {
        if IsWindow(Some(dummy)).as_bool() {
            close(&App { name: "Dummy (B, leftover)", hwnd: dummy });
        }
        if IsWindow(Some(testw)).as_bool() {
            let _ = DestroyWindow(testw);
        }
    }

    // ---------------- Part D: tab drag out of the strip ----------------
    println!("== Part D: tab drag out of the strip ==");
    pump(500);
    let (mut app, frame) = start_app(&exe);
    let dummy = launch_dummy();
    let testw = create_test_window();
    if dock_both(frame, dummy, testw) {
        let c = client_screen(frame);
        let scale = unsafe { GetDpiForWindow(frame) } as f32 / 96.0;
        let from = POINT { x: c.left + (40.0 * scale) as i32, y: c.top + (15.0 * scale) as i32 };
        // Drop well inside the content but away from the centre cross and the edge guides.
        let (_, group) = targets(frame);
        let to = POINT { x: group.x + (220.0 * scale) as i32, y: group.y + (160.0 * scale) as i32 };
        println!("  tab drag from ({},{}) to ({},{})", from.x, from.y, to.x, to.y);
        drag(from, to.x - from.x, to.y - from.y, 25, 15);
        pump(800);
        check(owner(dummy).is_invalid(), &format!("tab drag: dummy undocked (owner {})", hx(owner(dummy))));
        check(visible(dummy), "tab drag: dummy visible");
        let vr = visible_rect(dummy);
        check(
            (vr.left - (to.x - (100.0 * scale) as i32)).abs() <= 4
                && (vr.top - (to.y - (12.0 * scale) as i32)).abs() <= 4,
            &format!("tab drag: dummy left under the cursor at {}", fmt_rect(&vr)),
        );
        check(owner(testw) == frame && visible(testw), "tab drag: test window still docked and visible");
        check(journal_entries() == 1, &format!("tab drag: journal has 1 entry (got {})", journal_entries()));
        check(unsafe { GetForegroundWindow() } == dummy, "tab drag: focus follows the undocked dummy");
        unsafe {
            let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        check(
            wait_until(12, || unsafe { !IsWindow(Some(testw)).as_bool() }),
            "tab drag: test window closed by frame WM_CLOSE",
        );
        check(wait_until(12, || matches!(app.try_wait(), Ok(Some(_)))), "tab drag: app exited");
        check(unsafe { IsWindow(Some(dummy)).as_bool() }, "tab drag: undocked dummy NOT closed by the frame");
        check(journal_entries() == 0, "tab drag: journal empty");
    }
    if !matches!(app.try_wait(), Ok(Some(_))) {
        let _ = app.kill();
    }
    unsafe {
        if IsWindow(Some(dummy)).as_bool() {
            close(&App { name: "Dummy (D)", hwnd: dummy });
        }
        if IsWindow(Some(testw)).as_bool() {
            let _ = DestroyWindow(testw);
        }
    }

    part_e(&exe);
    part_r(&exe);

    // ---------------- Part F: minimized frame + WM_CLOSE ----------------
    println!("== Part F: minimized frame + close ==");
    pump(500);
    let (mut app, frame) = start_app(&exe);
    let dummy = launch_dummy();
    let stub = create_stubborn_window();
    if dock_both(frame, dummy, stub) {
        minimize_frame(frame);
        println!("  while minimized: dummy visible={} stubborn visible={}", visible(dummy), visible(stub));
        unsafe {
            let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        let t0 = Instant::now();
        let exited = wait_until(14, || matches!(app.try_wait(), Ok(Some(_))));
        check(exited, &format!("F: app exited ({} ms)", t0.elapsed().as_millis()));
        pump(500);
        let np_alive = unsafe { IsWindow(Some(dummy)).as_bool() };
        check(
            !np_alive || visible(dummy),
            &format!("F: dummy closed or visible (alive={np_alive}, visible={})", visible(dummy)),
        );
        check(unsafe { IsWindow(Some(stub)).as_bool() }, "F: stubborn window survived WM_CLOSE");
        check(
            owner(stub).is_invalid() && visible(stub),
            &format!("F: stubborn released ownerless+visible (owner {}, visible {})", hx(owner(stub)), visible(stub)),
        );
        check(journal_entries() == 0, "F: journal empty");
    }
    if !matches!(app.try_wait(), Ok(Some(_))) {
        let _ = app.kill();
    }
    unsafe {
        if IsWindow(Some(dummy)).as_bool() {
            close(&App { name: "Dummy (F)", hwnd: dummy });
        }
        if IsWindow(Some(stub)).as_bool() {
            let _ = DestroyWindow(stub);
        }
    }

    // ---------------- Part G: minimized frame + kill + restart ----------------
    println!("== Part G: minimized frame + taskkill + restart ==");
    pump(500);
    let (app, frame) = start_app(&exe);
    let dummy = launch_dummy();
    let testw = create_test_window();
    let mut app = app;
    if dock_both(frame, dummy, testw) {
        minimize_frame(frame);
        let out = Command::new("taskkill").args(["/F", "/PID", &app.id().to_string()]).output().unwrap();
        println!("  taskkill: {}", String::from_utf8_lossy(&out.stdout).trim());
        let _ = wait_until(5, || matches!(app.try_wait(), Ok(Some(_))));
        pump(500);
        println!(
            "  after kill: dummy alive={} visible={} | test window alive={} visible={}",
            unsafe { IsWindow(Some(dummy)).as_bool() },
            visible(dummy),
            unsafe { IsWindow(Some(testw)).as_bool() },
            visible(testw)
        );
        check(journal_entries() == 2, "G: journal still holds 2 entries after the kill");
        let (mut app2, frame2) = start_app(&exe);
        pump(800);
        check(
            owner(dummy).is_invalid() && visible(dummy),
            &format!(
                "G: dummy ownerless+visible after rescue (owner {}, visible {})",
                hx(owner(dummy)),
                visible(dummy)
            ),
        );
        check(
            owner(testw).is_invalid() && visible(testw),
            &format!(
                "G: test window ownerless+visible after rescue (owner {}, visible {})",
                hx(owner(testw)),
                visible(testw)
            ),
        );
        check(journal_entries() == 0, "G: journal empty after the rescue");
        unsafe {
            let _ = PostMessageW(Some(frame2), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        check(wait_until(5, || matches!(app2.try_wait(), Ok(Some(_)))), "G: restarted app exits on WM_CLOSE");
    }
    if !matches!(app.try_wait(), Ok(Some(_))) {
        let _ = app.kill();
    }
    unsafe {
        if IsWindow(Some(dummy)).as_bool() {
            close(&App { name: "Dummy (G)", hwnd: dummy });
        }
        if IsWindow(Some(testw)).as_bool() {
            let _ = DestroyWindow(testw);
        }
    }

    // ---------------- Part H: rescue of an owner-hidden window, identity check ----------------
    println!("== Part H: startup rescue (owner minimized, identity check) ==");
    pump(500);
    let dummy = launch_dummy();
    let fake_frame = create_test_window();
    let other = create_test_window();
    unsafe {
        SetWindowLongPtrW(dummy, GWLP_HWNDPARENT, fake_frame.0 as isize);
        SetWindowLongPtrW(other, GWLP_HWNDPARENT, fake_frame.0 as isize);
        let _ = ShowWindow(fake_frame, SW_MINIMIZE);
    }
    pump(800);
    check(!visible(dummy), "H: precondition: dummy hidden by its minimized owner");
    let np_pid = pid_of(dummy);
    let entries = serde_json::json!({
        (dummy.0 as isize).to_string(): {
            "original_owner": null, "hidden_by_us": false, "tool_window_added": false,
            "identity": { "pid": np_pid, "class": class_name(dummy), "created": process_created(np_pid) }
        },
        (other.0 as isize).to_string(): {
            "original_owner": null, "hidden_by_us": false, "tool_window_added": false,
            "identity": { "pid": std::process::id() + 1, "class": "SmokeTestTarget", "created": 0 }
        }
    });
    let jp = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("GDockR").join("state.json");
    std::fs::create_dir_all(jp.parent().unwrap()).unwrap();
    std::fs::write(&jp, serde_json::to_string_pretty(&serde_json::json!({ "entries": entries })).unwrap()).unwrap();
    check(journal_entries() == 2, "H: journal written with 2 entries");
    let (mut app, frame) = start_app(&exe);
    pump(800);
    check(
        owner(dummy).is_invalid() && visible(dummy),
        &format!("H: dummy ownerless+visible after rescue (owner {}, visible {})", hx(owner(dummy)), visible(dummy)),
    );
    check(owner(other) == fake_frame, "H: identity mismatch -> other window untouched (still owned)");
    check(journal_entries() == 0, "H: journal empty after the rescue");
    unsafe {
        let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    check(wait_until(5, || matches!(app.try_wait(), Ok(Some(_)))), "H: app exits on WM_CLOSE");
    if !matches!(app.try_wait(), Ok(Some(_))) {
        let _ = app.kill();
    }
    unsafe {
        if IsWindow(Some(dummy)).as_bool() {
            SetWindowLongPtrW(dummy, GWLP_HWNDPARENT, 0);
            close(&App { name: "Dummy (H)", hwnd: dummy });
        }
        let _ = DestroyWindow(other);
        let _ = DestroyWindow(fake_frame);
    }

    // ---------------- Part C: panic hook rescue (debug build) ----------------
    let debug_exe = PathBuf::from(r"target\debug\gdockr.exe");
    if debug_exe.exists() {
        println!("== Part C: panic hook (debug build, --panic-test) ==");
        pump(500);
        let (app, frame) = start_app_args(&debug_exe, &["--panic-test"]);
        let dummy = launch_dummy();
        let testw = create_test_window();
        let mut app = app;
        if dock_both(frame, dummy, testw) {
            unsafe {
                let _ = PostMessageW(Some(frame), WM_COMMAND, WPARAM(3), LPARAM(0));
            }
            let died = wait_until(10, || matches!(app.try_wait(), Ok(Some(_))));
            check(died, &format!("debug app died on the panic test ({:?})", app.try_wait().ok().flatten()));
            pump(500);
            check(owner(dummy).is_invalid() && visible(dummy), "panic hook: dummy ownerless and visible");
            check(owner(testw).is_invalid() && visible(testw), "panic hook: test window ownerless and visible");
            check(journal_entries() == 0, "panic hook: journal empty");
        }
        if !matches!(app.try_wait(), Ok(Some(_))) {
            let _ = app.kill();
        }
        unsafe {
            if IsWindow(Some(dummy)).as_bool() {
                close(&App { name: "Dummy (C)", hwnd: dummy });
            }
            if IsWindow(Some(testw)).as_bool() {
                let _ = DestroyWindow(testw);
            }
        }
    }

    let fails = FAILS.load(Ordering::SeqCst);
    let skips = SKIPS.load(Ordering::SeqCst);
    let verdict = match (fails, skips) {
        (0, 0) => "ALL PASS".to_string(),
        (0, n) => format!("INCONCLUSIVE ({n} part(s) skipped, no failure)"),
        (f, _) => format!("{f} FAILURE(S)"),
    };
    println!("== {verdict} ==");
    std::process::exit(if fails > 0 {
        1
    } else if skips > 0 {
        3
    } else {
        0
    });
}
