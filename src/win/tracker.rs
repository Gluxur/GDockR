#![allow(dead_code)]
//! Out-of-context WinEvent tracker. Hooks fire on the thread that installed them
//! (the message-loop thread); events are queued thread-locally and the notify
//! window receives `WM_TRACK` (coalesced: at most one post in flight; `drain_events`
//! re-arms it, and a failed `PostMessageW` leaves it armed so the next event re-posts).

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::*;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{DRAG_DETECT, DragDetect};
use crate::ops::Hwnd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackEvent {
    DragStart(Hwnd),
    DragEnd(Hwnd),
    Moved(Hwnd),
    Destroyed(Hwnd),
    TitleChanged(Hwnd),
    /// `EVENT_SYSTEM_MINIMIZESTART` (the window minimized itself, e.g. its own caption button).
    Minimized(Hwnd),
    /// `EVENT_SYSTEM_FOREGROUND` (another process's window became the foreground window).
    Foreground(Hwnd),
}

pub const WM_TRACK: u32 = WM_APP + 1;

thread_local! {
    static QUEUE: RefCell<Vec<TrackEvent>> = const { RefCell::new(Vec::new()) };
    static NOTIFY: Cell<isize> = const { Cell::new(0) };
    /// A `WM_TRACK` was successfully posted and not yet answered by `drain_events`.
    static POSTED: Cell<bool> = const { Cell::new(false) };
    /// A native MOVESIZESTART..END is in progress.
    static NATIVE_MOVESIZE: Cell<bool> = const { Cell::new(false) };
    /// `DragDetect::MoveSizeOrMouse`: window whose drag start was synthesized.
    static SYNTH_DRAG: Cell<Option<Hwnd>> = const { Cell::new(None) };
}

/// Installed hooks; `Drop` removes them.
pub struct Tracker {
    hooks: Vec<HWINEVENTHOOK>,
}

impl Drop for Tracker {
    fn drop(&mut self) {
        unsafe {
            for h in self.hooks.drain(..) {
                let _ = UnhookWinEvent(h);
            }
        }
        NOTIFY.set(0);
        POSTED.set(false);
        QUEUE.with_borrow_mut(|q| q.clear());
        NATIVE_MOVESIZE.set(false);
        SYNTH_DRAG.set(None);
    }
}

impl Tracker {
    /// All hooks were installed.
    pub fn is_ok(&self) -> bool {
        self.hooks.len() == RANGES.len()
    }
}

const RANGES: [(u32, u32); 6] = [
    (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
    (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
    (EVENT_OBJECT_DESTROY, EVENT_OBJECT_DESTROY),
    (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZESTART),
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
];

/// Installs the hooks on the calling thread (which must pump messages).
pub fn start_tracker(notify: HWND) -> Tracker {
    NOTIFY.set(notify.0 as isize);
    let mut hooks = Vec::with_capacity(RANGES.len());
    for (min, max) in RANGES {
        let h = unsafe {
            SetWinEventHook(min, max, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS)
        };
        if !h.is_invalid() {
            hooks.push(h);
        }
    }
    Tracker { hooks }
}

/// Takes every queued event (call on the tracker thread, on `WM_TRACK`).
pub fn drain_events() -> Vec<TrackEvent> {
    POSTED.set(false);
    QUEUE.with_borrow_mut(std::mem::take)
}

/// `MoveSizeOrMouse`: window whose drag start was synthesized, if any.
pub fn synthetic_drag() -> Option<Hwnd> {
    SYNTH_DRAG.get()
}

/// `MoveSizeOrMouse`: called by the frame's 16 ms timer once the left button is
/// released; returns the window to emit `DragEnd` for.
pub fn end_synthetic_drag() -> Option<Hwnd> {
    SYNTH_DRAG.take()
}

/// Maps a raw WinEvent to a `TrackEvent` (window objects only).
pub(crate) fn classify(event: u32, h: Hwnd, id_object: i32, id_child: i32) -> Option<TrackEvent> {
    if h == 0 || id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return None;
    }
    match event {
        EVENT_SYSTEM_MOVESIZESTART => Some(TrackEvent::DragStart(h)),
        EVENT_SYSTEM_MOVESIZEEND => Some(TrackEvent::DragEnd(h)),
        EVENT_OBJECT_LOCATIONCHANGE => Some(TrackEvent::Moved(h)),
        EVENT_OBJECT_DESTROY => Some(TrackEvent::Destroyed(h)),
        EVENT_OBJECT_NAMECHANGE => Some(TrackEvent::TitleChanged(h)),
        EVENT_SYSTEM_MINIMIZESTART => Some(TrackEvent::Minimized(h)),
        EVENT_SYSTEM_FOREGROUND => Some(TrackEvent::Foreground(h)),
        _ => None,
    }
}

/// `MoveSizeOrMouse`: a `Moved` with the left button down outside a native
/// move-size loop (and no synthetic drag already running) starts a drag.
pub(crate) fn should_synthesize(
    mode: DragDetect,
    native_movesize: bool,
    synth_active: bool,
    lbutton_down: bool,
) -> bool {
    mode == DragDetect::MoveSizeOrMouse && !native_movesize && !synth_active && lbutton_down
}

fn push(ev: TrackEvent) {
    QUEUE.with_borrow_mut(|q| q.push(ev));
    let notify = NOTIFY.get();
    if !POSTED.get() && notify != 0 {
        // A failed post (queue full, window gone) leaves POSTED false: the next event retries.
        let ok = unsafe { PostMessageW(Some(HWND(notify as *mut _)), WM_TRACK, WPARAM(0), LPARAM(0)).is_ok() };
        POSTED.set(ok);
    }
}

unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    let Some(ev) = classify(event, hwnd.0 as Hwnd, id_object, id_child) else {
        return;
    };
    match ev {
        TrackEvent::DragStart(_) => NATIVE_MOVESIZE.set(true),
        TrackEvent::DragEnd(_) => NATIVE_MOVESIZE.set(false),
        TrackEvent::Moved(h) if DRAG_DETECT == DragDetect::MoveSizeOrMouse => {
            let lbutton = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
            if should_synthesize(DRAG_DETECT, NATIVE_MOVESIZE.get(), SYNTH_DRAG.get().is_some(), lbutton) {
                SYNTH_DRAG.set(Some(h));
                push(TrackEvent::DragStart(h));
            }
        }
        _ => {}
    }
    push(ev);
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: Hwnd = 0x1234;

    #[test]
    fn classify_maps_window_events() {
        let w = OBJID_WINDOW.0;
        let s = CHILDID_SELF as i32;
        assert_eq!(classify(EVENT_SYSTEM_MOVESIZESTART, H, w, s), Some(TrackEvent::DragStart(H)));
        assert_eq!(classify(EVENT_SYSTEM_MOVESIZEEND, H, w, s), Some(TrackEvent::DragEnd(H)));
        assert_eq!(classify(EVENT_OBJECT_LOCATIONCHANGE, H, w, s), Some(TrackEvent::Moved(H)));
        assert_eq!(classify(EVENT_OBJECT_DESTROY, H, w, s), Some(TrackEvent::Destroyed(H)));
        assert_eq!(classify(EVENT_OBJECT_NAMECHANGE, H, w, s), Some(TrackEvent::TitleChanged(H)));
        assert_eq!(classify(EVENT_SYSTEM_MINIMIZESTART, H, w, s), Some(TrackEvent::Minimized(H)));
        assert_eq!(classify(EVENT_SYSTEM_FOREGROUND, H, w, s), Some(TrackEvent::Foreground(H)));
        assert_eq!(classify(EVENT_OBJECT_SHOW, H, w, s), None);
    }

    #[test]
    fn classify_ignores_non_window_objects() {
        let s = CHILDID_SELF as i32;
        assert_eq!(classify(EVENT_OBJECT_LOCATIONCHANGE, H, OBJID_CARET.0, s), None);
        assert_eq!(classify(EVENT_OBJECT_LOCATIONCHANGE, H, OBJID_CURSOR.0, s), None);
        assert_eq!(classify(EVENT_OBJECT_NAMECHANGE, H, OBJID_WINDOW.0, 3), None);
        assert_eq!(classify(EVENT_OBJECT_DESTROY, 0, OBJID_WINDOW.0, s), None);
        assert_eq!(classify(EVENT_SYSTEM_FOREGROUND, H, OBJID_CLIENT.0, s), None);
        assert_eq!(classify(EVENT_SYSTEM_FOREGROUND, 0, OBJID_WINDOW.0, s), None);
    }

    #[test]
    fn failed_post_does_not_stall_and_drain_rearms() {
        // Bogus notify window: PostMessageW fails, so nothing is marked as posted.
        NOTIFY.set(0x7fff_fff0);
        push(TrackEvent::Moved(H));
        assert!(!POSTED.get());
        push(TrackEvent::Destroyed(H));
        assert_eq!(drain_events(), vec![TrackEvent::Moved(H), TrackEvent::Destroyed(H)]);
        // Simulate a successful post still pending: drain re-arms.
        POSTED.set(true);
        push(TrackEvent::Moved(H));
        assert!(POSTED.get());
        assert_eq!(drain_events(), vec![TrackEvent::Moved(H)]);
        assert!(!POSTED.get());
        NOTIFY.set(0);
    }

    #[test]
    fn synthesize_only_in_mouse_mode_outside_native_drag() {
        use DragDetect::*;
        assert!(should_synthesize(MoveSizeOrMouse, false, false, true));
        assert!(!should_synthesize(MoveSize, false, false, true));
        assert!(!should_synthesize(MoveSizeOrMouse, true, false, true));
        assert!(!should_synthesize(MoveSizeOrMouse, false, true, true));
        assert!(!should_synthesize(MoveSizeOrMouse, false, false, false));
    }
}
