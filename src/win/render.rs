//! Direct2D / DirectWrite rendering of the frame client area (tab strips, pins,
//! auto-hide bands, splitters) and of the open panel's header popup.
//! Device-dependent resources are dropped on `D2DERR_RECREATE_TARGET` and rebuilt
//! on the next paint. The render target uses 96 DPI so one unit = one pixel; sizes
//! are scaled by the frame's DPI scale explicitly.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Imaging::IWICBitmap;
use windows::core::w;
use windows_numerics::{Matrix3x2, Vector2};

use std::collections::HashMap;

use crate::framehit::{TAB_ICON_DIP, band_tab_content, tab_content};
use crate::geom::Rect;
use crate::layout::Side;

const BG: u32 = 0x1E1E1E;
const STRIP: u32 = 0x252526;
const TAB_ACTIVE: u32 = 0x1E1E1E;
const ACCENT: u32 = 0x007ACC;
const TEXT: u32 = 0xCCCCCC;
const TEXT_EMPTY: u32 = 0x6E6E6E;
const SEPARATOR: u32 = 0x2D2D30;
const BAND: u32 = 0x2D2D30;

/// Application icon of a docked window (`icon.rs`): device-independent PBGRA pixels.
/// `id` is unique per fetch: views compare by it, renderers key their D2D copies on it.
#[derive(Clone)]
pub struct TabIcon {
    pub id: u64,
    pub bitmap: IWICBitmap,
}

impl PartialEq for TabIcon {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
    }
}

impl std::fmt::Debug for TabIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TabIcon({})", self.id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabView {
    pub rect: Rect,
    pub close: Rect,
    pub title: String,
    pub active: bool,
    /// Window gone: greyed italic title.
    pub empty: bool,
    pub icon: Option<TabIcon>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupView {
    pub strip: Rect,
    pub tabs: Vec<TabView>,
    /// Pin button; `pinned` = group in the tree (vertical pin), else auto-hide (sideways pin).
    pub pin: Option<Rect>,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BandTabView {
    pub rect: Rect,
    pub title: String,
    /// Tab of the open panel (highlighted).
    pub open: bool,
    pub icon: Option<TabIcon>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BandView {
    pub side: Side,
    pub rect: Rect,
    pub tabs: Vec<BandTabView>,
}

#[derive(Default)]
pub struct Scene {
    pub groups: Vec<GroupView>,
    pub splitters: Vec<Rect>,
    pub bands: Vec<BandView>,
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
    /// D2D copies of the scene's icons (device-dependent): id -> (pixel size, bitmap);
    /// `None` = creation failed at that size, not retried before `discard()`.
    icons: HashMap<u64, (u32, Option<ID2D1Bitmap>)>,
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
            Ok(Renderer { d2d, dwrite, target: None, brush: None, formats: None, icons: HashMap::new() })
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
            let trimming =
                DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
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
            let hprops =
                D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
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
        self.icons.clear();
        self.brush = None;
        self.target = None;
    }

    /// D2D bitmaps for every icon of `scene` at `px` x `px`; the others are freed
    /// (slot removed or icon replaced).
    fn prepare_icons(&mut self, scene: &Scene, px: u32) {
        let Some(t) = &self.target else { return };
        let icons = scene
            .groups
            .iter()
            .flat_map(|g| g.tabs.iter().filter_map(|t| t.icon.as_ref()))
            .chain(scene.bands.iter().flat_map(|b| b.tabs.iter().filter_map(|t| t.icon.as_ref())));
        let mut used = Vec::new();
        for icon in icons {
            used.push(icon.id);
            if self.icons.get(&icon.id).is_some_and(|(s, _)| *s == px) {
                continue;
            }
            let bmp =
                super::icon::scaled(icon, px).and_then(|src| unsafe { t.CreateBitmapFromWicBitmap(&src, None) }.ok());
            self.icons.insert(icon.id, (px, bmp));
        }
        self.icons.retain(|id, _| used.contains(id));
    }

    /// Draws the scene (call between BeginPaint / EndPaint).
    pub fn render(&mut self, hwnd: HWND, scene: &Scene, scale: f32) {
        if self.ensure_formats(scale).is_err() || self.ensure_target(hwnd).is_err() {
            return;
        }
        let px = |v: f32| (v * scale).round() as i32;
        self.prepare_icons(scene, px(TAB_ICON_DIP).max(1) as u32);
        let (Some(t), Some(b), Some(f)) = (self.target.clone(), self.brush.clone(), self.formats.as_ref()) else {
            return;
        };
        let icons = &self.icons;
        let bitmap = |i: &Option<TabIcon>| i.as_ref().and_then(|i| icons.get(&i.id)).and_then(|(_, b)| b.clone());
        unsafe {
            let image = |bmp: &ID2D1Bitmap, r: Rect, opacity: f32| {
                t.DrawBitmap(bmp, Some(&rf(r)), opacity, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            };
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

            if scene.groups.is_empty() && scene.bands.is_empty() {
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
                    fill(
                        Rect::new(tab.rect.x + tab.rect.w - 1, tab.rect.y + px(6.0), 1, tab.rect.h - px(12.0)),
                        SEPARATOR,
                    );
                    let bmp = bitmap(&tab.icon);
                    let (icon_r, title_r) = tab_content(tab.rect, tab.close.x - px(4.0), bmp.is_some(), scale);
                    if let (Some(bmp), Some(r)) = (&bmp, icon_r) {
                        image(bmp, r, if tab.empty { 0.5 } else { 1.0 });
                    }
                    let (fmt, c) = if tab.empty { (&f.italic, TEXT_EMPTY) } else { (&f.normal, TEXT) };
                    let title = if tab.title.is_empty() { "(sans titre)" } else { tab.title.as_str() };
                    text(title, title_r, fmt, c);
                    text("\u{2715}", tab.close, &f.glyph, if tab.empty { TEXT_EMPTY } else { TEXT });
                }
                if let Some(pin) = g.pin {
                    draw_pin(&t, &b, pin, g.pinned, scale);
                }
            }
            for band in &scene.bands {
                fill(band.rect, BAND);
                let vertical = matches!(band.side, Side::Left | Side::Right);
                for tab in &band.tabs {
                    let r = tab.rect;
                    if tab.open {
                        fill(r, ACCENT);
                    }
                    // 1 px gap between tabs (end edge).
                    let gap = if vertical {
                        Rect::new(r.x, r.y + r.h - 1, r.w, 1)
                    } else {
                        Rect::new(r.x + r.w - 1, r.y, 1, r.h)
                    };
                    fill(gap, BG);
                    let title = if tab.title.is_empty() { "(sans titre)" } else { tab.title.as_str() };
                    let bmp = bitmap(&tab.icon);
                    let (icon_r, text_r) = band_tab_content(r, vertical, bmp.is_some(), scale);
                    if let (Some(bmp), Some(ir)) = (&bmp, icon_r) {
                        image(bmp, ir, 1.0); // upright, even on a vertical band
                    }
                    if vertical {
                        // Text laid out horizontally in a (h x w) box centred on the tab,
                        // then rotated 90 degrees clockwise around the tab centre.
                        let c = r.center();
                        let boxed = text_r;
                        t.SetTransform(&Matrix3x2::rotation_around(90.0, Vector2 { x: c.x as f32, y: c.y as f32 }));
                        text(title, boxed, &f.normal, TEXT);
                        t.SetTransform(&Matrix3x2::identity());
                    } else {
                        text(title, text_r, &f.normal, TEXT);
                    }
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

/// Pin glyph drawn with D2D primitives (head, collar, needle), in the text colour.
/// `pinned`: needle pointing down (group docked in the tree); otherwise rotated 90
/// degrees clockwise, needle pointing left (auto-hide group, as in Visual Studio).
fn draw_pin(t: &ID2D1HwndRenderTarget, b: &ID2D1SolidColorBrush, r: Rect, pinned: bool, scale: f32) {
    let s = r.w.min(r.h) as f32;
    let (x0, y0) = (r.x as f32 + (r.w as f32 - s) / 2.0, r.y as f32 + (r.h as f32 - s) / 2.0);
    let p = |fx: f32, fy: f32| Vector2 { x: x0 + fx * s, y: y0 + fy * s };
    let stroke = scale.max(1.0);
    unsafe {
        b.SetColor(&color(TEXT));
        if !pinned {
            let c = Vector2 { x: x0 + s / 2.0, y: y0 + s / 2.0 };
            t.SetTransform(&Matrix3x2::rotation_around(90.0, c));
        }
        let (a, z) = (p(0.34, 0.08), p(0.66, 0.50));
        t.DrawRectangle(&D2D_RECT_F { left: a.x, top: a.y, right: z.x, bottom: z.y }, b, stroke, None);
        // Inner stripe of the head (gives the VS look at small sizes).
        t.DrawLine(p(0.56, 0.12), p(0.56, 0.48), b, stroke, None);
        t.DrawLine(p(0.18, 0.52), p(0.82, 0.52), b, stroke, None);
        t.DrawLine(p(0.5, 0.52), p(0.5, 0.94), b, stroke, None);
        if !pinned {
            t.SetTransform(&Matrix3x2::identity());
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
