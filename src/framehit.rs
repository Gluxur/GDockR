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
