#![allow(dead_code)]
//! Thin Win32 layer: real `WindowOps`, attribute reading for the candidate
//! filter, and the out-of-context WinEvent tracker.

pub mod attrs;
pub mod frame;
pub mod icon;
pub mod ops_win32;
pub mod overlay;
pub mod render;
pub mod tracker;
pub mod tray;

use windows::Win32::Foundation::HWND;

use crate::ops::Hwnd;

/// `Hwnd` (plain integer handle used by the engine) -> Win32 `HWND`.
pub fn hwnd(h: Hwnd) -> HWND {
    HWND(h as *mut core::ffi::c_void)
}

/// Win32 `HWND` -> `Hwnd`.
pub fn raw(h: HWND) -> Hwnd {
    h.0 as Hwnd
}
