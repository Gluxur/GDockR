#![allow(dead_code)]

use crate::geom::{Point, Rect};
use crate::layout::{Computed, GroupGeom, SlotId, SplitterId};

use crate::layout::{BandGeom, GroupId, PanelGeom, Side};

#[derive(Clone, Debug, PartialEq)]
pub enum FrameHit {
    Tab(SlotId),
    TabClose(SlotId),
    Pin(GroupId),
    BandTab(SlotId),
    Splitter(SplitterId),
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PanelHit {
    Tab(SlotId),
    TabClose(SlotId),
    Pin(GroupId),
    None,
}

pub fn pin_rect(strip: Rect, scale: f32) -> Rect {
    let side = (16.0 * scale).round() as i32;
    let margin = (4.0 * scale).round() as i32;
    Rect::new(strip.x + strip.w - margin - side, strip.y + (strip.h - side) / 2, side, side)
}

pub fn tab_rects(g: &GroupGeom, scale: f32) -> Vec<(SlotId, Rect, Rect)> {
    let n = g.slots.len() as i32;
    if n == 0 {
        return Vec::new();
    }
    let s = g.strip;
    let side = (16.0 * scale).round() as i32;
    let margin = (4.0 * scale).round() as i32;
    let avail = s.w - (side + 2 * margin);
    let w = ((200.0 * scale).round() as i32).min(avail / n);
    g.slots
        .iter()
        .enumerate()
        .map(|(i, &id)| {
            let tab = Rect::new(s.x + w * i as i32, s.y, w, s.h);
            let close = Rect::new(tab.x + tab.w - margin - side, tab.y + (tab.h - side) / 2, side, side);
            (id, tab, close)
        })
        .collect()
}

/// Application icon side in a tab (DIP).
pub const TAB_ICON_DIP: f32 = 16.0;

fn dip(v: f32, scale: f32) -> i32 {
    (v * scale).round() as i32
}

/// Icon and title rects of a horizontal tab whose title area ends at `text_end`
/// (strip tab: close box - 4 DIP; band tab: right edge - 8 DIP). Without an icon the
/// title starts 8 DIP in (historical layout); with one, the icon (16 DIP, vertically
/// centred) starts 6 DIP in and the title 4 DIP after it. An icon that does not fit
/// before `text_end` is dropped.
pub fn tab_content(tab: Rect, text_end: i32, has_icon: bool, scale: f32) -> (Option<Rect>, Rect) {
    let size = dip(TAB_ICON_DIP, scale);
    let icon = Rect::new(tab.x + dip(6.0, scale), tab.y + (tab.h - size) / 2, size, size);
    if has_icon && icon.x + icon.w <= text_end {
        let x = icon.x + icon.w + dip(4.0, scale);
        return (Some(icon), Rect::new(x, tab.y, text_end - x, tab.h));
    }
    let x = tab.x + dip(8.0, scale);
    (None, Rect::new(x, tab.y, text_end - x, tab.h))
}

/// Icon and title rects of a band tab. Horizontal band: as `tab_content`. Vertical band
/// (left/right): the icon stays upright at the top of the tab (6 DIP in, centred across);
/// the returned title box is in UNROTATED coordinates: a (h x w) box centred on the tab,
/// to be drawn rotated 90 degrees clockwise around the tab centre (its left edge lands on
/// the tab's top edge), starting after the icon.
pub fn band_tab_content(r: Rect, vertical: bool, has_icon: bool, scale: f32) -> (Option<Rect>, Rect) {
    let pad = dip(8.0, scale);
    if !vertical {
        return tab_content(r, r.x + r.w - pad, has_icon, scale);
    }
    let size = dip(TAB_ICON_DIP, scale);
    let icon = Rect::new(r.x + (r.w - size) / 2, r.y + dip(6.0, scale), size, size);
    let (icon, start) = if has_icon && icon.y + icon.h <= r.y + r.h - pad {
        (Some(icon), dip(6.0, scale) + size + dip(4.0, scale))
    } else {
        (None, pad)
    };
    let c = r.center();
    (icon, Rect::new(c.x - r.h / 2 + start, c.y - r.w / 2, r.h - start - pad, r.w))
}

pub fn band_tab_rects(b: &BandGeom, scale: f32) -> Vec<(SlotId, Rect)> {
    let slots: Vec<SlotId> = b.groups.iter().flat_map(|(_, s)| s.iter().copied()).collect();
    let n = slots.len() as i32;
    if n == 0 {
        return Vec::new();
    }
    let r = b.rect;
    let horizontal = matches!(b.side, Side::Top | Side::Bottom);
    let len = if horizontal { r.w } else { r.h };
    let l = ((160.0 * scale).round() as i32).min(len / n);
    slots
        .into_iter()
        .enumerate()
        .map(|(i, id)| {
            let off = l * i as i32;
            let rect = if horizontal {
                Rect::new(r.x + off, r.y, l, r.h)
            } else {
                Rect::new(r.x, r.y + off, r.w, l)
            };
            (id, rect)
        })
        .collect()
}

pub fn frame_hit(c: &Computed, p: Point, scale: f32) -> FrameHit {
    let tabs: Vec<_> = c.groups.iter().flat_map(|g| tab_rects(g, scale)).collect();
    if let Some((id, _, _)) = tabs.iter().find(|(_, _, close)| close.contains(p)) {
        return FrameHit::TabClose(*id);
    }
    if let Some((id, _, _)) = tabs.iter().find(|(_, tab, _)| tab.contains(p)) {
        return FrameHit::Tab(*id);
    }
    if let Some(g) = c.groups.iter().find(|g| pin_rect(g.strip, scale).contains(p)) {
        return FrameHit::Pin(g.id);
    }
    if let Some((id, _)) = c.bands.iter().flat_map(|b| band_tab_rects(b, scale)).find(|(_, r)| r.contains(p)) {
        return FrameHit::BandTab(id);
    }
    if let Some(s) = c.splitters.iter().find(|s| s.rect.contains(p)) {
        return FrameHit::Splitter(s.id.clone());
    }
    FrameHit::None
}

pub fn panel_hit(p: &PanelGeom, pt: Point, scale: f32) -> PanelHit {
    let tabs = tab_rects(&p.group, scale);
    if let Some((id, _, _)) = tabs.iter().find(|(_, _, close)| close.contains(pt)) {
        return PanelHit::TabClose(*id);
    }
    if let Some((id, _, _)) = tabs.iter().find(|(_, tab, _)| tab.contains(pt)) {
        return PanelHit::Tab(*id);
    }
    if pin_rect(p.group.strip, scale).contains(pt) {
        return PanelHit::Pin(p.group.id);
    }
    PanelHit::None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Orientation, SplitterGeom, Side, BandGeom, PanelGeom};

    fn group(strip_w: i32, slots: Vec<SlotId>) -> GroupGeom {
        GroupGeom {
            id: 1,
            strip: Rect::new(10, 20, strip_w, 30),
            content: Rect::new(10, 50, strip_w, 200),
            slots,
            active: 0,
        }
    }

    #[test]
    fn tabs_shrink_when_crowded() {
        let g = group(300, vec![1, 2, 3]);
        let t = tab_rects(&g, 1.0);
        assert_eq!(t.len(), 3);
        for (i, (_, r, _)) in t.iter().enumerate() {
            assert_eq!(r.w, 92); // was 100 before the pin area was reserved
            assert_eq!(r.x, 10 + 92 * i as i32);
            assert_eq!((r.y, r.h), (20, 30));
        }
    }

    #[test]
    fn tabs_capped_and_close_geometry() {
        let g = group(1000, vec![7]);
        let t = tab_rects(&g, 1.0);
        let (id, tab, close) = t[0];
        assert_eq!(id, 7);
        assert_eq!(tab.w, 200);
        assert_eq!(close, Rect::new(10 + 200 - 4 - 16, 20 + (30 - 16) / 2, 16, 16));
        let t2 = tab_rects(&g, 2.0);
        assert_eq!(t2[0].1.w, 400);
        assert_eq!(t2[0].2.w, 32);
        assert!(tab_rects(&group(300, vec![]), 1.0).is_empty());
    }

    #[test]
    fn hit_close_box_before_tab() {
        let g = group(1000, vec![7, 8]);
        let close = tab_rects(&g, 1.0)[0].2;
        let c = Computed { groups: vec![g], splitters: vec![], ..Default::default() };
        assert_eq!(frame_hit(&c, Point { x: close.x + 2, y: close.y + 2 }, 1.0), FrameHit::TabClose(7));
        assert_eq!(frame_hit(&c, Point { x: 12, y: 22 }, 1.0), FrameHit::Tab(7));
        assert_eq!(frame_hit(&c, Point { x: 215, y: 22 }, 1.0), FrameHit::Tab(8));
        assert_eq!(frame_hit(&c, Point { x: 700, y: 22 }, 1.0), FrameHit::None);
    }

    #[test]
    fn hit_splitter() {
        let id = SplitterId { path: vec![], index: 0 };
        let c = Computed {
            groups: vec![],
            splitters: vec![SplitterGeom {
                id: id.clone(),
                rect: Rect::new(100, 0, 6, 400),
                orientation: Orientation::Horizontal,
            }],
            ..Default::default()
        };
        assert_eq!(frame_hit(&c, Point { x: 102, y: 50 }, 1.0), FrameHit::Splitter(id));
        assert_eq!(frame_hit(&c, Point { x: 50, y: 50 }, 1.0), FrameHit::None);
    }

    fn band(side: Side, rect: Rect, slots: Vec<SlotId>) -> BandGeom {
        BandGeom { side, rect, groups: vec![(5, slots)] }
    }

    #[test]
    fn pin_rect_right_of_strip() {
        assert_eq!(pin_rect(Rect::new(10, 20, 300, 30), 1.0), Rect::new(290, 27, 16, 16));
    }

    #[test]
    fn tabs_leave_room_for_pin() {
        let t = tab_rects(&group(300, vec![1, 2, 3]), 1.0);
        assert_eq!(t[0].1.w, (300 - 24) / 3);
    }

    #[test]
    fn band_tabs_vertical_on_left() {
        let b = band(Side::Left, Rect::new(0, 0, 24, 800), vec![1, 2]);
        assert_eq!(
            band_tab_rects(&b, 1.0),
            vec![(1, Rect::new(0, 0, 24, 160)), (2, Rect::new(0, 160, 24, 160))]
        );
    }

    #[test]
    fn band_tabs_shrink_when_crowded() {
        let b = band(Side::Bottom, Rect::new(0, 776, 300, 24), vec![1, 2, 3]);
        let t = band_tab_rects(&b, 1.0);
        assert_eq!(t.len(), 3);
        assert!(t.iter().all(|(_, r)| r.w == 100 && r.h == 24 && r.y == 776));
        assert_eq!(t[2].1.x, 200);
    }

    #[test]
    fn hit_pin_and_band_tab() {
        let g = group(1000, vec![7]);
        let pin = pin_rect(g.strip, 1.0);
        let c = Computed {
            groups: vec![g],
            bands: vec![band(Side::Left, Rect::new(0, 100, 24, 600), vec![40, 41])],
            ..Default::default()
        };
        assert_eq!(frame_hit(&c, Point { x: pin.x + 2, y: pin.y + 2 }, 1.0), FrameHit::Pin(1));
        assert_eq!(frame_hit(&c, Point { x: 5, y: 110 }, 1.0), FrameHit::BandTab(40));
        assert_eq!(frame_hit(&c, Point { x: 5, y: 300 }, 1.0), FrameHit::BandTab(41));
    }

    #[test]
    fn tab_content_without_icon_is_the_historical_layout() {
        let tab = Rect::new(10, 20, 200, 30);
        // Strip tab: title from x + 8 to close.x - 4 (close at 190 -> text_end 186).
        assert_eq!(tab_content(tab, 186, false, 1.0), (None, Rect::new(18, 20, 168, 30)));
        assert_eq!(tab_content(tab, 186, false, 1.5), (None, Rect::new(22, 20, 164, 30)));
    }

    #[test]
    fn tab_content_icon_left_of_title() {
        let tab = Rect::new(10, 20, 200, 30);
        let (icon, text) = tab_content(tab, 186, true, 1.0);
        assert_eq!(icon, Some(Rect::new(16, 27, 16, 16)));
        assert_eq!(text, Rect::new(36, 20, 150, 30));
        // 1.5: icon 24 px, 9 px in, centred in 45 px; title 6 px after it.
        let tab = Rect::new(0, 0, 300, 45);
        let (icon, text) = tab_content(tab, 270, true, 1.5);
        assert_eq!(icon, Some(Rect::new(9, 10, 24, 24)));
        assert_eq!(text, Rect::new(39, 0, 231, 45));
    }

    #[test]
    fn tab_content_drops_icon_that_does_not_fit() {
        let tab = Rect::new(0, 0, 20, 30);
        assert_eq!(tab_content(tab, 16, true, 1.0), tab_content(tab, 16, false, 1.0));
    }

    #[test]
    fn band_tab_content_horizontal() {
        let r = Rect::new(0, 776, 160, 24);
        assert_eq!(band_tab_content(r, false, false, 1.0), (None, Rect::new(8, 776, 144, 24)));
        let (icon, text) = band_tab_content(r, false, true, 1.0);
        assert_eq!(icon, Some(Rect::new(6, 780, 16, 16)));
        assert_eq!(text, Rect::new(26, 776, 126, 24));
        let r = Rect::new(0, 0, 240, 36);
        let (icon, text) = band_tab_content(r, false, true, 1.5);
        assert_eq!(icon, Some(Rect::new(9, 6, 24, 24)));
        assert_eq!(text, Rect::new(39, 0, 189, 36));
    }

    #[test]
    fn band_tab_content_vertical() {
        // Left band tab 24 x 160 at (0, 100): centre (12, 180).
        let r = Rect::new(0, 100, 24, 160);
        // No icon: historical box (h x w) centred, 8 px padding at both ends.
        assert_eq!(band_tab_content(r, true, false, 1.0), (None, Rect::new(12 - 80 + 8, 180 - 12, 144, 24)));
        let (icon, text) = band_tab_content(r, true, true, 1.0);
        assert_eq!(icon, Some(Rect::new(4, 106, 16, 16)));
        // Title starts 6 + 16 + 4 = 26 px from the top once rotated.
        assert_eq!(text, Rect::new(12 - 80 + 26, 168, 160 - 26 - 8, 24));
        let r = Rect::new(0, 0, 36, 240);
        let (icon, text) = band_tab_content(r, true, true, 1.5);
        assert_eq!(icon, Some(Rect::new(6, 9, 24, 24)));
        assert_eq!(text, Rect::new(18 - 120 + 39, 120 - 18, 240 - 39 - 12, 36));
    }

    #[test]
    fn panel_hit_pin_and_close() {
        let g = group(1000, vec![7, 8]);
        let close = tab_rects(&g, 1.0)[1].2;
        let pin = pin_rect(g.strip, 1.0);
        let p = PanelGeom { side: Side::Left, group: g, grip: Rect::new(0, 0, 6, 100) };
        assert_eq!(panel_hit(&p, Point { x: close.x + 2, y: close.y + 2 }, 1.0), PanelHit::TabClose(8));
        assert_eq!(panel_hit(&p, Point { x: pin.x + 2, y: pin.y + 2 }, 1.0), PanelHit::Pin(1));
        assert_eq!(panel_hit(&p, Point { x: 12, y: 22 }, 1.0), PanelHit::Tab(7));
        assert_eq!(panel_hit(&p, Point { x: 5000, y: 5000 }, 1.0), PanelHit::None);
    }
}
