#![allow(dead_code)]

use crate::geom::Rect;

pub type SlotId = u32;
pub type GroupId = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    /// gauche -> droite
    Horizontal,
    /// haut -> bas
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Root,
    /// `side: None` = centre / onglet
    Group { group: GroupId, side: Option<Side> },
    FrameEdge(Side),
}

#[derive(Clone, Debug)]
pub struct Metrics {
    pub tab_strip_h: i32,
    pub splitter: i32,
    pub min_pane: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitterId {
    pub path: Vec<usize>,
    pub index: usize,
}

#[derive(Clone, Debug)]
pub struct GroupGeom {
    pub id: GroupId,
    pub strip: Rect,
    pub content: Rect,
    pub slots: Vec<SlotId>,
    pub active: usize,
}

#[derive(Clone, Debug)]
pub struct SplitterGeom {
    pub id: SplitterId,
    pub rect: Rect,
    pub orientation: Orientation,
}

#[derive(Clone, Debug)]
pub struct Computed {
    pub groups: Vec<GroupGeom>,
    pub splitters: Vec<SplitterGeom>,
}

impl Side {
    fn orientation(self) -> Orientation {
        match self {
            Side::Left | Side::Right => Orientation::Horizontal,
            Side::Top | Side::Bottom => Orientation::Vertical,
        }
    }
    /// Le nouveau groupe vient avant (gauche / haut).
    fn is_first(self) -> bool {
        matches!(self, Side::Left | Side::Top)
    }
}

#[derive(Clone, Debug)]
struct Group {
    id: GroupId,
    slots: Vec<SlotId>,
    active: usize,
}

#[derive(Clone, Debug)]
enum Node {
    Group(Group),
    Split { orientation: Orientation, children: Vec<Node>, ratios: Vec<f32> },
}

#[derive(Default)]
pub struct Layout {
    root: Option<Node>,
    next_group: GroupId,
}

fn find_path(node: &Node, gid: GroupId, path: &mut Vec<usize>) -> bool {
    match node {
        Node::Group(g) => g.id == gid,
        Node::Split { children, .. } => {
            for (i, c) in children.iter().enumerate() {
                path.push(i);
                if find_path(c, gid, path) {
                    return true;
                }
                path.pop();
            }
            false
        }
    }
}

fn node_at_mut<'a>(mut node: &'a mut Node, path: &[usize]) -> &'a mut Node {
    for &i in path {
        match node {
            Node::Split { children, .. } => node = &mut children[i],
            Node::Group(_) => unreachable!("invalid path"),
        }
    }
    node
}

fn first_group(node: &Node) -> GroupId {
    match node {
        Node::Group(g) => g.id,
        Node::Split { children, .. } => first_group(&children[0]),
    }
}

fn find_group_mut<'a>(node: &'a mut Node, pred: &dyn Fn(&Group) -> bool) -> Option<&'a mut Group> {
    match node {
        Node::Group(g) => {
            if pred(g) {
                Some(g)
            } else {
                None
            }
        }
        Node::Split { children, .. } => {
            for c in children.iter_mut() {
                if let Some(g) = find_group_mut(c, pred) {
                    return Some(g);
                }
            }
            None
        }
    }
}

fn collect_slots(node: &Node, out: &mut Vec<SlotId>) {
    match node {
        Node::Group(g) => out.extend(g.slots.iter().copied()),
        Node::Split { children, .. } => children.iter().for_each(|c| collect_slots(c, out)),
    }
}

/// Retourne (trouvé, noeud devenu vide).
fn remove_in(node: &mut Node, slot: SlotId) -> (bool, bool) {
    match node {
        Node::Group(g) => match g.slots.iter().position(|&s| s == slot) {
            None => (false, false),
            Some(idx) => {
                g.slots.remove(idx);
                if g.slots.is_empty() {
                    return (true, true);
                }
                if idx < g.active {
                    g.active -= 1;
                }
                g.active = g.active.min(g.slots.len() - 1);
                (true, false)
            }
        },
        Node::Split { children, ratios, .. } => {
            for i in 0..children.len() {
                let (found, empty) = remove_in(&mut children[i], slot);
                if !found {
                    continue;
                }
                if empty {
                    children.remove(i);
                    ratios.remove(i);
                    let sum: f32 = ratios.iter().sum();
                    let n = ratios.len() as f32;
                    for r in ratios.iter_mut() {
                        *r = if sum > 1e-6 { *r / sum } else { 1.0 / n };
                    }
                    if children.len() == 1 {
                        let only = children.pop().unwrap();
                        *node = only;
                    }
                }
                return (true, false);
            }
            (false, false)
        }
    }
}

fn floor_px(v: f64) -> i32 {
    // tolérance pour le bruit f32 (0.08f32 * 1000 = 79.9999...)
    (v + 1e-3).floor() as i32
}

/// Tailles des enfants le long de l'axe pour `total` pixels.
fn child_sizes(total: i32, ratios: &[f32], m: &Metrics) -> Vec<i32> {
    let n = ratios.len();
    let avail = (total - m.splitter * (n as i32 - 1)).max(0);
    let mut sizes = Vec::with_capacity(n);
    let mut used = 0;
    for (i, &r) in ratios.iter().enumerate() {
        let s = if i + 1 == n { avail - used } else { floor_px(avail as f64 * r as f64) };
        used += s;
        sizes.push(s);
    }
    // min_pane : on prend sur le plus grand voisin sans passer sous min_pane.
    for i in 0..n {
        if sizes[i] >= m.min_pane {
            continue;
        }
        let need = m.min_pane - sizes[i];
        let donor = (0..n).filter(|&j| j != i).max_by_key(|&j| sizes[j]);
        if let Some(j) = donor {
            let give = need.min((sizes[j] - m.min_pane).max(0));
            sizes[j] -= give;
            sizes[i] += give;
        }
    }
    sizes.iter_mut().for_each(|s| *s = (*s).max(0));
    sizes
}

fn child_rects(rect: Rect, orientation: Orientation, ratios: &[f32], m: &Metrics) -> Vec<Rect> {
    let horiz = orientation == Orientation::Horizontal;
    let total = if horiz { rect.w } else { rect.h };
    let sizes = child_sizes(total, ratios, m);
    let mut pos = if horiz { rect.x } else { rect.y };
    sizes
        .into_iter()
        .map(|s| {
            let r = if horiz {
                Rect::new(pos, rect.y, s, rect.h.max(0))
            } else {
                Rect::new(rect.x, pos, rect.w.max(0), s)
            };
            pos += s + m.splitter;
            r
        })
        .collect()
}

fn compute_node(node: &Node, rect: Rect, m: &Metrics, path: &mut Vec<usize>, out: &mut Computed) {
    match node {
        Node::Group(g) => {
            let w = rect.w.max(0);
            let h = rect.h.max(0);
            let strip_h = m.tab_strip_h.min(h);
            out.groups.push(GroupGeom {
                id: g.id,
                strip: Rect::new(rect.x, rect.y, w, strip_h),
                content: Rect::new(rect.x, rect.y + strip_h, w, (h - m.tab_strip_h).max(0)),
                slots: g.slots.clone(),
                active: g.active,
            });
        }
        Node::Split { orientation, children, ratios } => {
            let rects = child_rects(rect, *orientation, ratios, m);
            for (i, (c, r)) in children.iter().zip(rects.iter()).enumerate() {
                if i + 1 < children.len() {
                    let sp = if *orientation == Orientation::Horizontal {
                        Rect::new(r.x + r.w, rect.y, m.splitter, rect.h.max(0))
                    } else {
                        Rect::new(rect.x, r.y + r.h, rect.w.max(0), m.splitter)
                    };
                    out.splitters.push(SplitterGeom {
                        id: SplitterId { path: path.clone(), index: i },
                        rect: sp,
                        orientation: *orientation,
                    });
                }
                path.push(i);
                compute_node(c, *r, m, path, out);
                path.pop();
            }
        }
    }
}

impl Layout {
    pub fn new() -> Self {
        Layout { root: None, next_group: 1 }
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    fn new_group(&mut self, slot: SlotId) -> Node {
        let id = self.next_group.max(1);
        self.next_group = id + 1;
        Node::Group(Group { id, slots: vec![slot], active: 0 })
    }

    pub fn dock(&mut self, slot: SlotId, target: DropTarget) {
        if self.group_of(slot).is_some() {
            self.remove(slot);
        }
        let Some(root) = self.root.as_ref() else {
            let g = self.new_group(slot);
            self.root = Some(g);
            return;
        };
        // Root (ou groupe cible disparu) => premier groupe.
        let target = match target {
            DropTarget::Root => DropTarget::Group { group: first_group(root), side: None },
            DropTarget::Group { group, side } => {
                if find_path(root, group, &mut Vec::new()) {
                    target
                } else {
                    DropTarget::Group { group: first_group(root), side }
                }
            }
            t => t,
        };
        match target {
            DropTarget::Root => unreachable!(),
            DropTarget::Group { group, side: None } => {
                if let Some(g) = find_group_mut(self.root.as_mut().unwrap(), &|g| g.id == group) {
                    g.slots.push(slot);
                    g.active = g.slots.len() - 1;
                }
            }
            DropTarget::Group { group, side: Some(side) } => self.dock_beside(slot, group, side),
            DropTarget::FrameEdge(side) => self.dock_edge(slot, side),
        }
    }

    fn dock_beside(&mut self, slot: SlotId, group: GroupId, side: Side) {
        let new = self.new_group(slot);
        let orientation = side.orientation();
        let mut path = Vec::new();
        find_path(self.root.as_ref().unwrap(), group, &mut path);
        let root = self.root.as_mut().unwrap();
        if let Some((&idx, parent_path)) = path.split_last() {
            if let Node::Split { orientation: o, children, ratios } = node_at_mut(root, parent_path) {
                if *o == orientation {
                    let half = ratios[idx] / 2.0;
                    ratios[idx] = half;
                    let at = if side.is_first() { idx } else { idx + 1 };
                    ratios.insert(at, half);
                    children.insert(at, new);
                    return;
                }
            }
        }
        let target = node_at_mut(root, &path);
        let old = std::mem::replace(target, Node::Group(Group { id: 0, slots: vec![], active: 0 }));
        let children = if side.is_first() { vec![new, old] } else { vec![old, new] };
        *target = Node::Split { orientation, children, ratios: vec![0.5, 0.5] };
    }

    fn dock_edge(&mut self, slot: SlotId, side: Side) {
        let new = self.new_group(slot);
        let orientation = side.orientation();
        let root = self.root.as_mut().unwrap();
        if let Node::Split { orientation: o, children, ratios } = root {
            if *o == orientation {
                ratios.iter_mut().for_each(|r| *r *= 0.75);
                if side.is_first() {
                    children.insert(0, new);
                    ratios.insert(0, 0.25);
                } else {
                    children.push(new);
                    ratios.push(0.25);
                }
                return;
            }
        }
        let old = self.root.take().unwrap();
        let (children, ratios) = if side.is_first() {
            (vec![new, old], vec![0.25, 0.75])
        } else {
            (vec![old, new], vec![0.75, 0.25])
        };
        self.root = Some(Node::Split { orientation, children, ratios });
    }

    pub fn remove(&mut self, slot: SlotId) -> bool {
        let Some(root) = self.root.as_mut() else { return false };
        let (found, empty) = remove_in(root, slot);
        if empty {
            self.root = None;
        }
        found
    }

    pub fn activate(&mut self, slot: SlotId) {
        if let Some(root) = self.root.as_mut() {
            if let Some(g) = find_group_mut(root, &|g| g.slots.contains(&slot)) {
                g.active = g.slots.iter().position(|&s| s == slot).unwrap();
            }
        }
    }

    pub fn group_of(&self, slot: SlotId) -> Option<GroupId> {
        fn go(n: &Node, slot: SlotId) -> Option<GroupId> {
            match n {
                Node::Group(g) => g.slots.contains(&slot).then_some(g.id),
                Node::Split { children, .. } => children.iter().find_map(|c| go(c, slot)),
            }
        }
        self.root.as_ref().and_then(|r| go(r, slot))
    }

    pub fn slots(&self) -> Vec<SlotId> {
        let mut v = Vec::new();
        if let Some(r) = &self.root {
            collect_slots(r, &mut v);
        }
        v
    }

    pub fn compute(&self, client: Rect, m: &Metrics) -> Computed {
        let mut out = Computed { groups: Vec::new(), splitters: Vec::new() };
        if let Some(root) = &self.root {
            compute_node(root, client, m, &mut Vec::new(), &mut out);
        }
        out
    }

    pub fn drag_splitter(&mut self, id: &SplitterId, pos_px: i32, client: Rect, m: &Metrics) {
        let Some(mut node) = self.root.as_mut() else { return };
        let mut rect = client;
        for &i in &id.path {
            match node {
                Node::Split { orientation, children, ratios } => {
                    rect = child_rects(rect, *orientation, ratios, m)[i];
                    node = &mut children[i];
                }
                Node::Group(_) => return,
            }
        }
        let Node::Split { orientation, children, ratios } = node else { return };
        let i = id.index;
        if i + 1 >= children.len() {
            return;
        }
        let horiz = *orientation == Orientation::Horizontal;
        let total = if horiz { rect.w } else { rect.h };
        let origin = if horiz { rect.x } else { rect.y };
        let n = children.len() as i32;
        let avail = (total - m.splitter * (n - 1)).max(0);
        let sizes = child_sizes(total, ratios, m);
        let pair = sizes[i] + sizes[i + 1];
        if avail == 0 || pair == 0 {
            return;
        }
        let start = origin + sizes[..i].iter().sum::<i32>() + m.splitter * i as i32;
        let left = if pair < 2 * m.min_pane {
            pair / 2
        } else {
            (pos_px - start).clamp(m.min_pane, pair - m.min_pane)
        };
        let share = ratios[i] + ratios[i + 1];
        ratios[i] = share * left as f32 / pair as f32;
        ratios[i + 1] = share - ratios[i];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Metrics = Metrics { tab_strip_h: 30, splitter: 6, min_pane: 80 };

    fn g(l: &Layout, slot: SlotId) -> GroupId {
        l.group_of(slot).unwrap()
    }

    #[test]
    fn dock_into_empty_layout_creates_single_group() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        let c = l.compute(Rect::new(0, 0, 1000, 800), &M);
        assert_eq!(c.groups.len(), 1);
        assert_eq!(c.groups[0].strip, Rect::new(0, 0, 1000, 30));
        assert_eq!(c.groups[0].content, Rect::new(0, 30, 1000, 770));
        assert_eq!((c.groups[0].slots.clone(), c.groups[0].active), (vec![1], 0));
    }

    #[test]
    fn dock_group_right_splits_in_half() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Right) });
        let c = l.compute(Rect::new(0, 0, 1006, 800), &M);
        assert_eq!(c.groups[0].content, Rect::new(0, 30, 500, 770));
        assert_eq!(c.groups[1].content, Rect::new(506, 30, 500, 770));
        assert_eq!(c.splitters.len(), 1);
        assert_eq!(c.splitters[0].rect, Rect::new(500, 0, 6, 800));
    }

    #[test]
    fn dock_center_adds_tab_and_activates() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: None });
        let c = l.compute(Rect::new(0, 0, 1000, 800), &M);
        assert_eq!(c.groups.len(), 1);
        assert_eq!(c.groups[0].slots, vec![1, 2]);
        assert_eq!(c.groups[0].active, 1);
    }

    #[test]
    fn frame_edge_left_takes_quarter() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::FrameEdge(Side::Left));
        let c = l.compute(Rect::new(0, 0, 1006, 800), &M);
        let g2 = c.groups.iter().find(|x| x.slots == vec![2]).unwrap();
        let g1 = c.groups.iter().find(|x| x.slots == vec![1]).unwrap();
        assert_eq!((g2.content.x, g2.content.w), (0, 250));
        assert_eq!((g1.content.x, g1.content.w), (256, 750));
    }

    #[test]
    fn same_orientation_insert_stays_flat() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Right) });
        l.dock(3, DropTarget::Group { group: g(&l, 2), side: Some(Side::Right) });
        let c = l.compute(Rect::new(0, 0, 1012, 800), &M);
        assert_eq!(c.groups.len(), 3);
        let widths: Vec<i32> = c.groups.iter().map(|x| x.content.w).collect();
        assert_eq!(widths, vec![500, 250, 250]);
        assert_eq!(c.splitters.len(), 2);
    }

    #[test]
    fn removing_last_slot_of_group_collapses_split() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Right) });
        assert!(l.remove(2));
        let c = l.compute(Rect::new(0, 0, 1000, 800), &M);
        assert_eq!(c.groups.len(), 1);
        assert_eq!(c.groups[0].content.w, 1000);
        assert_eq!(c.splitters.len(), 0);
    }

    #[test]
    fn remove_last_slot_empties_layout() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        assert!(l.remove(1));
        assert!(l.is_empty());
        assert!(l.compute(Rect::new(0, 0, 1000, 800), &M).groups.is_empty());
    }

    #[test]
    fn redocking_existing_slot_moves_it() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: None });
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Bottom) });
        let mut s = l.slots();
        s.sort();
        assert_eq!(s, vec![1, 2]);
        assert_eq!(l.compute(Rect::new(0, 0, 1000, 800), &M).groups.len(), 2);
    }

    #[test]
    fn splitter_drag_respects_min_pane() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Right) });
        let client = Rect::new(0, 0, 1006, 800);
        let id = l.compute(client, &M).splitters[0].id.clone();
        l.drag_splitter(&id, 10, client, &M);
        assert_eq!(l.compute(client, &M).groups[0].content.w, 80);
    }

    #[test]
    fn tiny_client_never_yields_negative_sizes() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Right) });
        l.dock(3, DropTarget::Group { group: g(&l, 2), side: Some(Side::Bottom) });
        let c = l.compute(Rect::new(0, 0, 50, 20), &M);
        assert_eq!(c.groups.len(), 3);
        for x in &c.groups {
            assert!(x.strip.w >= 0 && x.strip.h >= 0 && x.content.w >= 0 && x.content.h >= 0);
        }
        for s in &c.splitters {
            assert!(s.rect.w >= 0 && s.rect.h >= 0);
        }
    }
}
