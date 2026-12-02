#![allow(dead_code)]

use crate::geom::{Point, Rect};
use crate::layout::{Computed, DropTarget, Side};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guide {
    pub rect: Rect,
    pub target: DropTarget,
}

fn px(v: f32, scale: f32) -> i32 {
    (v * scale).round() as i32
}

fn square_at(c: Point, g: i32) -> Rect {
    Rect::new(c.x - g / 2, c.y - g / 2, g, g)
}

/// Guides en coordonnees ecran. `computed` est en coordonnees client.
/// Les guides de la croix precedent ceux des bords (la croix gagne au hit).
pub fn guides(client_screen: Rect, computed: &Computed, cursor: Point, scale: f32) -> Vec<Guide> {
    let g = px(32.0, scale);
    let gap = px(4.0, scale);
    let inset = px(8.0, scale);

    if computed.groups.is_empty() {
        return vec![Guide { rect: square_at(client_screen.center(), g), target: DropTarget::Root }];
    }

    let mut out = Vec::new();

    for gg in &computed.groups {
        let content = Rect::new(
            gg.content.x + client_screen.x,
            gg.content.y + client_screen.y,
            gg.content.w,
            gg.content.h,
        );
        if content.contains(cursor) {
            let c = content.center();
            let d = g + gap;
            let cross = [
                (None, 0, 0),
                (Some(Side::Left), -d, 0),
                (Some(Side::Right), d, 0),
                (Some(Side::Top), 0, -d),
                (Some(Side::Bottom), 0, d),
            ];
            for (side, dx, dy) in cross {
                out.push(Guide {
                    rect: square_at(Point { x: c.x + dx, y: c.y + dy }, g),
                    target: DropTarget::Group { group: gg.id, side },
                });
            }
            break;
        }
    }

    let c = client_screen.center();
    let edges = [
        (Side::Left, Point { x: client_screen.x + inset + g / 2, y: c.y }),
        (Side::Right, Point { x: client_screen.x + client_screen.w - inset - g + g / 2, y: c.y }),
        (Side::Top, Point { x: c.x, y: client_screen.y + inset + g / 2 }),
        (Side::Bottom, Point { x: c.x, y: client_screen.y + client_screen.h - inset - g + g / 2 }),
    ];
    for (side, p) in edges {
        out.push(Guide { rect: square_at(p, g), target: DropTarget::FrameEdge(side) });
    }
    out
}

/// Cible du premier guide contenant le curseur.
pub fn hit(guides: &[Guide], cursor: Point) -> Option<DropTarget> {
    guides.iter().find(|g| g.rect.contains(cursor)).map(|g| g.target)
}

fn half(r: Rect, side: Side) -> Rect {
    match side {
        Side::Left => Rect::new(r.x, r.y, r.w / 2, r.h),
        Side::Right => Rect::new(r.x + r.w / 2, r.y, r.w - r.w / 2, r.h),
        Side::Top => Rect::new(r.x, r.y, r.w, r.h / 2),
        Side::Bottom => Rect::new(r.x, r.y + r.h / 2, r.w, r.h - r.h / 2),
    }
}

fn quarter(r: Rect, side: Side) -> Rect {
    match side {
        Side::Left => Rect::new(r.x, r.y, r.w / 4, r.h),
        Side::Right => Rect::new(r.x + r.w - r.w / 4, r.y, r.w / 4, r.h),
        Side::Top => Rect::new(r.x, r.y, r.w, r.h / 4),
        Side::Bottom => Rect::new(r.x, r.y + r.h - r.h / 4, r.w, r.h / 4),
    }
}

/// Zone de l'arbre (client moins les bandes) en coordonnees ecran.
fn inner_screen(computed: &Computed, client_screen: Rect) -> Rect {
    let i = computed.inner;
    Rect::new(i.x + client_screen.x, i.y + client_screen.y, i.w, i.h)
}

/// Rectangle d'apercu en coordonnees ecran.
pub fn preview_rect(target: DropTarget, computed: &Computed, client_screen: Rect) -> Rect {
    match target {
        DropTarget::Root => inner_screen(computed, client_screen),
        DropTarget::FrameEdge(side) => quarter(inner_screen(computed, client_screen), side),
        DropTarget::Group { group, side } => {
            match computed.groups.iter().find(|g| g.id == group) {
                None => client_screen,
                Some(gg) => {
                    let c = Rect::new(
                        gg.content.x + client_screen.x,
                        gg.content.y + client_screen.y,
                        gg.content.w,
                        gg.content.h,
                    );
                    match side {
                        None => c,
                        Some(s) => half(c, s),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{GroupGeom, Layout, Metrics};

    const M: Metrics = Metrics { tab_strip_h: 30, splitter: 6, min_pane: 80, band: 24 };

    fn one_group(client: Rect) -> (Computed, u32) {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        let c = l.compute(client, &M);
        let id = c.groups[0].id;
        (c, id)
    }

    #[test]
    fn empty_layout_has_single_root_guide() {
        let client = Rect::new(100, 100, 1000, 800);
        let c = Layout::new().compute(Rect::new(0, 0, 1000, 800), &M);
        let gs = guides(client, &c, Point { x: 0, y: 0 }, 1.0);
        assert_eq!(gs.len(), 1);
        assert_eq!(gs[0].target, DropTarget::Root);
        assert_eq!(gs[0].rect.center(), client.center());
    }

    #[test]
    fn cursor_outside_groups_gives_only_edges() {
        let client = Rect::new(0, 0, 1000, 800);
        let (c, _) = one_group(Rect::new(0, 0, 1000, 800));
        let gs = guides(client, &c, Point { x: -5, y: -5 }, 1.0);
        assert_eq!(gs.len(), 4);
        assert!(gs.iter().all(|g| matches!(g.target, DropTarget::FrameEdge(_))));
    }

    #[test]
    fn cursor_in_group_adds_cross() {
        let client = Rect::new(0, 0, 1000, 800);
        let (c, id) = one_group(Rect::new(0, 0, 1000, 800));
        let center = c.groups[0].content.center();
        let gs = guides(client, &c, center, 1.0);
        assert_eq!(gs.len(), 9);
        assert_eq!(hit(&gs, center), Some(DropTarget::Group { group: id, side: None }));
    }

    #[test]
    fn guides_scale_with_dpi() {
        let client = Rect::new(0, 0, 1000, 800);
        let (c, _) = one_group(Rect::new(0, 0, 1000, 800));
        let gs = guides(client, &c, Point { x: -5, y: -5 }, 1.5);
        assert_eq!(gs[0].rect.w, 48);
    }

    #[test]
    fn preview_left_half_of_group() {
        let client = Rect::new(100, 100, 1000, 800);
        let c = Computed {
            groups: vec![GroupGeom {
                id: 7,
                strip: Rect::new(0, 0, 1000, 30),
                content: Rect::new(0, 30, 1000, 770),
                slots: vec![1],
                active: 0,
            }],
            splitters: vec![],
            ..Default::default()
        };
        let r = preview_rect(DropTarget::Group { group: 7, side: Some(Side::Left) }, &c, client);
        assert_eq!(r, Rect::new(100, 130, 500, 770));
    }

    #[test]
    fn preview_root_and_edge_use_inner_not_client_when_band_present() {
        let client = Rect::new(100, 100, 1000, 800);
        let c = Computed { inner: Rect::new(24, 0, 976, 800), ..Default::default() };
        assert_eq!(preview_rect(DropTarget::Root, &c, client), Rect::new(124, 100, 976, 800));
        assert_eq!(
            preview_rect(DropTarget::FrameEdge(Side::Right), &c, client),
            Rect::new(124 + 976 - 244, 100, 244, 800)
        );
        assert_eq!(
            preview_rect(DropTarget::FrameEdge(Side::Left), &c, client),
            Rect::new(124, 100, 244, 800)
        );
    }

    #[test]
    fn preview_frame_edge_right_quarter() {
        let client = Rect::new(0, 0, 1000, 800);
        let c = Computed { inner: Rect::new(0, 0, 1000, 800), ..Default::default() };
        let r = preview_rect(DropTarget::FrameEdge(Side::Right), &c, client);
        assert_eq!(r, Rect::new(750, 0, 250, 800));
    }
}
