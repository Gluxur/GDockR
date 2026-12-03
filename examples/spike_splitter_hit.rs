//! Spike: who receives the mouse in the splitter gap between two docked windows?
//!
//! Reproduces the docked placement BY HAND (no gdockr.exe needed): a frame
//! window owned by this process, two harness-owned `dummy_win.exe` windows owned by it
//! (GWLP_HWNDPARENT, top-level, no SetParent), placed with the same DWM compensation as
//! `ops::compensate` and separated by the 6 DIP splitter gap, side by side then stacked.
//! For each pixel across the gap: WindowFromPoint + WM_NCHITTEST of the winner.
//! Only touches windows it creates.

#![allow(clippy::collapsible_if)]
mod common;

use common::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{COLOR_APPWORKSPACE, ClientToScreen, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

unsafe extern "system" fn frame_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

fn create_frame() -> HWND {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(frame_proc),
            hInstance: inst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_APPWORKSPACE.0 + 1) as isize as *mut _),
            lpszClassName: w!("SpikeSplitterFrame"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let wa = work_area();
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("SpikeSplitterFrame"),
            w!("Spike splitter frame"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            wa.left + 60,
            wa.top + 60,
            1100,
            760,
            None,
            None,
            Some(inst),
            None,
        )
        .unwrap()
    }
}

fn client_screen(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut r);
        let mut p = POINT { x: 0, y: 0 };
        let _ = ClientToScreen(h, &mut p);
        RECT { left: p.x, top: p.y, right: p.x + r.right, bottom: p.y + r.bottom }
    }
}

/// Same maths as `ops::compensate`: visible rect -> window rect incl. invisible borders.
fn place_visible(h: HWND, v: RECT) {
    let wr = window_rect(h);
    let fb = visible_rect(h);
    let (l, t, r, b) = (fb.left - wr.left, fb.top - wr.top, wr.right - fb.right, wr.bottom - fb.bottom);
    unsafe {
        let _ = SetWindowPos(
            h,
            None,
            v.left - l,
            v.top - t,
            (v.right - v.left) + l + r,
            (v.bottom - v.top) + t + b,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn hit_name(code: isize) -> &'static str {
    match code as u32 {
        HTCLIENT => "HTCLIENT",
        HTLEFT => "HTLEFT",
        HTRIGHT => "HTRIGHT",
        HTTOP => "HTTOP",
        HTBOTTOM => "HTBOTTOM",
        HTCAPTION => "HTCAPTION",
        HTBORDER => "HTBORDER",
        HTTOPLEFT => "HTTOPLEFT",
        HTTOPRIGHT => "HTTOPRIGHT",
        HTBOTTOMLEFT => "HTBOTTOMLEFT",
        HTBOTTOMRIGHT => "HTBOTTOMRIGHT",
        _ => "other",
    }
}

fn probe(p: POINT, names: &[(HWND, &str)]) -> String {
    unsafe {
        let w = WindowFromPoint(p);
        let name = names
            .iter()
            .find(|(h, _)| *h == w)
            .map(|(_, n)| n.to_string())
            .unwrap_or_else(|| format!("other {} {}", hx(w), class_name(w)));
        let mut res = 0usize;
        let lp = LPARAM(((p.y as u16 as isize) << 16) | (p.x as u16 as isize));
        let _ = SendMessageTimeoutW(w, WM_NCHITTEST, WPARAM(0), lp, SMTO_ABORTIFHUNG, 500, Some(&mut res));
        format!("{name} {}", hit_name(res as isize))
    }
}

fn main() {
    init_dpi();
    let exe = std::env::current_exe().unwrap().with_file_name("dummy_win.exe");
    assert!(exe.exists(), "missing {} (cargo build --release --examples)", exe.display());
    let frame = create_frame();
    pump(300);
    let mk = |t: &str| {
        let cmd = vec![exe.to_string_lossy().into_owned(), t.into()];
        launch(&Spec { name: "Dummy", cmd, class: "SmokeDummy", title_contains: None }).expect("dummy")
    };
    let a = mk("Spike A");
    let b = mk("Spike B");
    for h in [a.hwnd, b.hwnd] {
        unsafe {
            SetWindowLongPtrW(h, GWLP_HWNDPARENT, frame.0 as isize);
        }
    }
    let names = [(frame, "FRAME"), (a.hwnd, "A"), (b.hwnd, "B")];
    let scale = unsafe { GetDpiForWindow(frame) } as f32 / 96.0;
    let gap = (6.0 * scale).round() as i32;
    let strip = (30.0 * scale).round() as i32;
    let c = client_screen(frame);
    println!("scale={scale} splitter gap={gap}px client={}", fmt_rect(&c));

    // Side by side: A | gap | B (each under a tab strip).
    let mid = c.left + (c.right - c.left) / 2 - gap / 2;
    place_visible(a.hwnd, RECT { left: c.left, top: c.top + strip, right: mid, bottom: c.bottom });
    place_visible(b.hwnd, RECT { left: mid + gap, top: c.top + strip, right: c.right, bottom: c.bottom });
    raise(frame);
    pump(400);
    let (va, vb) = (visible_rect(a.hwnd), visible_rect(b.hwnd));
    println!(
        "SIDE BY SIDE: A visible {} window {} | B visible {} window {}",
        fmt_rect(&va),
        fmt_rect(&window_rect(a.hwnd)),
        fmt_rect(&vb),
        fmt_rect(&window_rect(b.hwnd))
    );
    let y = (va.top + va.bottom) / 2;
    println!("| x | in gap? | WindowFromPoint + WM_NCHITTEST |");
    for x in (va.right - 2)..(vb.left + 2) {
        let ingap = x >= va.right && x < vb.left;
        println!("| {x} | {} | {} |", if ingap { "gap" } else { "-" }, probe(POINT { x, y }, &names));
    }

    // Stacked: A over gap over B.
    let midy = c.top + strip + (c.bottom - c.top - strip) / 2 - gap / 2;
    place_visible(a.hwnd, RECT { left: c.left, top: c.top + strip, right: c.right, bottom: midy });
    place_visible(b.hwnd, RECT { left: c.left, top: midy + gap + strip, right: c.right, bottom: c.bottom });
    raise(frame);
    pump(400);
    let (va, vb) = (visible_rect(a.hwnd), visible_rect(b.hwnd));
    println!("STACKED: A visible {} | B visible {} (B's own tab strip between)", fmt_rect(&va), fmt_rect(&vb));
    let x = (va.left + va.right) / 2;
    println!("| y | in gap? | WindowFromPoint + WM_NCHITTEST |");
    for y in (va.bottom - 2)..(va.bottom + gap + 2) {
        let ingap = y >= va.bottom && y < va.bottom + gap;
        println!("| {y} | {} | {} |", if ingap { "gap" } else { "-" }, probe(POINT { x, y }, &names));
    }

    close(&a);
    close(&b);
    unsafe {
        let _ = DestroyWindow(frame);
    }
}
