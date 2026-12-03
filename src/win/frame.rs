//! The frame window: owns the `Controller`, dispatches tracker events, draws the tab
//! strips and auto-hide bands (see `render.rs`), drives the overlay, the tray icon and
//! the open panel's chrome (see `panel.rs`).
//!
//! Re-entrancy: Win32 calls made while handling a message (cross-thread `ShowWindow`,
//! `DeferWindowPos`, `SetWindowPos`, `ReleaseCapture`...) can synchronously re-enter
//! this window procedure. The app state lives in a `RefCell` behind a `Box` whose raw
//! pointer is stored in `GWLP_USERDATA`; every message takes `try_borrow_mut()`.
//! On re-entry the borrow fails and the message is either deferred (re-posted / a
//! `WM_RESYNC` is posted) or left to `DefWindowProcW`. `DefWindowProcW` and every
//! modal loop (frame move/size loop, tray menu) run AFTER the borrow is dropped, so
//! messages dispatched by those loops are handled normally. The panel popups route
//! their messages to this same state (`panel.rs`), with the same rule.

#[path = "panel.rs"]
mod panel;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, VK_LBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::IsHungAppWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::attrs::{read_attrs, window_title};
use super::ops_win32::{Win32Ops, frame_bounds, window_rect};
use super::overlay::Overlay;
use super::render::{Renderer, TabIcon};
use super::tracker::{self, TrackEvent, Tracker, WM_TRACK};
use super::tray::{self, Tray, WM_TRAY};
use super::{hwnd as to_hwnd, raw};
use crate::candidate::is_dock_candidate;
use crate::config::{DRAG_DETECT, DragDetect, HIDE_MODE};
use crate::controller::Controller;
use crate::framehit::{FrameHit, PanelHit, frame_hit, panel_hit};
use crate::geom::{Point, Rect};
use crate::layout::{Computed, GroupId, Orientation, Side, SlotId, SplitterId};
use crate::ops::Hwnd;
use crate::safety::journal_path;
use panel::PanelChrome;

pub const CLASS: PCWSTR = w!("GDockRFrame");
pub const TITLE: PCWSTR = w!("GDockR");

const TIMER_DRAG: usize = 1;
const TIMER_SHUTDOWN: usize = 2;
/// Band tab hover (`panel.rs`): armed only while the cursor rests on a band tab.
const TIMER_HOVER: usize = 3;
/// One-shot: deferred `on_minmax` restore due (armed only while one is pending).
const TIMER_MINMAX: usize = 4;
const DRAG_TICK_MS: u32 = 16;
const SHUTDOWN_TICK_MS: u32 = 100;
/// Deferred frame sync + repaint (posted when a sync was skipped by re-entrancy).
const WM_RESYNC: u32 = WM_APP + 3;
/// Deferred capture check (a `WM_CAPTURECHANGED` arrived re-entrantly and was skipped).
const WM_CHECK_CAPTURE: u32 = WM_APP + 4;
/// `WM_MOUSELEAVE` (winuser.h; lives in the `UI_Controls` feature of the windows crate).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Tab drag starts beyond this distance (DIP) and only once the cursor leaves the strip.
const TAB_DRAG_THRESHOLD: f32 = 6.0;

thread_local! {
    /// Tracker events drained during a re-entrant `WM_TRACK` (handled on the next one).
    static PENDING: RefCell<Vec<TrackEvent>> = const { RefCell::new(Vec::new()) };
}

enum Mouse {
    Idle,
    ClosePress(SlotId),
    /// Pin pressed (group strip or panel header): acts on button-up over the same pin,
    /// so the release never lands on the window that moves under the cursor.
    PinPress(GroupId),
    /// Tab pressed in a strip, a band or the panel header; the drag starts beyond the
    /// threshold once the cursor leaves `area` (client coordinates).
    TabPress {
        slot: SlotId,
        start: Point,
        area: Rect,
    },
    /// Docked window dragged out of its strip; `grab` = cursor offset in its visible rect.
    TabDrag {
        hwnd: Hwnd,
        grab: Point,
    },
    Splitter {
        id: SplitterId,
        horizontal: bool,
        grab: i32,
    },
    /// Open panel's grip (popup) dragged; `extent` = grip thickness.
    PanelGrip {
        side: Side,
        grab: i32,
        extent: i32,
    },
}

enum After {
    None,
    Destroy,
    TrayMenu,
    ShowFrame,
}

struct AppState {
    hwnd: HWND,
    ctl: Controller<Win32Ops>,
    overlay: Option<Overlay>,
    tray: Tray,
    renderer: Option<Renderer>,
    chrome: Option<PanelChrome>,
    /// Band tab under the cursor while the hover timer runs.
    hover: Option<SlotId>,
    /// Application icon per slot, fetched once per docked window (`icon.rs`); the key
    /// window is the one it was fetched for (`None` result cached too: no retry).
    icons: HashMap<SlotId, (Hwnd, Option<TabIcon>)>,
    _tracker: Tracker,
    our_pid: u32,
    mouse: Mouse,
    drag_timer: bool,
    shutdown_timer: bool,
    minmax_timer: bool,
    /// Last (client in screen coords, scale, minimized) given to the controller.
    frame: (Rect, f32, bool),
    panic_test: bool,
    taskbar_created: u32,
}

struct Shared {
    state: RefCell<AppState>,
}

fn lparam_point(lp: LPARAM) -> Point {
    Point { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 }
}

fn cursor_pos() -> Point {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    Point { x: p.x, y: p.y }
}

fn invalidate(h: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(h), None, false);
    }
}

fn post(h: HWND, msg: u32, wp: usize) {
    unsafe {
        let _ = PostMessageW(Some(h), msg, WPARAM(wp), LPARAM(0));
    }
}

/// Client rect in screen coordinates, DPI scale, minimized.
fn frame_geometry(h: HWND) -> (Rect, f32, bool) {
    unsafe {
        let mut r = RECT::default();
        let _ = GetClientRect(h, &mut r);
        let mut tl = POINT::default();
        let _ = ClientToScreen(h, &mut tl);
        let dpi = GetDpiForWindow(h).max(96);
        (Rect::new(tl.x, tl.y, r.right, r.bottom), dpi as f32 / 96.0, IsIconic(h).as_bool())
    }
}

impl AppState {
    fn scale(&self) -> f32 {
        self.frame.1
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.scale()).round() as i32
    }

    fn to_client(&self, p: Point) -> Point {
        Point { x: p.x - self.frame.0.x, y: p.y - self.frame.0.y }
    }

    fn sync_frame(&mut self, force: bool) {
        let g = frame_geometry(self.hwnd);
        if g == self.frame && !force {
            return;
        }
        self.frame = g;
        self.ctl.on_frame_changed(g.0, g.1, g.2);
        self.refresh_overlay();
        invalidate(self.hwnd);
    }

    fn refresh_overlay(&mut self) {
        let client = self.frame.0;
        if let Some(o) = &mut self.overlay {
            o.update(self.ctl.overlay(), client);
        }
    }

    fn set_drag_timer(&mut self, on: bool) {
        if on == self.drag_timer {
            return;
        }
        unsafe {
            if on {
                SetTimer(Some(self.hwnd), TIMER_DRAG, DRAG_TICK_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_DRAG);
            }
        }
        self.drag_timer = on;
    }

    /// Timer and overlay follow the controller's drag state.
    fn after_drag_change(&mut self) {
        let dragging = self.ctl.dragged().is_some();
        self.set_drag_timer(dragging && !matches!(self.mouse, Mouse::TabDrag { .. }));
        self.refresh_overlay();
        invalidate(self.hwnd);
    }

    fn refresh_title(&mut self, h: Hwnd) -> bool {
        let Some(slot) = self.ctl.slot_of(h) else { return false };
        // Non-blocking read (no message sent to the window, see `window_title`).
        let title = window_title(h);
        if self.ctl.slot(slot).is_some_and(|s| s.title == title) {
            return false;
        }
        self.ctl.on_set_title(h, title);
        true
    }

    /// One-shot timer at the controller's next deferred min/max restore; none at rest.
    fn arm_minmax_timer(&mut self) {
        match self.ctl.next_minmax_deadline() {
            Some(d) => {
                let ms = d.saturating_duration_since(Instant::now()).as_millis().clamp(1, 1000) as u32;
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_MINMAX, ms, None);
                }
                self.minmax_timer = true;
            }
            None if self.minmax_timer => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_MINMAX);
                }
                self.minmax_timer = false;
            }
            None => {}
        }
    }

    /// Ends the drag of `h` at the current cursor; post-dock title / post-undock focus.
    fn finish_drag(&mut self, h: Hwnd) {
        let was_docked = self.ctl.slot_of(h).is_some();
        let cursor = cursor_pos();
        let rect = frame_bounds(h).unwrap_or_default();
        self.ctl.on_drag_end(h, cursor, rect);
        let docked = self.ctl.slot_of(h).is_some();
        if docked && !was_docked {
            self.refresh_title(h);
        }
        if was_docked && !docked {
            // The hide/show cycle of the release loses focus: give it back to the window.
            unsafe {
                let _ = SetForegroundWindow(to_hwnd(h));
            }
        }
        self.after_drag_change();
    }

    fn on_track(&mut self, ev: TrackEvent) {
        match ev {
            TrackEvent::DragStart(h) => {
                // A drag of ANOTHER window still in progress is stale (its MOVESIZEEND was
                // lost: only one move-size loop runs at a time): the controller cancels it.
                if self.ctl.is_closing() || self.ctl.dragged() == Some(h) || matches!(self.mouse, Mouse::TabDrag { .. })
                {
                    return;
                }
                let attrs = read_attrs(h, self.our_pid);
                if attrs.is_ours {
                    return;
                }
                let candidate = is_dock_candidate(&attrs);
                let rect = frame_bounds(h).unwrap_or_default();
                self.ctl.on_drag_start(h, candidate, rect);
                if self.ctl.dragged() == Some(h) {
                    self.ctl.on_drag_move(cursor_pos(), Some(rect));
                }
                self.after_drag_change();
            }
            TrackEvent::Moved(h) => {
                if self.ctl.dragged() == Some(h) {
                    // Current visible rect: lets the controller tell a resize from a move.
                    // A docked window resized by its own edge resizes its box live.
                    if self.ctl.on_drag_move(cursor_pos(), frame_bounds(h)) {
                        invalidate(self.hwnd);
                    }
                    self.refresh_overlay();
                } else if self.ctl.slot_of(h).is_some() && unsafe { IsZoomed(to_hwnd(h)).as_bool() } {
                    // Docked window maximized by its own caption (no WinEvent for that).
                    self.ctl.on_minmax(h, Instant::now());
                }
            }
            TrackEvent::Minimized(h) => {
                if self.ctl.slot_of(h).is_some() {
                    self.ctl.on_minmax(h, Instant::now());
                    invalidate(self.hwnd);
                }
            }
            TrackEvent::DragEnd(h) => {
                if self.ctl.dragged() == Some(h) && !matches!(self.mouse, Mouse::TabDrag { .. }) {
                    self.finish_drag(h);
                }
            }
            TrackEvent::Destroyed(h) => {
                if self.ctl.slot_of(h).is_none() && self.ctl.dragged() != Some(h) {
                    return;
                }
                if matches!(self.mouse, Mouse::TabDrag { hwnd, .. } if hwnd == h) {
                    self.mouse = Mouse::Idle;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                self.ctl.on_destroyed(h);
                self.after_drag_change();
            }
            TrackEvent::TitleChanged(h) => {
                if self.refresh_title(h) {
                    invalidate(self.hwnd);
                }
            }
            // Our own windows never come here (WINEVENT_SKIPOWNPROCESS): frame clicks
            // close the panel in `mouse_down`, popup clicks never activate.
            TrackEvent::Foreground(h) => self.ctl.on_foreground(h),
        }
    }

    fn drag_tick(&mut self) {
        let Some(h) = self.ctl.dragged() else {
            self.set_drag_timer(false);
            return;
        };
        if DRAG_DETECT == DragDetect::MoveSizeOrMouse
            && tracker::synthetic_drag() == Some(h)
            && unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } >= 0
        {
            tracker::end_synthetic_drag();
            self.finish_drag(h);
            return;
        }
        if self.ctl.on_drag_move(cursor_pos(), frame_bounds(h)) {
            invalidate(self.hwnd);
        }
        self.refresh_overlay();
    }

    // ---- mouse (tab strips, splitters) ------------------------------------

    /// A tab drag left over (lost button-up / capture) must be ended, not overwritten.
    fn end_stale_drag(&mut self) {
        if let Mouse::TabDrag { hwnd, .. } = std::mem::replace(&mut self.mouse, Mouse::Idle) {
            self.finish_drag(hwnd);
        }
    }

    fn mouse_down(&mut self, p: Point) {
        if self.ctl.is_closing() {
            return;
        }
        self.end_stale_drag();
        self.cancel_hover();
        let computed = self.ctl.computed();
        let hit = frame_hit(&computed, p, self.scale());
        // Any click in the frame but on a band tab closes the open panel (the tracker
        // skips our process: no Foreground event for the frame).
        if !matches!(hit, FrameHit::BandTab(_)) {
            self.ctl.close_panel();
        }
        invalidate(self.hwnd);
        self.mouse = match hit {
            FrameHit::TabClose(s) => Mouse::ClosePress(s),
            FrameHit::Tab(s) => {
                self.ctl.on_tab_clicked(s);
                let area = computed.groups.iter().find(|g| g.slots.contains(&s)).map_or(Rect::default(), |g| g.strip);
                Mouse::TabPress { slot: s, start: p, area }
            }
            FrameHit::BandTab(s) => {
                self.ctl.on_band_tab(s);
                let area = self.band_tab_rect(&computed, s).unwrap_or_default();
                Mouse::TabPress { slot: s, start: p, area }
            }
            FrameHit::Pin(g) => Mouse::PinPress(g),
            FrameHit::Splitter(id) => {
                let Some(g) = computed.splitters.iter().find(|s| s.id == id) else { return };
                let horizontal = g.orientation == Orientation::Horizontal;
                let grab = if horizontal { p.x - g.rect.x } else { p.y - g.rect.y };
                Mouse::Splitter { id, horizontal, grab }
            }
            FrameHit::None => return,
        };
        unsafe {
            SetCapture(self.hwnd);
        }
    }

    fn mouse_move(&mut self, p: Point) {
        match &self.mouse {
            Mouse::TabPress { slot, start, area } => {
                let (slot, start) = (*slot, *start);
                let moved = (p.x - start.x).abs().max((p.y - start.y).abs()) > self.px(TAB_DRAG_THRESHOLD);
                if moved && !area.contains(p) {
                    self.begin_tab_drag(slot);
                }
            }
            Mouse::PanelGrip { side, grab, extent } => {
                let (side, grab, extent) = (*side, *grab, *extent);
                self.grip_move(side, grab, extent, p);
            }
            Mouse::TabDrag { hwnd, grab } => {
                let (h, grab) = (*hwnd, *grab);
                let cursor = cursor_pos();
                move_visible_to(h, Point { x: cursor.x - grab.x, y: cursor.y - grab.y });
                self.ctl.on_drag_move(cursor, None);
                self.refresh_overlay();
            }
            Mouse::Splitter { id, horizontal, grab } => {
                let pos = if *horizontal { p.x } else { p.y } - grab;
                let id = id.clone();
                self.ctl.on_splitter_drag(&id, pos);
                invalidate(self.hwnd);
            }
            Mouse::Idle => self.hover_move(p),
            Mouse::ClosePress(_) | Mouse::PinPress(_) => {}
        }
    }

    fn begin_tab_drag(&mut self, slot: SlotId) {
        let Some(h) = self.ctl.slot(slot).and_then(|s| s.hwnd) else { return };
        let Some(fb) = frame_bounds(h) else { return };
        self.ctl.on_drag_start(h, true, fb);
        if self.ctl.dragged() != Some(h) {
            return;
        }
        let grab = Point { x: self.px(100.0).min(fb.w / 2), y: self.px(12.0).min(fb.h / 2) };
        self.mouse = Mouse::TabDrag { hwnd: h, grab };
        let cursor = cursor_pos();
        move_visible_to(h, Point { x: cursor.x - grab.x, y: cursor.y - grab.y });
        self.ctl.on_drag_move(cursor, None);
        self.after_drag_change();
    }

    fn mouse_up(&mut self, p: Point) {
        let mouse = std::mem::replace(&mut self.mouse, Mouse::Idle);
        match mouse {
            Mouse::PinPress(g) => {
                if self.released_on(p, FrameHit::Pin(g), PanelHit::Pin(g)) {
                    self.ctl.on_pin_clicked(g);
                    invalidate(self.hwnd);
                }
            }
            Mouse::ClosePress(s) => {
                if self.released_on(p, FrameHit::TabClose(s), PanelHit::TabClose(s)) {
                    self.ctl.on_slot_close(s);
                    invalidate(self.hwnd);
                }
            }
            Mouse::TabDrag { hwnd, .. } => self.finish_drag(hwnd),
            _ => {}
        }
        unsafe {
            let _ = ReleaseCapture();
        }
    }

    /// Button released over the pressed element: a group strip one, or the panel header
    /// one (the press moved the capture to the frame; same client coordinates).
    fn released_on(&self, p: Point, frame: FrameHit, panel: PanelHit) -> bool {
        let c = self.ctl.computed();
        c.panel.as_ref().is_some_and(|pg| panel_hit(pg, p, self.scale()) == panel)
            || frame_hit(&c, p, self.scale()) == frame
    }

    /// Capture taken away (Alt-Tab, focus steal...): every mouse state is reset; a tab
    /// drag is ended where the cursor is. (Our own `ReleaseCapture` sets `Idle` first.)
    fn capture_lost(&mut self) {
        match std::mem::replace(&mut self.mouse, Mouse::Idle) {
            Mouse::TabDrag { hwnd, .. } => self.finish_drag(hwnd),
            Mouse::Idle => {}
            Mouse::ClosePress(_)
            | Mouse::PinPress(_)
            | Mouse::TabPress { .. }
            | Mouse::Splitter { .. }
            | Mouse::PanelGrip { .. } => invalidate(self.hwnd),
        }
    }

    fn set_cursor(&self) -> bool {
        let p = self.to_client(cursor_pos());
        let computed = self.ctl.computed();
        let FrameHit::Splitter(id) = frame_hit(&computed, p, self.scale()) else { return false };
        let Some(g) = computed.splitters.iter().find(|s| s.id == id) else { return false };
        let shape = if g.orientation == Orientation::Horizontal { IDC_SIZEWE } else { IDC_SIZENS };
        unsafe {
            if let Ok(c) = LoadCursorW(None, shape) {
                SetCursor(Some(c));
            }
        }
        true
    }

    // ---- painting ----------------------------------------------------------

    /// Fetches the icon of every newly docked window; forgets removed slots. A slot whose
    /// window is gone keeps its icon (greyed tab).
    pub(super) fn sync_icons(&mut self, c: &Computed) {
        let slots: HashSet<SlotId> = c
            .groups
            .iter()
            .flat_map(|g| g.slots.iter())
            .chain(c.bands.iter().flat_map(|b| b.groups.iter().flat_map(|(_, s)| s.iter())))
            .chain(c.panel.iter().flat_map(|p| p.group.slots.iter()))
            .copied()
            .collect();
        self.icons.retain(|s, _| slots.contains(s));
        let large = self.scale() > 1.0;
        for s in slots {
            let Some(h) = self.ctl.slot(s).and_then(|x| x.hwnd) else { continue };
            if self.icons.get(&s).is_none_or(|(w, _)| *w != h) {
                self.icons.insert(s, (h, super::icon::fetch(h, large)));
            }
        }
    }

    pub(super) fn icon(&self, s: SlotId) -> Option<TabIcon> {
        self.icons.get(&s).and_then(|(_, i)| i.clone())
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(self.hwnd, &mut ps);
            let computed = self.ctl.computed();
            self.sync_icons(&computed);
            let scene = self.scene(&computed);
            let scale = self.scale();
            if let Some(r) = &mut self.renderer {
                r.render(self.hwnd, &scene, scale);
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    // ---- lifecycle ----------------------------------------------------------

    /// A minimized frame hides its owned windows (Native mode): restore it first so a
    /// closing app's "save?" dialog, and every released window, can be seen.
    fn restore_if_iconic(&mut self) {
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
        }
        self.sync_frame(true);
    }

    fn close(&mut self) -> After {
        if self.ctl.is_closing() {
            return After::None;
        }
        if let Mouse::TabDrag { hwnd, .. } = std::mem::replace(&mut self.mouse, Mouse::Idle) {
            self.finish_drag(hwnd);
        }
        self.cancel_hover();
        self.restore_if_iconic();
        self.ctl.begin_shutdown(Instant::now());
        self.set_drag_timer(false);
        if let Some(o) = &mut self.overlay {
            o.hide();
        }
        if self.ctl.shutdown_tick(Instant::now()) {
            return After::Destroy;
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SHUTDOWN, SHUTDOWN_TICK_MS, None);
        }
        self.shutdown_timer = true;
        After::None
    }

    fn command(&mut self, id: usize) {
        match id {
            tray::ID_RELEASE_ALL => {
                self.mouse = Mouse::Idle;
                self.restore_if_iconic();
                self.ctl.release_all();
                self.after_drag_change();
            }
            tray::ID_QUIT => post(self.hwnd, WM_CLOSE, 0),
            tray::ID_PANIC_TEST if self.panic_test => panic!("Panic test (menu du tray)"),
            _ => {}
        }
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<LRESULT>, After) {
        let out = self.dispatch(msg, wp, lp);
        // Messages that may relayout (or re-raise the panel window): the panel chrome
        // follows. Cheap no-op when nothing changed.
        if matches!(
            msg,
            WM_TRACK
                | WM_RESYNC
                | WM_WINDOWPOSCHANGED
                | WM_SIZE
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_MOUSEMOVE
                | WM_CAPTURECHANGED
                | WM_CHECK_CAPTURE
                | WM_TIMER
                | WM_COMMAND
                | WM_NCLBUTTONDOWN
        ) {
            self.sync_chrome();
        }
        out
    }

    fn dispatch(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> (Option<LRESULT>, After) {
        let done = Some(LRESULT(0));
        match msg {
            WM_TRACK => {
                let mut events = PENDING.with_borrow_mut(std::mem::take);
                events.extend(tracker::drain_events());
                for ev in events {
                    self.on_track(ev);
                }
                self.arm_minmax_timer();
            }
            WM_RESYNC => self.sync_frame(true),
            // Let DefWindowProc also emit WM_SIZE / WM_MOVE.
            WM_WINDOWPOSCHANGED => {
                self.sync_frame(false);
                return (None, After::None);
            }
            WM_SIZE => {
                if let Some(r) = &mut self.renderer {
                    r.resize(self.hwnd);
                }
                self.sync_frame(false);
                invalidate(self.hwnd);
            }
            WM_PAINT => self.paint(),
            WM_ERASEBKGND => return (Some(LRESULT(1)), After::None),
            WM_LBUTTONDOWN => self.mouse_down(lparam_point(lp)),
            WM_MOUSEMOVE => self.mouse_move(lparam_point(lp)),
            WM_LBUTTONUP => self.mouse_up(lparam_point(lp)),
            WM_MOUSELEAVE => self.cancel_hover(),
            WM_NCLBUTTONDOWN => {
                // Caption / borders: also "elsewhere in the frame".
                self.cancel_hover();
                self.ctl.close_panel();
                return (None, After::None);
            }
            WM_CAPTURECHANGED => {
                // lParam = window gaining the capture (ourselves: nothing lost).
                if lp.0 != self.hwnd.0 as isize {
                    self.capture_lost();
                }
            }
            WM_CHECK_CAPTURE => {
                if unsafe { GetCapture() } != self.hwnd {
                    self.capture_lost();
                }
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT && self.set_cursor() {
                    return (Some(LRESULT(1)), After::None);
                }
                return (None, After::None);
            }
            WM_TIMER => match wp.0 {
                TIMER_DRAG => self.drag_tick(),
                TIMER_HOVER => self.hover_tick(),
                TIMER_MINMAX => {
                    self.ctl.minmax_tick(Instant::now());
                    invalidate(self.hwnd);
                    self.arm_minmax_timer();
                }
                TIMER_SHUTDOWN if self.ctl.shutdown_tick(Instant::now()) => {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_SHUTDOWN);
                    }
                    self.shutdown_timer = false;
                    return (done, After::Destroy);
                }
                _ => {}
            },
            WM_CLOSE => return (done, self.close()),
            WM_QUERYENDSESSION => return (Some(LRESULT(1)), After::None),
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    self.ctl.release_all();
                }
            }
            WM_COMMAND => self.command(wp.0 & 0xFFFF),
            WM_TRAY => match (lp.0 & 0xFFFF) as u32 {
                WM_RBUTTONUP | WM_CONTEXTMENU => return (done, After::TrayMenu),
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => return (done, After::ShowFrame),
                _ => {}
            },
            WM_DESTROY => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_DRAG);
                    let _ = KillTimer(Some(self.hwnd), TIMER_SHUTDOWN);
                    let _ = KillTimer(Some(self.hwnd), TIMER_HOVER);
                    let _ = KillTimer(Some(self.hwnd), TIMER_MINMAX);
                    PostQuitMessage(0);
                }
                self.drag_timer = false;
                self.shutdown_timer = false;
                self.hover = None;
                self.minmax_timer = false;
                self.tray.remove();
                if let Some(o) = &mut self.overlay {
                    o.hide();
                }
            }
            m if m == self.taskbar_created && m != 0 => self.tray.add(),
            _ => return (None, After::None),
        }
        (done, After::None)
    }
}

/// Moves `h` so that its VISIBLE (DWM) top-left lands on `tl` (screen), size unchanged.
/// Synchronous (an async move could land after the controller's synchronous placement
/// at drop time), except for a hung window, which must never block us.
fn move_visible_to(h: Hwnd, tl: Point) {
    let (Some(wr), Some(fb)) = (window_rect(h), frame_bounds(h)) else { return };
    let (x, y) = (wr.x + tl.x - fb.x, wr.y + tl.y - fb.y);
    unsafe {
        let w = to_hwnd(h);
        let mut flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        if IsHungAppWindow(w).as_bool() {
            flags |= SWP_ASYNCWINDOWPOS;
        }
        let _ = SetWindowPos(w, None, x, y, 0, 0, flags);
    }
}

/// Messages arriving while the state is already borrowed (synchronous re-entry).
fn reentrant(h: HWND, msg: u32, wp: WPARAM) -> Option<LRESULT> {
    match msg {
        WM_TRACK => {
            // Drain now (re-arms the tracker post) and handle on the re-posted WM_TRACK.
            let evs = tracker::drain_events();
            PENDING.with_borrow_mut(|p| p.extend(evs));
            post(h, WM_TRACK, 0);
            Some(LRESULT(0))
        }
        WM_WINDOWPOSCHANGED | WM_SIZE | WM_PAINT => {
            post(h, WM_RESYNC, 0);
            None
        }
        WM_CLOSE | WM_COMMAND => {
            post(h, msg, wp.0);
            Some(LRESULT(0))
        }
        WM_CAPTURECHANGED => {
            // Re-checked once the state is free (GetCapture() may be ours again by then).
            post(h, WM_CHECK_CAPTURE, 0);
            None
        }
        WM_TIMER | WM_TRAY => Some(LRESULT(0)),
        _ => None,
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_DPICHANGED {
            // No state needed; the resulting WM_WINDOWPOSCHANGED re-syncs the controller.
            let r = &*(lp.0 as *const RECT);
            let _ =
                SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            invalidate(h);
            return LRESULT(0);
        }
        let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Shared;
        if ptr.is_null() {
            return DefWindowProcW(h, msg, wp, lp);
        }
        let shared = &*ptr;
        let (res, after) = match shared.state.try_borrow_mut() {
            Ok(mut st) => st.handle(msg, wp, lp),
            Err(_) => (reentrant(h, msg, wp), After::None),
        };
        // The borrow is released here: modal loops below may re-enter freely.
        match after {
            After::None => {}
            After::Destroy => {
                let _ = DestroyWindow(h);
            }
            After::TrayMenu => {
                let panic_test = shared.state.try_borrow().is_ok_and(|s| s.panic_test);
                let cmd = tray::show_menu(h, panic_test);
                if cmd != 0 {
                    post(h, WM_COMMAND, cmd);
                }
            }
            After::ShowFrame => {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
            }
        }
        res.unwrap_or_else(|| DefWindowProcW(h, msg, wp, lp))
    }
}

/// Creates the frame, overlay, tray and tracker, then runs the message loop.
/// Returns the process exit code.
pub fn run(panic_test: bool) -> i32 {
    unsafe {
        // WIC (tab icons) and the shell need COM on this (UI) thread.
        // Failure (e.g. RPC_E_CHANGED_MODE) only costs the tab icons: logged, not fatal.
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() {
            let msg = format!("GDockR: CoInitializeEx failed ({:#010x}): no tab icons\n\0", hr.0);
            let wide: Vec<u16> = msg.encode_utf16().collect();
            OutputDebugStringW(PCWSTR(wide.as_ptr()));
        }
        let Ok(module) = GetModuleHandleW(None) else { return 1 };
        let inst: HINSTANCE = module.into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            hIcon: tray::app_icon(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            TITLE,
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1280,
            800,
            None,
            None,
            Some(inst),
            None,
        ) else {
            return 1;
        };
        // 1280x800 DIP at the monitor's DPI.
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            (1280.0 * scale).round() as i32,
            (800.0 * scale).round() as i32,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );

        let frame = raw(hwnd);
        let state = AppState {
            hwnd,
            ctl: Controller::new(Win32Ops::new(frame, HIDE_MODE), frame, Some(journal_path())),
            overlay: Overlay::create(),
            tray: Tray::new(hwnd),
            renderer: Renderer::new().ok(),
            chrome: PanelChrome::create(hwnd),
            hover: None,
            icons: HashMap::new(),
            _tracker: tracker::start_tracker(hwnd),
            our_pid: GetCurrentProcessId(),
            mouse: Mouse::Idle,
            drag_timer: false,
            shutdown_timer: false,
            minmax_timer: false,
            frame: (Rect::default(), 1.0, false),
            panic_test,
            taskbar_created: tray::taskbar_created_msg(),
        };
        let ptr = Box::into_raw(Box::new(Shared { state: RefCell::new(state) }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        (*ptr).state.borrow_mut().sync_frame(true);
        let _ = ShowWindow(hwnd, SW_SHOWDEFAULT);
        let _ = UpdateWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // The window is destroyed: no more messages can reach the state.
        drop(Box::from_raw(ptr));
        msg.wParam.0 as i32
    }
}

/// Brings an already running instance's frame to the foreground (single instance).
pub fn activate_existing() {
    unsafe {
        // Frame class of the pre-rename ("DockEveryThing") builds, see main.rs.
        let found = FindWindowW(CLASS, None).or_else(|_| FindWindowW(w!("DockEveryThingFrame"), None));
        if let Ok(h) = found {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
        }
    }
}
