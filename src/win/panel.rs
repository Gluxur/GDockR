//! Auto-hide panels on the frame side: scene views (strips with pins, bands), the
//! band-tab hover timer, and the chrome of the open panel. Declared as a child module of `frame` (it extends
//! `AppState`, which stays private to the frame).
//!
//! The open panel's window is a third-party window placed over the frame content by
//! the controller. Its tab strip ("header") and its resize grip are two `WS_POPUP`
//! windows owned by the frame (`WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, `MA_NOACTIVATE`):
//! clicking them never activates anything, so no Foreground event closes the panel.
//! They store the frame `HWND` in `GWLP_USERDATA` and route paint/mouse messages to the
//! frame's state with the same `try_borrow_mut` pattern as the frame itself. Presses
//! that start a gesture (tab press, close press, grip drag) move the mouse capture to
//! the frame, which then sees the rest of the gesture in its own client coordinates
//! (the popups sit exactly on `computed.panel` rects, client -> screen).

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::{AppState, Mouse, Shared, TIMER_HOVER, invalidate, lparam_point};
use crate::framehit::{FrameHit, PanelHit, band_tab_rects, frame_hit, panel_hit, pin_rect, tab_rects};
use crate::geom::{Point, Rect};
use crate::layout::{Computed, GroupGeom, PanelGeom, Side, SlotId};
use crate::win::hwnd as to_hwnd;
use crate::win::render::{BandTabView, BandView, GroupView, Renderer, Scene, TabView};

const CLASS: PCWSTR = w!("GDockRPanelChrome");
/// Band tab hovered this long opens its panel.
const HOVER_MS: u32 = 400;
/// Posted to a popup whose WM_PAINT arrived re-entrantly (repainted later).
const WM_REPAINT: u32 = WM_APP + 5;
/// Grip colour (`#2D2D30`, COLORREF is 0x00BBGGRR).
const GRIP_COLOR: u32 = 0x00302D2D;

/// Header + grip popups of the open panel.
pub(super) struct PanelChrome {
    header: HWND,
    grip: HWND,
    renderer: Option<Renderer>,
    grip_brush: HBRUSH,
    shown: bool,
    /// Last placement (screen rects of header, grip).
    placed: Option<(Rect, Rect)>,
    /// Last header content drawn (repaint only when it changes).
    view: Option<GroupView>,
    side: Side,
    /// Open panel slot last seen (the frame repaints its bands when it changes).
    open: Option<SlotId>,
}

impl Drop for PanelChrome {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.grip_brush.into());
        }
    }
}

fn offset(r: Rect, by: Rect) -> Rect {
    Rect::new(r.x + by.x, r.y + by.y, r.w, r.h)
}

/// `a` is above `b` in the z-order (walks up from `b`).
fn is_above(a: HWND, b: HWND) -> bool {
    let mut cur = b;
    unsafe {
        for _ in 0..4096 {
            match GetWindow(cur, GW_HWNDPREV) {
                Ok(prev) if !prev.is_invalid() => {
                    if prev == a {
                        return true;
                    }
                    cur = prev;
                }
                _ => break,
            }
        }
    }
    false
}

/// Active slot of the open panel.
pub(super) fn open_slot(c: &Computed) -> Option<SlotId> {
    c.panel.as_ref().and_then(|p| p.group.slots.get(p.group.active).copied())
}

impl PanelChrome {
    pub(super) fn create(frame: HWND) -> Option<PanelChrome> {
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(popup_proc),
                hInstance: inst,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let make = || {
                let h = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    CLASS,
                    None,
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    Some(frame), // owner
                    None,
                    Some(inst),
                    None,
                )
                .ok()?;
                SetWindowLongPtrW(h, GWLP_USERDATA, frame.0 as isize);
                Some(h)
            };
            let header = make()?;
            let Some(grip) = make() else {
                let _ = DestroyWindow(header);
                return None;
            };
            Some(PanelChrome {
                header,
                grip,
                renderer: Renderer::new().ok(),
                grip_brush: CreateSolidBrush(COLORREF(GRIP_COLOR)),
                shown: false,
                placed: None,
                view: None,
                side: Side::Left,
                open: None,
            })
        }
    }

    fn hide(&mut self) {
        if !self.shown {
            return;
        }
        unsafe {
            let _ = ShowWindow(self.header, SW_HIDE);
            let _ = ShowWindow(self.grip, SW_HIDE);
        }
        self.shown = false;
        self.placed = None;
    }

    /// Shows/places both popups above `under` (the panel window). No-op when already
    /// there and above it: called after every relayout-capable message.
    fn place(&mut self, header: Rect, grip: Rect, under: Option<HWND>) {
        let above = |w: HWND| under.is_none_or(|u| is_above(w, u));
        if self.shown && self.placed == Some((header, grip)) && above(self.header) && above(self.grip) {
            return;
        }
        let resized = self.placed.is_none_or(|(h, _)| (h.w, h.h) != (header.w, header.h));
        unsafe {
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER;
            for (h, r) in [(self.header, header), (self.grip, grip)] {
                let _ = SetWindowPos(h, Some(HWND_TOP), r.x, r.y, r.w, r.h, flags);
            }
        }
        if resized && let Some(r) = &mut self.renderer {
            r.resize(self.header);
        }
        self.shown = true;
        self.placed = Some((header, grip));
    }
}

impl AppState {
    /// Tab strip of a group (tree group: `pinned`; open panel header: not pinned).
    pub(super) fn group_view(&self, g: &GroupGeom, pinned: bool) -> GroupView {
        let scale = self.scale();
        GroupView {
            strip: g.strip,
            tabs: tab_rects(g, scale)
                .into_iter()
                .enumerate()
                .map(|(i, (id, rect, close))| {
                    let slot = self.ctl.slot(id);
                    TabView {
                        rect,
                        close,
                        title: slot.map(|s| s.title.clone()).unwrap_or_default(),
                        active: i == g.active,
                        empty: slot.is_none_or(|s| s.hwnd.is_none()),
                        icon: self.icon(id),
                    }
                })
                .collect(),
            pin: Some(pin_rect(g.strip, scale)),
            pinned,
        }
    }

    pub(super) fn scene(&self, computed: &Computed) -> Scene {
        Scene {
            groups: computed.groups.iter().map(|g| self.group_view(g, true)).collect(),
            splitters: computed.splitters.iter().map(|s| s.rect).collect(),
            bands: self.band_views(computed),
        }
    }

    /// Bands of the frame scene (open panel tab highlighted).
    pub(super) fn band_views(&self, c: &Computed) -> Vec<BandView> {
        let open = open_slot(c);
        let scale = self.scale();
        c.bands
            .iter()
            .map(|b| BandView {
                side: b.side,
                rect: b.rect,
                tabs: band_tab_rects(b, scale)
                    .into_iter()
                    .map(|(id, rect)| BandTabView {
                        rect,
                        title: self.ctl.slot(id).map(|s| s.title.clone()).unwrap_or_default(),
                        open: open == Some(id),
                        icon: self.icon(id),
                    })
                    .collect(),
            })
            .collect()
    }

    /// Band tab rect of `slot` (client), for the drag threshold.
    pub(super) fn band_tab_rect(&self, c: &Computed, slot: SlotId) -> Option<Rect> {
        c.bands.iter().flat_map(|b| band_tab_rects(b, self.scale())).find(|(id, _)| *id == slot).map(|(_, r)| r)
    }

    /// Header view in header-popup coordinates (strip at the origin).
    fn header_view(&self, p: &PanelGeom) -> GroupView {
        let mut g = p.group.clone();
        g.strip.x = 0;
        g.strip.y = 0;
        self.group_view(&g, false)
    }

    /// Popups follow the controller: placed/raised when a panel is open, hidden
    /// otherwise; bands and header repainted when what they show changes.
    pub(super) fn sync_chrome(&mut self) {
        let computed = self.ctl.computed();
        self.sync_icons(&computed);
        let open = open_slot(&computed);
        let panel = computed.panel.as_ref().filter(|_| !self.frame.2 && !self.ctl.is_closing());
        let view = panel.map(|p| self.header_view(p));
        let under = self.ctl.panel_window().map(to_hwnd);
        let client = self.frame.0;
        let frame = self.hwnd;
        let Some(chrome) = &mut self.chrome else { return };
        if chrome.open != open {
            chrome.open = open;
            invalidate(frame);
        }
        let (Some(p), Some(view)) = (panel, view) else {
            chrome.hide();
            chrome.view = None;
            return;
        };
        chrome.side = p.side;
        chrome.place(offset(p.group.strip, client), offset(p.grip, client), under);
        if chrome.view.as_ref() != Some(&view) {
            chrome.view = Some(view);
            invalidate(chrome.header);
        }
    }

    // ---- band tab hover (single 400 ms timer, only while hovering) ------------

    pub(super) fn hover_move(&mut self, p: Point) {
        let computed = self.ctl.computed();
        match frame_hit(&computed, p, self.scale()) {
            FrameHit::BandTab(s) if open_slot(&computed) != Some(s) => {
                if self.hover == Some(s) {
                    return;
                }
                self.hover = Some(s);
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_HOVER, HOVER_MS, None);
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            _ => self.cancel_hover(),
        }
    }

    pub(super) fn cancel_hover(&mut self) {
        if self.hover.take().is_some() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_HOVER);
            }
        }
    }

    pub(super) fn hover_tick(&mut self) {
        let Some(s) = self.hover else {
            self.cancel_hover();
            return;
        };
        self.cancel_hover();
        if self.ctl.is_closing() {
            return;
        }
        let p = self.to_client(super::cursor_pos());
        if matches!(self.mouse, Mouse::Idle) && frame_hit(&self.ctl.computed(), p, self.scale()) == FrameHit::BandTab(s)
        {
            self.ctl.on_band_tab(s);
            invalidate(self.hwnd);
        }
    }

    // ---- popups ------------------------------------------------------------

    fn popup_down(&mut self, popup: HWND, q: Point) {
        let Some(chrome) = &self.chrome else { return };
        let is_header = popup == chrome.header;
        let Some(panel) = self.ctl.computed().panel else { return };
        self.end_stale_drag();
        self.cancel_hover();
        if is_header {
            let p = Point { x: q.x + panel.group.strip.x, y: q.y + panel.group.strip.y };
            self.mouse = match panel_hit(&panel, p, self.scale()) {
                PanelHit::TabClose(s) => Mouse::ClosePress(s),
                PanelHit::Tab(s) => {
                    self.ctl.on_tab_clicked(s);
                    Mouse::TabPress { slot: s, start: p, area: panel.group.strip }
                }
                PanelHit::Pin(g) => Mouse::PinPress(g),
                PanelHit::None => return,
            };
        } else {
            let horizontal = matches!(panel.side, Side::Left | Side::Right);
            let (grab, extent) = if horizontal { (q.x, panel.grip.w) } else { (q.y, panel.grip.h) };
            self.mouse = Mouse::PanelGrip { side: panel.side, grab, extent };
        }
        // The rest of the gesture is seen by the frame, in its client coordinates.
        unsafe {
            SetCapture(self.hwnd);
        }
    }

    /// Grip drag: `p` in frame client coordinates.
    pub(super) fn grip_move(&mut self, side: Side, grab: i32, extent: i32, p: Point) {
        let pos = match side {
            Side::Left => p.x - grab,
            Side::Top => p.y - grab,
            Side::Right => p.x - grab + extent,
            Side::Bottom => p.y - grab + extent,
        };
        self.ctl.on_panel_resize(pos);
    }

    fn paint_popup(&mut self, popup: HWND) {
        let computed = self.ctl.computed();
        let scale = self.scale();
        let scene = Scene {
            groups: computed.panel.as_ref().map(|p| self.header_view(p)).into_iter().collect(),
            ..Default::default()
        };
        let Some(chrome) = &mut self.chrome else { return };
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(popup, &mut ps);
            if popup == chrome.header {
                if let Some(r) = &mut chrome.renderer {
                    r.render(popup, &scene, scale);
                }
            } else {
                let mut rc = RECT::default();
                let _ = GetClientRect(popup, &mut rc);
                FillRect(hdc, &rc, chrome.grip_brush);
            }
            let _ = EndPaint(popup, &ps);
        }
    }

    fn popup(&mut self, popup: HWND, msg: u32, lp: LPARAM) -> Option<LRESULT> {
        let r = match msg {
            WM_PAINT => {
                self.paint_popup(popup);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                self.popup_down(popup, lparam_point(lp));
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let chrome = self.chrome.as_ref()?;
                if popup != chrome.grip {
                    return None;
                }
                let shape = if matches!(chrome.side, Side::Left | Side::Right) { IDC_SIZEWE } else { IDC_SIZENS };
                unsafe {
                    if let Ok(c) = LoadCursorW(None, shape) {
                        SetCursor(Some(c));
                    }
                }
                LRESULT(1)
            }
            _ => return None,
        };
        if msg == WM_LBUTTONDOWN {
            self.sync_chrome();
        }
        Some(r)
    }
}

/// Routes a popup message to the frame state (see module docs).
fn route(frame: HWND, popup: HWND, msg: u32, lp: LPARAM) -> Option<LRESULT> {
    unsafe {
        let ptr = GetWindowLongPtrW(frame, GWLP_USERDATA) as *const Shared;
        if ptr.is_null() {
            return None;
        }
        match (*ptr).state.try_borrow_mut() {
            Ok(mut st) => st.popup(popup, msg, lp),
            Err(_) => {
                if msg == WM_PAINT {
                    // DefWindowProc validates; paint again once the state is free.
                    let _ = PostMessageW(Some(popup), WM_REPAINT, WPARAM(0), LPARAM(0));
                }
                None
            }
        }
    }
}

unsafe extern "system" fn popup_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_REPAINT => {
                invalidate(h);
                return LRESULT(0);
            }
            WM_PAINT | WM_LBUTTONDOWN | WM_SETCURSOR => {
                let frame = HWND(GetWindowLongPtrW(h, GWLP_USERDATA) as *mut _);
                if !frame.is_invalid()
                    && let Some(r) = route(frame, h, msg, lp)
                {
                    return r;
                }
            }
            _ => {}
        }
        DefWindowProcW(h, msg, wp, lp)
    }
}
