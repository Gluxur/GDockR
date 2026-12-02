#![allow(dead_code)]
//! Real `WindowOps` implementation over Win32 (windows stay top-level, driven
//! from outside: cross-process owner, `DeferWindowPos`, `ShowWindow`).

use std::collections::HashMap;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::hwnd;
use crate::config::{HideMode, OWNER_MODE, OwnerMode};
use crate::geom::Rect;
use crate::ops::{Hwnd, OpError, WindowOps, compensate};

/// Where `HideMode::OffScreen` parks hidden windows.
pub const OFFSCREEN: i32 = -32000;

pub struct Win32Ops {
    /// Our frame window (owner in `OwnerMode::Native`, z-order anchor in `Manual`).
    pub frame: Hwnd,
    pub hide_mode: HideMode,
    /// `HideMode::OffScreen`: last real window rect (GetWindowRect space) of each parked window.
    offscreen: HashMap<Hwnd, Rect>,
}

impl Win32Ops {
    pub fn new(frame: Hwnd, hide_mode: HideMode) -> Self {
        Win32Ops { frame, hide_mode, offscreen: HashMap::new() }
    }

    /// True if `h` is currently parked off-screen by `set_visible(h, false)`.
    pub fn is_parked(&self, h: Hwnd) -> bool {
        self.offscreen.contains_key(&h)
    }
}

fn to_rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

pub fn window_rect(h: Hwnd) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd(h), &mut r).ok().map(|_| to_rect(r)) }
}

/// Visible bounds (`DWMWA_EXTENDED_FRAME_BOUNDS`), falling back to `GetWindowRect`.
pub fn frame_bounds(h: Hwnd) -> Option<Rect> {
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(hwnd(h), DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32)
            .is_ok()
    };
    if ok { Some(to_rect(r)) } else { window_rect(h) }
}

fn is_visible(h: Hwnd) -> bool {
    unsafe { IsWindowVisible(hwnd(h)).as_bool() }
}

/// SW_HIDE then SW_SHOWNA: makes the shell re-evaluate the taskbar button
/// (spike findings (f)/(g): restoring the owner alone does not bring it back).
fn hide_show_cycle(h: Hwnd) {
    unsafe {
        let _ = ShowWindow(hwnd(h), SW_HIDE);
        let _ = ShowWindow(hwnd(h), SW_SHOWNA);
    }
}

fn set_pos(h: Hwnd, after: Option<HWND>, r: Rect, flags: SET_WINDOW_POS_FLAGS) {
    unsafe {
        let _ = SetWindowPos(hwnd(h), after, r.x, r.y, r.w, r.h, flags);
    }
}

impl WindowOps for Win32Ops {
    fn is_alive(&self, h: Hwnd) -> bool {
        unsafe { IsWindow(Some(hwnd(h))).as_bool() }
    }

    fn owner(&self, h: Hwnd) -> Option<Hwnd> {
        match unsafe { GetWindow(hwnd(h), GW_OWNER) } {
            Ok(o) if !o.is_invalid() => Some(o.0 as Hwnd),
            _ => None,
        }
    }

    fn set_owner(&mut self, h: Hwnd, owner: Option<Hwnd>) -> Result<(), OpError> {
        unsafe {
            SetLastError(WIN32_ERROR(0));
            let prev = SetWindowLongPtrW(hwnd(h), GWLP_HWNDPARENT, owner.unwrap_or(0));
            if prev == 0 && GetLastError().0 != 0 {
                return Err(OpError);
            }
        }
        if owner != Some(self.frame) && is_visible(h) {
            hide_show_cycle(h);
        }
        Ok(())
    }

    fn set_visible(&mut self, h: Hwnd, visible: bool) {
        match self.hide_mode {
            HideMode::ShowHide => unsafe {
                let _ = ShowWindow(hwnd(h), if visible { SW_SHOWNA } else { SW_HIDE });
            },
            HideMode::OffScreen => {
                let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
                if visible {
                    if let Some(r) = self.offscreen.remove(&h) {
                        set_pos(h, None, r, flags);
                    }
                } else if !self.offscreen.contains_key(&h)
                    && let Some(r) = window_rect(h)
                {
                    self.offscreen.insert(h, r);
                    set_pos(h, None, Rect::new(OFFSCREEN, OFFSCREEN, r.w, r.h), flags | SWP_NOSIZE);
                }
            }
        }
    }

    fn restore_if_minmax(&mut self, h: Hwnd) {
        let w = hwnd(h);
        unsafe {
            if !IsIconic(w).as_bool() && !IsZoomed(w).as_bool() {
                return;
            }
            // Restore to the normal rect without activating the window.
            let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(w, &mut wp).is_ok() {
                wp.flags &= !WPF_RESTORETOMAXIMIZED;
                wp.showCmd = SW_SHOWNOACTIVATE.0 as u32;
                let _ = SetWindowPlacement(w, &wp);
            }
            if IsIconic(w).as_bool() || IsZoomed(w).as_bool() {
                let _ = ShowWindow(w, SW_RESTORE);
            }
        }
    }

    fn place(&mut self, batch: &[(Hwnd, Rect)]) {
        let manual = OWNER_MODE == OwnerMode::Manual;
        let (after, flags) = if manual {
            let prev = match unsafe { GetWindow(hwnd(self.frame), GW_HWNDPREV) } {
                Ok(p) if !p.is_invalid() => p,
                _ => HWND_TOP,
            };
            (Some(prev), SWP_NOACTIVATE)
        } else {
            (None, SWP_NOACTIVATE | SWP_NOZORDER)
        };

        // Compute every target first (compensated by the invisible borders).
        let mut moves: Vec<(Hwnd, Rect)> = Vec::with_capacity(batch.len());
        for &(h, visual) in batch {
            let (Some(wr), Some(fb)) = (window_rect(h), frame_bounds(h)) else {
                continue; // dead window
            };
            let target = compensate(visual, wr, fb);
            if let Some(stored) = self.offscreen.get_mut(&h) {
                *stored = target; // parked: applied when shown again
                continue;
            }
            moves.push((h, target));
        }
        if moves.is_empty() {
            return;
        }

        unsafe {
            let Ok(mut hdwp) = BeginDeferWindowPos(moves.len() as i32) else {
                for &(h, r) in &moves {
                    set_pos(h, after, r, flags);
                }
                return;
            };
            for &(h, r) in &moves {
                match DeferWindowPos(hdwp, hwnd(h), after, r.x, r.y, r.w, r.h, flags) {
                    Ok(next) => hdwp = next,
                    Err(_) => {
                        // The batch is destroyed on failure: fall back to one call per window.
                        for &(h, r) in &moves {
                            set_pos(h, after, r, flags);
                        }
                        return;
                    }
                }
            }
            let _ = EndDeferWindowPos(hdwp);
        }
    }

    fn post_close(&mut self, h: Hwnd) {
        unsafe {
            let _ = PostMessageW(Some(hwnd(h)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    fn set_tool_window(&mut self, h: Hwnd, on: bool) {
        let w = hwnd(h);
        unsafe {
            let ex = GetWindowLongPtrW(w, GWL_EXSTYLE);
            let new = if on {
                (ex | WS_EX_TOOLWINDOW.0 as isize) & !(WS_EX_APPWINDOW.0 as isize)
            } else {
                ex & !(WS_EX_TOOLWINDOW.0 as isize)
            };
            if new == ex {
                return;
            }
            SetWindowLongPtrW(w, GWL_EXSTYLE, new);
            let _ = SetWindowPos(
                w,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        if is_visible(h) {
            hide_show_cycle(h);
        }
    }
}
