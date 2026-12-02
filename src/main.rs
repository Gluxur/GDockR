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
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

use crate::config::HIDE_MODE;
use crate::safety::{Journal, journal_path};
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

fn main() {
    // Single instance: a second instance would "rescue" the windows docked in the first.
    let _instance = unsafe { CreateMutexW(None, true, w!(r"Local\DockEveryThing.SingleInstance")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        win::frame::activate_existing();
        return;
    }

    // (1) Startup rescue, BEFORE the Controller (which loads the journal) exists.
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
