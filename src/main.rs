#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod candidate;
mod config;
mod controller;
mod framehit;
mod geom;
mod guides;
mod layout;
mod ops;
mod safety;
mod win;

use std::path::Path;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::{PCWSTR, w};

use crate::config::HIDE_MODE;
use crate::safety::{Journal, journal_path, legacy_journal_path, rescue_legacy_journal};
use crate::win::ops_win32::Win32Ops;

/// Restores every window recorded in the on-disk journal (previous crash, or a panic
/// now) and saves the emptied journal. Does nothing if the journal is empty.
fn rescue(path: &Path) {
    let mut j = Journal::load(path);
    if j.entries.is_empty() {
        return;
    }
    // Frame 0: no owner of ours exists any more, every release does the hide/show cycle.
    // Identity-checked: an entry whose HWND now belongs to another window is dropped.
    j.rescue_all(&mut Win32Ops::new(0, HIDE_MODE));
    let _ = j.save(path);
}

/// Creates (and owns) the named mutex; `false` if it already existed.
/// The handle is deliberately leaked: the mutex lives as long as the process.
fn claim_mutex(name: PCWSTR) -> bool {
    let _handle = unsafe { CreateMutexW(None, true, name) };
    let err = unsafe { GetLastError() };
    err != ERROR_ALREADY_EXISTS
}

/// Startup rescue of a journal left by a pre-rename ("DockEveryThing") build.
fn rescue_legacy() {
    let ops = &mut Win32Ops::new(0, HIDE_MODE);
    if let Err(e) = rescue_legacy_journal(&legacy_journal_path(), ops) {
        let msg = format!("GDockR: legacy journal rescue failed: {e}\n\0");
        let wide: Vec<u16> = msg.encode_utf16().collect();
        unsafe { OutputDebugStringW(PCWSTR(wide.as_ptr())) };
    }
}

fn main() {
    // Single instance: a second instance would "rescue" the windows docked in the first.
    // Both names are held: the pre-rename name too, so that an old "DockEveryThing"
    // build and this one can never run at the same time (they would fight over the
    // same windows, and we would "rescue" the old instance's live journal).
    if !claim_mutex(w!(r"Local\GDockR.SingleInstance")) {
        win::frame::activate_existing();
        return;
    }
    if !claim_mutex(w!(r"Local\DockEveryThing.SingleInstance")) {
        win::frame::activate_existing();
        return;
    }

    // (1) Startup rescue, BEFORE the Controller (which loads the journal) exists:
    // first a journal left by a pre-rename build, then ours.
    rescue_legacy();
    rescue(&journal_path());

    // (2) Panic hook: the journal on disk is always a superset of what we changed.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        rescue(&journal_path());
        default_hook(info);
    }));

    // (3) Frame, overlay, tray, tracker, message loop.
    let panic_test = cfg!(debug_assertions) && std::env::args().any(|a| a == "--panic-test");
    let code = win::frame::run(panic_test);
    std::process::exit(code);
}
