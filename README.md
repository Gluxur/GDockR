# GDockR

[![CI](https://github.com/Gluxur/GDockR/actions/workflows/ci.yml/badge.svg)](https://github.com/Gluxur/GDockR/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

Dock **any** Windows application (terminal, editor, Explorer, browser...) into a single
Visual Studio-style frame: dock guides while you drag, splits, tab groups, and auto-hide
side panels.

GDockR does this **without `SetParent`**, without DLL injection and without hooking other
processes. Docked windows stay ordinary top-level windows. The frame becomes their owner
and places them from outside, the way a tiling window manager does. Applications keep working
as usual, and you can always get your windows back.

## Status

Early, work in progress (0.1). Feedback and bug reports are welcome.

- Windows 10 (21H2+) and Windows 11, x64. Per-Monitor V2 DPI aware.
- UWP / Microsoft Store apps (for example Calculator) can't be docked.
- Apps running as administrator are ignored unless GDockR itself runs elevated (UIPI).
- Saving and restoring layouts is not implemented yet.

## Features

- **VS-style dock guides**: start dragging any top-level window and the guides appear on
  the frame. Drop on a guide to dock left / right / top / bottom, or as a tab.
- **Layout tree**: resizable horizontal and vertical splits, tab groups.
- **Pin / unpin (auto-hide) on all 4 edges**: an unpinned group collapses into a tab strip
  on the nearest edge. It slides out on hover or click and closes when you click elsewhere.
- **Frame works as one block**: moving, resizing, minimizing or maximizing the frame applies
  to every docked window. Only the frame shows in the taskbar and Alt-Tab.
- **Undock**: drag a docked window (by its title bar or its tab) more than 20 px away and
  it becomes a normal free window again.
- **Lightweight**: one native exe, no runtime (.NET, Electron, webview). Drawing uses
  Direct2D and DirectWrite.

## Build and run

Requirements: Windows, Rust 1.88+ (stable, MSVC toolchain).

```powershell
cargo build --release
.\target\release\gdockr.exe
```

Only one instance runs at a time. Starting it again brings the existing frame to the front.

## Usage

1. Start `gdockr.exe`: an empty frame opens, plus a tray icon.
2. Drag any application window by its title bar over the frame, then drop it on a guide.
3. Drag the splitters to resize, and click a tab to switch windows in a group.
4. Click a group's pin to unpin it (auto-hide). Click the pin in the panel header to pin it back.
5. Closing the frame closes the docked applications, like Visual Studio closes its tool windows.
   Each app gets a normal close request, so unsaved-changes prompts still appear. An app that
   doesn't answer is released (made a free window again) after a timeout.
6. Tray menu (labels are currently in French): **Libérer toutes les fenêtres** (release all
   windows) undocks everything without closing anything. **Quitter** (quit) exits.

## How it works

- A `SetWinEventHook` (out of context, no injection) watches move/size starts and ends on
  other windows. During a drag, a layered overlay draws the dock guides.
- When a window is docked, GDockR records it in a journal. It then makes the frame the
  window's owner (`GWLP_HWNDPARENT`), so the window stays above the frame, minimizes with it
  and leaves the taskbar. Finally it positions the window with `DeferWindowPos` and
  compensates for invisible DWM borders.
- Inactive tabs and collapsed panels are hidden. Hidden windows are recorded in the journal too.
- Frame chrome (tabs, splitters, pins, edge strips) is drawn with Direct2D/DirectWrite.

## Safety: no window is ever lost

GDockR only makes reversible changes to other applications' windows: owner, visibility and the
tool-window style. Before each change it writes the original state to a journal:
`%LOCALAPPDATA%\GDockR\state.json`.

- On normal exit, on "release all windows", and from a panic hook, every window is restored:
  original owner, visible, original style.
- If GDockR is killed or crashes, the next start reads the journal and **rescues** the windows
  left behind before doing anything else. Each entry is identity-checked (process id, window
  class, process creation time), so a recycled window handle that now belongs to another app is
  never touched.
- Upgrading from a pre-rename build ("DockEveryThing"): a journal left at
  `%LOCALAPPDATA%\DockEveryThing\state.json` is rescued the same way, then deleted.

If something still looks wrong, start GDockR again and use **Libérer toutes les fenêtres** (release all
windows) from the tray menu.

## Development

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`examples/` contains spikes and an end-to-end smoke harness (`smoke_app`). They drive real
windows with simulated mouse input, so they need an interactive, unlocked desktop. Don't run
them while you're working in the same session.

Design notes, specs and plans live in [`docs/`](docs/). They are written in **French**.

See [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
