//! Engine configuration constants decided by the Task 1 spikes
//! (see docs/spike-results.md for the measurements behind each value).
#![allow(dead_code)]

/// How docked windows are kept above / minimized with the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerMode {
    /// Cross-process owner via `SetWindowLongPtrW(GWLP_HWNDPARENT, frame)`.
    Native,
    /// No owner: the engine re-implements z-order, minimize and taskbar hiding itself.
    Manual,
}

/// How inactive tabs are hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HideMode {
    /// `ShowWindow(SW_HIDE)` / `ShowWindow(SW_SHOW...)`.
    ShowHide,
    /// Keep the window shown but park it off-screen.
    OffScreen,
}

/// How the start of a user drag of a docked window is detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragDetect {
    /// `EVENT_SYSTEM_MOVESIZESTART` / `END` only.
    MoveSize,
    /// MOVESIZE events, plus a mouse-based fallback for apps that do not emit them.
    MoveSizeOrMouse,
}

/// Native: (a)/(b)/(c) fail on only 1 app of 6 (Calculator/UWP: GWLP_HWNDPARENT is
/// refused with ERROR_INVALID_PARAMETER), rule threshold is 2.
pub const OWNER_MODE: OwnerMode = OwnerMode::Native;
/// ShowHide: SW_HIDE then SW_SHOW behaved on all 6 apps (visible, responsive, same rect).
pub const HIDE_MODE: HideMode = HideMode::ShowHide;
/// MoveSize: all 6 apps emitted MOVESIZESTART and MOVESIZEEND out-of-context.
pub const DRAG_DETECT: DragDetect = DragDetect::MoveSize;
