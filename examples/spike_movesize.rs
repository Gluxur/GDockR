//! Spike 1 (throwaway): do out-of-context WinEvents report MOVESIZESTART/END
//! (and LOCATIONCHANGE) when a palette window is dragged by its title bar?
//!
//! Usage: `cargo run --example spike_movesize`
//! Launches each palette app itself, simulates a title-bar drag with SendInput,
//! logs HWND/class/process of every MOVESIZE event, then closes the app.
//! Only windows launched by the spike are touched.

mod common;

use std::sync::Mutex;
use std::time::Instant;

use common::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;

struct Ev {
    event: u32,
    hwnd: isize,
    at: Instant,
}

static EVENTS: Mutex<Vec<Ev>> = Mutex::new(Vec::new());

unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.is_invalid() || id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZESTART || event == EVENT_SYSTEM_MOVESIZEEND {
        println!(
            "  EVENT {} hwnd={} class={} proc={}",
            if event == EVENT_SYSTEM_MOVESIZESTART { "MOVESIZESTART" } else { "MOVESIZEEND" },
            hx(hwnd),
            class_name(hwnd),
            process_name(hwnd)
        );
    }
    EVENTS.lock().unwrap().push(Ev { event, hwnd: hwnd.0 as isize, at: Instant::now() });
}

struct Row {
    name: &'static str,
    class: String,
    process: String,
    caption_hit: bool,
    start: bool,
    end: bool,
    loc_changes: usize,
    moved_px: i32,
    note: String,
}

fn main() {
    init_dpi();
    let hooks = unsafe {
        [
            SetWinEventHook(
                EVENT_SYSTEM_MOVESIZESTART,
                EVENT_SYSTEM_MOVESIZEEND,
                None,
                Some(on_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            ),
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(on_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            ),
        ]
    };
    assert!(hooks.iter().all(|h| !h.is_invalid()), "SetWinEventHook failed");

    let mut rows = Vec::new();
    for spec in palette() {
        let Some(app) = launch(&spec) else {
            continue;
        };
        let h = app.hwnd;
        let mut row = Row {
            name: app.name,
            class: class_name(h),
            process: process_name(h),
            caption_hit: false,
            start: false,
            end: false,
            loc_changes: 0,
            moved_px: 0,
            note: String::new(),
        };
        let before = window_rect(h);
        match caption_point(h) {
            None => row.note = "no uncovered title-bar point found (window covered?)".into(),
            Some((p, hit)) => {
                row.caption_hit = hit;
                println!("DRAG {} from ({},{}) htcaption={hit}", app.name, p.x, p.y);
                EVENTS.lock().unwrap().clear();
                drag(p, 120, 40, 12, 20);
                pump(700);
                let after = window_rect(h);
                row.moved_px = (after.left - before.left).abs() + (after.top - before.top).abs();
                let evs = EVENTS.lock().unwrap();
                let mine = |e: &Ev| root(HWND(e.hwnd as *mut _)) == h || e.hwnd == h.0 as isize;
                let st = evs.iter().find(|e| e.event == EVENT_SYSTEM_MOVESIZESTART && mine(e)).map(|e| e.at);
                let en = evs.iter().find(|e| e.event == EVENT_SYSTEM_MOVESIZEEND && mine(e)).map(|e| e.at);
                row.start = st.is_some();
                row.end = en.is_some();
                row.loc_changes =
                    evs.iter().filter(|e| e.event == EVENT_OBJECT_LOCATIONCHANGE && e.hwnd == h.0 as isize).count();
                if let (Some(s), Some(e)) = (st, en) {
                    row.note = format!("START->END {} ms", (e - s).as_millis());
                }
                // Put it back where it was (our own window).
                unsafe {
                    let _ = SetWindowPos(
                        h,
                        None,
                        before.left,
                        before.top,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
        close(&app);
        rows.push(row);
    }

    unsafe {
        for h in hooks {
            let _ = UnhookWinEvent(h);
        }
    }

    println!(
        "\n| App | class | process | HTCAPTION point | MOVESIZESTART | MOVESIZEEND | LOCATIONCHANGE | moved px | notes |"
    );
    println!("|---|---|---|---|---|---|---|---|---|");
    for r in &rows {
        let ok = |b: bool| if b { "✅" } else { "❌" };
        println!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            r.name,
            r.class,
            r.process,
            ok(r.caption_hit),
            ok(r.start),
            ok(r.end),
            r.loc_changes,
            r.moved_px,
            r.note
        );
    }
    let missing_start: Vec<_> = rows.iter().filter(|r| !r.start).map(|r| r.name).collect();
    println!(
        "\nDRAG_DETECT suggestion: {}",
        if missing_start.is_empty() {
            "MoveSize".to_string()
        } else {
            format!("MoveSizeOrMouse (no START: {missing_start:?})")
        }
    );
}
