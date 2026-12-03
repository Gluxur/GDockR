#![allow(dead_code)]
//! Real `WindowOps` implementation over Win32 (windows stay top-level, driven
//! from outside: cross-process owner, `DeferWindowPos`, `ShowWindow`).

use std::collections::HashMap;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::hwnd;
use crate::config::{HideMode, OWNER_MODE, OwnerMode};
use crate::geom::Rect;
use crate::ops::{Hwnd, OpError, WinIdentity, WindowOps, compensate};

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
        DwmGetWindowAttribute(
            hwnd(h),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut _ as *mut _,
            size_of::<RECT>() as u32,
        )
        .is_ok()
    };
    if ok { Some(to_rect(r)) } else { window_rect(h) }
}

fn is_visible(h: Hwnd) -> bool {
    unsafe { IsWindowVisible(hwnd(h)).as_bool() }
}

/// "Not responding" (no message pumped for ~5 s): such a window is left out of every
/// synchronous call (a cross-thread `SetWindowPos`/`DeferWindowPos` would block us).
fn is_hung(h: Hwnd) -> bool {
    unsafe { IsHungAppWindow(hwnd(h)).as_bool() }
}

/// Every show/hide of a third-party window is ASYNC (`ShowWindowAsync` posts to the
/// window's own thread, in order): a hung application can never freeze the frame,
/// the 10 s exit or a rescue.
fn show_async(h: Hwnd, cmd: SHOW_WINDOW_CMD) {
    unsafe {
        let _ = ShowWindowAsync(hwnd(h), cmd);
    }
}

/// SW_HIDE then SW_SHOWNA: makes the shell re-evaluate the taskbar button
/// (spike findings (f)/(g): restoring the owner alone does not bring it back).
/// Both are posted in order to the window's thread.
fn hide_show_cycle(h: Hwnd) {
    show_async(h, SW_HIDE);
    show_async(h, SW_SHOWNA);
}

/// Single-window move: always `SWP_ASYNCWINDOWPOS` (never blocks on a hung window).
fn set_pos(h: Hwnd, after: Option<HWND>, r: Rect, flags: SET_WINDOW_POS_FLAGS) {
    unsafe {
        let _ = SetWindowPos(hwnd(h), after, r.x, r.y, r.w, r.h, flags | SWP_ASYNCWINDOWPOS);
    }
}

/// Process creation time (FILETIME as u64), 0 if unreadable.
fn process_created(pid: u32) -> u64 {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return 0 };
        let (mut c, mut e, mut k, mut u) = Default::default();
        let ok = GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u).is_ok();
        let _ = CloseHandle(p);
        let c: FILETIME = c;
        if ok { ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64 } else { 0 }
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

    fn identity(&self, h: Hwnd) -> Option<WinIdentity> {
        unsafe {
            if !IsWindow(Some(hwnd(h))).as_bool() {
                return None;
            }
            let mut pid = 0u32;
            if GetWindowThreadProcessId(hwnd(h), Some(&mut pid)) == 0 {
                return None;
            }
            let mut buf = [0u16; 256];
            let n = GetClassNameW(hwnd(h), &mut buf);
            let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            Some(WinIdentity { pid, class, created: process_created(pid) })
        }
    }

    /// `SetWindowLongPtrW(GWLP_HWNDPARENT)` does not wait on a hung window (measured by
    /// `examples/spike_hung.rs`: ~1 ms on a hung window of another process, where a
    /// synchronous `SetWindowPos` blocked 15 s); the hide/show cycle that follows is posted.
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
            HideMode::ShowHide => show_async(h, if visible { SW_SHOWNA } else { SW_HIDE }),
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

    fn ensure_visible(&mut self, h: Hwnd) {
        if self.is_alive(h) && !is_visible(h) {
            show_async(h, SW_SHOWNA);
        }
    }

    fn restore_if_minmax(&mut self, h: Hwnd) {
        let w = hwnd(h);
        unsafe {
            // IsIconic/IsZoomed only read the style: cheap, no message (called on every relayout).
            if !IsIconic(w).as_bool() && !IsZoomed(w).as_bool() {
                return;
            }
            if is_hung(h) {
                return; // SetWindowPlacement would block: retried on a later relayout.
            }
            // Restore to the normal rect without activating the window.
            let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(w, &mut wp).is_ok() {
                wp.flags &= !WPF_RESTORETOMAXIMIZED;
                wp.showCmd = SW_SHOWNOACTIVATE.0 as u32;
                let _ = SetWindowPlacement(w, &wp);
            }
            if IsIconic(w).as_bool() || IsZoomed(w).as_bool() {
                show_async(h, SW_RESTORE);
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
            if is_hung(h) {
                continue; // a hung window in the batch would block EndDeferWindowPos
            }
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

    /// OwnerMode::Manual only. Caveat: `SetWindowLongPtrW(GWL_EXSTYLE)` sends
    /// WM_STYLECHANGING/ED synchronously and can block on a hung window.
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
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS,
            );
        }
        if is_visible(h) {
            hide_show_cycle(h);
        }
    }

    /// Top of the z-order (above its sibling owned windows) without activating it.
    fn raise(&mut self, h: Hwnd) {
        if is_hung(h) {
            return; // retried on a later relayout
        }
        set_pos(h, Some(HWND_TOP), Rect::default(), SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}
