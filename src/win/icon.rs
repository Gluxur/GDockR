//! Docked application's icon, shown left of its tab title.
//!
//! Acquisition NEVER blocks on a hung or busy application:
//! 1. the window's own icon: `WM_GETICON` through `SendMessageTimeoutW(SMTO_ABORTIFHUNG |
//!    SMTO_BLOCK, 50 ms)`, only if the window is not already hung, and stopped at the
//!    first timeout: the frame stalls at most 50 ms, once per docked window. First because
//!    it is what the caption and the taskbar show (apps with a generic class icon set their
//!    real one with `WM_SETICON`; Chrome / Win11 apps leave the class icon null);
//! 2. class icons (`GetClassLongPtrW`, no message sent);
//! 3. the executable's icon (`QueryFullProcessImageNameW` + `ExtractIconExW`; the icons
//!    returned are ours and destroyed after conversion).
//!
//! The icon is copied at once into a device-independent WIC bitmap (32bpp PBGRA); no
//! foreign `HICON` is kept. Each `Renderer` builds its own D2D bitmap from it.

use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PWSTR};

use super::hwnd;
use super::render::TabIcon;
use crate::ops::Hwnd;

/// `WM_GETICON` budget (one call at most can time out: the others are skipped).
const GETICON_TIMEOUT_MS: u32 = 50;

thread_local! {
    /// Created on the UI thread (COM initialised in `frame::run`).
    static WIC: Option<IWICImagingFactory> =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() };
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Icon of `h` copied into a WIC bitmap; `None` if the window and its executable have
/// none. `large` (DPI scale > 1): try the 32 px icons first, so the 16 DIP icon is
/// downscaled rather than upscaled.
pub fn fetch(h: Hwnd, large: bool) -> Option<TabIcon> {
    if let Some(icon) = message_icon(h, large).and_then(|i| convert(i, false)) {
        return Some(icon);
    }
    if let Some(icon) = class_icon(h, large).and_then(|i| convert(i, false)) {
        return Some(icon);
    }
    exe_icon(h, large).and_then(|i| convert(i, true))
}

fn class_icon(h: Hwnd, large: bool) -> Option<HICON> {
    let order = if large { [GCLP_HICON, GCLP_HICONSM] } else { [GCLP_HICONSM, GCLP_HICON] };
    order.into_iter().find_map(|idx| {
        let v = unsafe { GetClassLongPtrW(hwnd(h), idx) };
        (v != 0).then_some(HICON(v as *mut _))
    })
}

fn message_icon(h: Hwnd, large: bool) -> Option<HICON> {
    let w = hwnd(h);
    if unsafe { IsHungAppWindow(w) }.as_bool() {
        return None;
    }
    let order = if large { [ICON_BIG, ICON_SMALL2] } else { [ICON_SMALL2, ICON_BIG] };
    for kind in order {
        let mut out = 0usize;
        let ok = unsafe {
            SendMessageTimeoutW(
                w,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                GETICON_TIMEOUT_MS,
                Some(&mut out),
            )
        };
        if ok.0 == 0 {
            return None; // timed out / hung / gone: do not wait again
        }
        if out != 0 {
            return Some(HICON(out as *mut _));
        }
    }
    None
}

/// First icon of the window's executable (owned by us: the unused one is destroyed here,
/// the returned one by `convert`).
fn exe_icon(h: Hwnd, large: bool) -> Option<HICON> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd(h), Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let r = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        r.ok()?;
    }
    file_icon(&buf, large)
}

/// First icon of the executable `path` (NUL-terminated UTF-16), ours to destroy.
fn file_icon(path: &[u16], large: bool) -> Option<HICON> {
    unsafe {
        let (mut big, mut small) = (HICON::default(), HICON::default());
        ExtractIconExW(PCWSTR(path.as_ptr()), 0, Some(&mut big), Some(&mut small), 1);
        let (keep, drop) = if large { (big, small) } else { (small, big) };
        let keep = if keep.is_invalid() { drop } else { keep };
        for i in [big, small] {
            if !i.is_invalid() && i != keep {
                let _ = DestroyIcon(i);
            }
        }
        (!keep.is_invalid()).then_some(keep)
    }
}

/// Copies `icon` into a PBGRA WIC bitmap; destroys it if `owned`.
fn convert(icon: HICON, owned: bool) -> Option<TabIcon> {
    let bitmap = WIC.with(|wic| {
        let wic = wic.as_ref()?;
        unsafe {
            let src = wic.CreateBitmapFromHICON(icon).ok()?;
            let conv = wic.CreateFormatConverter().ok()?;
            conv.Initialize(
                &src,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
            wic.CreateBitmapFromSource(&conv, WICBitmapCacheOnLoad).ok()
        }
    });
    if owned {
        unsafe {
            let _ = DestroyIcon(icon);
        }
    }
    Some(TabIcon { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), bitmap: bitmap? })
}

/// `icon` resampled to `px` x `px` (high-quality Fant filter), for `CreateBitmapFromWicBitmap`.
pub fn scaled(icon: &TabIcon, px: u32) -> Option<IWICBitmapSource> {
    let src: IWICBitmapSource = windows::core::Interface::cast(&icon.bitmap).ok()?;
    let (mut w, mut h) = (0u32, 0u32);
    unsafe { src.GetSize(&mut w, &mut h).ok()? };
    if (w, h) == (px, px) {
        return Some(src);
    }
    WIC.with(|wic| unsafe {
        let scaler = wic.as_ref()?.CreateBitmapScaler().ok()?;
        scaler.Initialize(&src, px, px, WICBitmapInterpolationModeFant).ok()?;
        windows::core::Interface::cast(&scaler).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn size(i: &TabIcon) -> (u32, u32) {
        let (mut w, mut h) = (0, 0);
        unsafe { i.bitmap.GetSize(&mut w, &mut h).unwrap() };
        (w, h)
    }

    /// Exe fallback (step 3) + WIC conversion + resampling, on a system executable.
    #[test]
    fn exe_fallback_icon_converted_and_scaled() {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        let path = wide(&format!(r"{windir}\explorer.exe"));
        let small = file_icon(&path, false).and_then(|i| convert(i, true)).expect("small icon");
        let large = file_icon(&path, true).and_then(|i| convert(i, true)).expect("large icon");
        assert_ne!(small.id, large.id);
        assert!(size(&large).0 > size(&small).0, "{:?} vs {:?}", size(&large), size(&small));
        let src = scaled(&large, 24).expect("scaled");
        let (mut w, mut h) = (0, 0);
        unsafe { src.GetSize(&mut w, &mut h).unwrap() };
        assert_eq!((w, h), (24, 24));
        // No icon in the file / no file: nothing (the tab keeps its icon-less layout).
        assert!(file_icon(&wide(r"Z:\no\such.exe"), false).is_none());
    }
}
