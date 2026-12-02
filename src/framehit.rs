#![allow(dead_code)]

use crate::geom::{Point, Rect};
use crate::layout::{Computed, GroupGeom, SlotId, SplitterId};

#[derive(Clone, Debug, PartialEq)]
pub enum FrameHit {
    Tab(SlotId),
    TabClose(SlotId),
    Splitter(SplitterId),
    None,
}

pub fn tab_rects(g: &GroupGeom, scale: f32) -> Vec<(SlotId, Rect, Rect)> {
    let n = g.slots.len() as i32;
    if n == 0 {
        return Vec::new();
    }
    let s = g.strip;
    let w = ((200.0 * scale).round() as i32).min(s.w / n);
    let side = (16.0 * scale).round() as i32;
    let margin = (4.0 * scale).round() as i32;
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

pub fn frame_hit(c: &Computed, p: Point, scale: f32) -> FrameHit {
    let tabs: Vec<_> = c.groups.iter().flat_map(|g| tab_rects(g, scale)).collect();
    if let Some((id, _, _)) = tabs.iter().find(|(_, _, close)| close.contains(p)) {
        return FrameHit::TabClose(*id);
    }
    if let Some((id, _, _)) = tabs.iter().find(|(_, tab, _)| tab.contains(p)) {
        return FrameHit::Tab(*id);
    }
    if let Some(s) = c.splitters.iter().find(|s| s.rect.contains(p)) {
        return FrameHit::Splitter(s.id.clone());
    }
    FrameHit::None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Orientation, SplitterGeom};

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
            assert_eq!(r.w, 100);
            assert_eq!(r.x, 10 + 100 * i as i32);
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
}
