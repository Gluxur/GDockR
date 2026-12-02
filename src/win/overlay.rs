//! Layered, click-through overlay covering the frame client area while a drag is in
//! progress: draws `OverlayState` (preview + dock guides) into a 32 bpp premultiplied
//! DIB and pushes it with `UpdateLayeredWindow`. Hidden when there are no guides.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::controller::OverlayState;
use crate::geom::Rect;

/// `#007ACC`.
const ACCENT: (u8, u8, u8) = (0x00, 0x7A, 0xCC);
const PREVIEW_ALPHA: f32 = 0.30;
const GUIDE_ALPHA: f32 = 0.85;
const HIGHLIGHT_ALPHA: f32 = 1.0;
/// Thin light border so guides stay readable on top of the preview.
const BORDER: (u8, u8, u8) = (0xFF, 0xFF, 0xFF);
const BORDER_ALPHA: f32 = 0.6;

pub struct Overlay {
    pub hwnd: HWND,
    /// Last state pushed (skip identical updates).
    last: Option<(OverlayState, Rect)>,
    shown: bool,
    /// DIB kept for the duration of a drag (same size reused), freed on `hide`.
    surface: Option<Surface>,
}

/// Memory DC with a selected top-down 32 bpp DIB section.
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Surface {
    fn new(w: i32, h: i32) -> Option<Surface> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = core::ptr::null_mut();
            match CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) if !bits.is_null() => {
                    let old = SelectObject(dc, bmp.into());
                    Some(Surface { dc, bmp, old, bits: bits as *mut u32, w, h })
                }
                _ => {
                    let _ = DeleteDC(dc);
                    None
                }
            }
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: the DIB section holds exactly w*h 32-bit pixels and lives as long as self.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

unsafe extern "system" fn overlay_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

impl Overlay {
    pub fn create() -> Option<Overlay> {
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let class = w!("DockEveryThingOverlay");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(overlay_proc),
                hInstance: inst,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let hwnd = CreateWindowExW(ex, class, w!(""), WS_POPUP, 0, 0, 1, 1, None, None, Some(inst), None).ok()?;
            Some(Overlay { hwnd, last: None, shown: false, surface: None })
        }
    }

    /// Hides the overlay and frees its DIB (nothing is held between drags).
    pub fn hide(&mut self) {
        if self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
        }
        self.last = None;
        self.surface = None;
    }

    /// `client_screen`: frame client rect in screen coords (the overlay covers it).
    pub fn update(&mut self, state: &OverlayState, client_screen: Rect) {
        if state.guides.is_empty() || client_screen.w <= 0 || client_screen.h <= 0 {
            self.hide();
            return;
        }
        if self.last.as_ref().is_some_and(|(s, r)| s == state && *r == client_screen) {
            return;
        }
        let (w, h) = (client_screen.w, client_screen.h);
        if self.surface.as_ref().is_none_or(|s| s.w != w || s.h != h) {
            self.surface = None; // free the old one first
            self.surface = Surface::new(w, h);
        }
        let Some(surface) = &mut self.surface else { return };
        paint_into(surface.pixels(), state, client_screen);
        let dst = POINT { x: client_screen.x, y: client_screen.y };
        let size = SIZE { cx: w, cy: h };
        let src = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dst),
                Some(&size),
                Some(surface.dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
        self.last = Some((state.clone(), client_screen));
        if !self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.shown = true;
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.surface = None;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Paints an overlay state as premultiplied BGRA into `px` (`client_screen` sized,
/// top-down), clearing it first.
pub fn paint_into(px: &mut [u32], state: &OverlayState, client_screen: Rect) {
    let (w, h) = (client_screen.w, client_screen.h);
    debug_assert_eq!(px.len(), (w * h) as usize);
    px.fill(0);
    let px = &mut *px;
    let local = |r: Rect| Rect::new(r.x - client_screen.x, r.y - client_screen.y, r.w, r.h);
    if let Some(p) = state.preview {
        fill(px, w, h, local(p), ACCENT, PREVIEW_ALPHA);
    }
    for (i, g) in state.guides.iter().enumerate() {
        let a = if state.highlighted == Some(i) { HIGHLIGHT_ALPHA } else { GUIDE_ALPHA };
        let r = local(g.rect);
        fill(px, w, h, r, ACCENT, a);
        outline(px, w, h, r, BORDER, BORDER_ALPHA);
    }
}

/// Source-over a premultiplied colour on a rectangle (clipped).
fn fill(px: &mut [u32], w: i32, h: i32, r: Rect, rgb: (u8, u8, u8), alpha: f32) {
    let (x0, y0) = (r.x.max(0), r.y.max(0));
    let (x1, y1) = ((r.x + r.w).min(w), (r.y + r.h).min(h));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    let pm = |c: u8| (c as u32 * a + 127) / 255;
    let (sr, sg, sb) = (pm(rgb.0), pm(rgb.1), pm(rgb.2));
    let inv = 255 - a;
    for y in y0..y1 {
        let row = (y * w) as usize;
        for x in x0..x1 {
            let d = px[row + x as usize];
            let ch = |shift: u32, s: u32| -> u32 { s + (((d >> shift) & 0xFF) * inv + 127) / 255 };
            let na = ch(24, a);
            let nr = ch(16, sr);
            let ng = ch(8, sg);
            let nb = ch(0, sb);
            px[row + x as usize] = (na << 24) | (nr << 16) | (ng << 8) | nb;
        }
    }
}

fn outline(px: &mut [u32], w: i32, h: i32, r: Rect, rgb: (u8, u8, u8), alpha: f32) {
    if r.w <= 2 || r.h <= 2 {
        return;
    }
    fill(px, w, h, Rect::new(r.x, r.y, r.w, 1), rgb, alpha);
    fill(px, w, h, Rect::new(r.x, r.y + r.h - 1, r.w, 1), rgb, alpha);
    fill(px, w, h, Rect::new(r.x, r.y + 1, 1, r.h - 2), rgb, alpha);
    fill(px, w, h, Rect::new(r.x + r.w - 1, r.y + 1, 1, r.h - 2), rgb, alpha);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guides::Guide;
    use crate::layout::DropTarget;

    fn paint(state: &OverlayState, cs: Rect) -> Vec<u32> {
        let mut px = vec![0xDEAD_BEEFu32; (cs.w * cs.h) as usize]; // stale content must be cleared
        paint_into(&mut px, state, cs);
        px
    }

    fn at(px: &[u32], w: i32, x: i32, y: i32) -> u32 {
        px[(y * w + x) as usize]
    }

    #[test]
    fn preview_is_30_percent_premultiplied() {
        let cs = Rect::new(100, 100, 50, 40);
        let st = OverlayState { guides: vec![], highlighted: None, preview: Some(Rect::new(100, 100, 10, 10)) };
        let px = paint(&st, cs);
        let p = at(&px, 50, 5, 5);
        assert_eq!(p >> 24, 77); // 0.30 * 255
        assert_eq!((p >> 16) & 0xFF, 0); // R
        assert_eq!(p & 0xFF, (0xCC * 77 + 127) / 255); // B premultiplied
        assert_eq!(at(&px, 50, 20, 20), 0); // outside: transparent
    }

    #[test]
    fn highlighted_guide_is_opaque_and_clipped() {
        let cs = Rect::new(0, 0, 40, 40);
        let g = |x| Guide { rect: Rect::new(x, 10, 20, 20), target: DropTarget::Root };
        let st = OverlayState { guides: vec![g(0), g(30)], highlighted: Some(0), preview: None };
        let px = paint(&st, cs);
        assert_eq!(at(&px, 40, 10, 20) >> 24, 255);
        assert_eq!(at(&px, 40, 35, 20) >> 24, 217); // 0.85 * 255, clipped at x=40
        assert_eq!(px.len(), 1600);
    }
}
