//! Direct2D / DirectWrite rendering of the frame client area (tab strips, splitters).
//! Device-dependent resources are dropped on `D2DERR_RECREATE_TARGET` and rebuilt
//! on the next paint. The render target uses 96 DPI so one unit = one pixel; sizes
//! are scaled by the frame's DPI scale explicitly.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::w;

use crate::geom::Rect;

const BG: u32 = 0x1E1E1E;
const STRIP: u32 = 0x252526;
const TAB_ACTIVE: u32 = 0x1E1E1E;
const ACCENT: u32 = 0x007ACC;
const TEXT: u32 = 0xCCCCCC;
const TEXT_EMPTY: u32 = 0x6E6E6E;
const SEPARATOR: u32 = 0x2D2D30;

pub struct TabView {
    pub rect: Rect,
    pub close: Rect,
    pub title: String,
    pub active: bool,
    /// Window gone: greyed italic title.
    pub empty: bool,
}

pub struct GroupView {
    pub strip: Rect,
    pub tabs: Vec<TabView>,
}

#[derive(Default)]
pub struct Scene {
    pub groups: Vec<GroupView>,
    pub splitters: Vec<Rect>,
}

struct Formats {
    scale: f32,
    normal: IDWriteTextFormat,
    italic: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    hint: IDWriteTextFormat,
}

pub struct Renderer {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    formats: Option<Formats>,
}

fn color(rgb: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

fn rf(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x as f32, top: r.y as f32, right: (r.x + r.w) as f32, bottom: (r.y + r.h) as f32 }
}

impl Renderer {
    pub fn new() -> windows::core::Result<Renderer> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Renderer { d2d, dwrite, target: None, brush: None, formats: None })
        }
    }

    fn format(&self, size: f32, style: DWRITE_FONT_STYLE, center: bool) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            let f = self.dwrite.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                style,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            if center {
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
            let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            f.SetTrimming(&trimming, &sign)?;
            Ok(f)
        }
    }

    fn ensure_formats(&mut self, scale: f32) -> windows::core::Result<()> {
        if self.formats.as_ref().is_some_and(|f| f.scale == scale) {
            return Ok(());
        }
        self.formats = Some(Formats {
            scale,
            normal: self.format(12.0 * scale, DWRITE_FONT_STYLE_NORMAL, false)?,
            italic: self.format(12.0 * scale, DWRITE_FONT_STYLE_ITALIC, false)?,
            glyph: self.format(12.0 * scale, DWRITE_FONT_STYLE_NORMAL, true)?,
            hint: self.format(14.0 * scale, DWRITE_FONT_STYLE_ITALIC, true)?,
        });
        Ok(())
    }

    fn ensure_target(&mut self, hwnd: HWND) -> windows::core::Result<()> {
        if self.target.is_some() {
            return Ok(());
        }
        let size = client_size(hwnd);
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES { dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: size,
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let target = self.d2d.CreateHwndRenderTarget(&props, &hprops)?;
            let brush = target.CreateSolidColorBrush(&color(TEXT), None)?;
            self.target = Some(target);
            self.brush = Some(brush);
        }
        Ok(())
    }

    /// WM_SIZE.
    pub fn resize(&mut self, hwnd: HWND) {
        if let Some(t) = &self.target {
            let size = client_size(hwnd);
            if unsafe { t.Resize(&size) }.is_err() {
                self.discard();
            }
        }
    }

    fn discard(&mut self) {
        self.brush = None;
        self.target = None;
    }

    /// Draws the scene (call between BeginPaint / EndPaint).
    pub fn render(&mut self, hwnd: HWND, scene: &Scene, scale: f32) {
        if self.ensure_formats(scale).is_err() || self.ensure_target(hwnd).is_err() {
            return;
        }
        let (Some(t), Some(b), Some(f)) = (self.target.clone(), self.brush.clone(), self.formats.as_ref()) else {
            return;
        };
        let px = |v: f32| (v * scale).round() as i32;
        unsafe {
            t.BeginDraw();
            t.Clear(Some(&color(BG)));
            let fill = |r: Rect, c: u32| {
                b.SetColor(&color(c));
                t.FillRectangle(&rf(r), &b);
            };
            let text = |s: &str, r: Rect, fmt: &IDWriteTextFormat, c: u32| {
                if r.w <= 0 {
                    return;
                }
                b.SetColor(&color(c));
                let wide: Vec<u16> = s.encode_utf16().collect();
                t.DrawText(&wide, fmt, &rf(r), &b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            };

            if scene.groups.is_empty() {
                let mut r = RECT::default();
                let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut r);
                let client = Rect::new(0, 0, r.right, r.bottom);
                text("Glissez une fenêtre ici pour l'ancrer", client, &f.hint, TEXT_EMPTY);
            }

            for g in &scene.groups {
                fill(g.strip, STRIP);
                for tab in &g.tabs {
                    if tab.active {
                        fill(tab.rect, TAB_ACTIVE);
                        fill(Rect::new(tab.rect.x, tab.rect.y, tab.rect.w, px(2.0).max(1)), ACCENT);
                    }
                    // separator on the right edge of each tab
                    fill(Rect::new(tab.rect.x + tab.rect.w - 1, tab.rect.y + px(6.0), 1, tab.rect.h - px(12.0)), SEPARATOR);
                    let pad = px(8.0);
                    let title_r = Rect::new(tab.rect.x + pad, tab.rect.y, tab.close.x - px(4.0) - (tab.rect.x + pad), tab.rect.h);
                    let (fmt, c) = if tab.empty { (&f.italic, TEXT_EMPTY) } else { (&f.normal, TEXT) };
                    let title = if tab.title.is_empty() { "(sans titre)" } else { tab.title.as_str() };
                    text(title, title_r, fmt, c);
                    text("\u{2715}", tab.close, &f.glyph, if tab.empty { TEXT_EMPTY } else { TEXT });
                }
            }
            for s in &scene.splitters {
                fill(*s, SEPARATOR);
            }
            if let Err(e) = t.EndDraw(None, None)
                && e.code() == D2DERR_RECREATE_TARGET
            {
                self.discard();
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
            }
        }
    }
}

fn client_size(hwnd: HWND) -> D2D_SIZE_U {
    let mut r = RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut r);
    }
    D2D_SIZE_U { width: r.right.max(1) as u32, height: r.bottom.max(1) as u32 }
}
