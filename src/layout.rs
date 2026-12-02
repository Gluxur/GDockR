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
    /// Épaisseur d'une bande auto-hide (24 DIP × scale).
    pub band: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitterId {
    pub path: Vec<usize>,
    pub index: usize,
}

#[derive(Clone, Debug, Default)]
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
pub struct BandGeom {
    pub side: Side,
    pub rect: Rect,
    pub groups: Vec<(GroupId, Vec<SlotId>)>,
}

#[derive(Clone, Debug)]
pub struct PanelGeom {
    pub side: Side,
    /// strip + content + slots + active du groupe auto-hide ouvert.
    pub group: GroupGeom,
    /// Bord intérieur (épaisseur `m.splitter`), à l'extérieur du panneau, dans `inner`.
    pub grip: Rect,
}

#[derive(Clone, Debug, Default)]
pub struct Computed {
    pub groups: Vec<GroupGeom>,
    pub splitters: Vec<SplitterGeom>,
    pub bands: Vec<BandGeom>,
    pub panel: Option<PanelGeom>,
    /// Client moins les bandes auto-hide ; zone de l'arbre.
    pub inner: Rect,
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

/// Groupe réduit en bande sur un bord du cadre.
#[derive(Clone, Debug)]
struct AutoHide {
    side: Side,
    group: Group,
    /// Où le remettre au pin : (groupe voisin, côté de ce voisin).
    anchor: Option<(GroupId, Side)>,
    /// Épaisseur du panneau / axe de `inner`.
    ratio: f32,
}

#[derive(Default)]
pub struct Layout {
    root: Option<Node>,
    next_group: GroupId,
    autohide: Vec<AutoHide>,
    /// Groupe auto-hide dont le panneau est ouvert.
    panel: Option<GroupId>,
}

/// Bord du cadre le plus proche du centre de `r` (distances normalisées par axe ;
/// égalité : Left, Right, Top, Bottom).
pub fn nearest_side(r: Rect, client: Rect) -> Side {
    let c = r.center();
    let w = client.w.max(1) as f64;
    let h = client.h.max(1) as f64;
    let cands = [
        (Side::Left, (c.x - client.x) as f64 / w),
        (Side::Right, (client.x + client.w - c.x) as f64 / w),
        (Side::Top, (c.y - client.y) as f64 / h),
        (Side::Bottom, (client.y + client.h - c.y) as f64 / h),
    ];
    let mut best = cands[0];
    for c in &cands[1..] {
        if c.1 < best.1 {
            best = *c;
        }
    }
    best.0
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.w).min(b.x + b.w);
    let y1 = (a.y + a.h).min(b.y + b.h);
    Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

/// Épaisseur du panneau (px) pour un ratio donné sur un axe de `axis` px.
fn panel_thickness(ratio: f64, axis: i32, m: &Metrics) -> i32 {
    let max80 = (0.8 * axis as f64).round() as i32;
    let t = ((ratio * axis as f64).round() as i32).max(m.min_pane).min(max80);
    t.max(0).min(axis.max(0))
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
        Layout { root: None, next_group: 1, autohide: Vec::new(), panel: None }
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none() && self.autohide.is_empty()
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
        if let Some((&idx, parent_path)) = path.split_last()
            && let Node::Split { orientation: o, children, ratios } = node_at_mut(root, parent_path)
            && *o == orientation
        {
            let half = ratios[idx] / 2.0;
            ratios[idx] = half;
            let at = if side.is_first() { idx } else { idx + 1 };
            ratios.insert(at, half);
            children.insert(at, new);
            return;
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
        if let Node::Split { orientation: o, children, ratios } = root
            && *o == orientation
        {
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
        let old = self.root.take().unwrap();
        let (children, ratios) = if side.is_first() {
            (vec![new, old], vec![0.25, 0.75])
        } else {
            (vec![old, new], vec![0.75, 0.25])
        };
        self.root = Some(Node::Split { orientation, children, ratios });
    }

    pub fn remove(&mut self, slot: SlotId) -> bool {
        if let Some(root) = self.root.as_mut() {
            let (found, empty) = remove_in(root, slot);
            if empty {
                self.root = None;
            }
            if found {
                return true;
            }
        }
        let Some(i) = self.autohide.iter().position(|a| a.group.slots.contains(&slot)) else {
            return false;
        };
        let a = &mut self.autohide[i];
        let idx = a.group.slots.iter().position(|&s| s == slot).unwrap();
        a.group.slots.remove(idx);
        if a.group.slots.is_empty() {
            let gid = a.group.id;
            self.autohide.remove(i);
            if self.panel == Some(gid) {
                self.panel = None;
            }
        } else {
            if idx < a.group.active {
                a.group.active -= 1;
            }
            a.group.active = a.group.active.min(a.group.slots.len() - 1);
        }
        true
    }

    pub fn activate(&mut self, slot: SlotId) {
        if let Some(root) = self.root.as_mut()
            && let Some(g) = find_group_mut(root, &|g| g.slots.contains(&slot))
        {
            g.active = g.slots.iter().position(|&s| s == slot).unwrap();
            return;
        }
        if let Some(a) = self.autohide.iter_mut().find(|a| a.group.slots.contains(&slot)) {
            a.group.active = a.group.slots.iter().position(|&s| s == slot).unwrap();
        }
    }

    pub fn group_of(&self, slot: SlotId) -> Option<GroupId> {
        fn go(n: &Node, slot: SlotId) -> Option<GroupId> {
            match n {
                Node::Group(g) => g.slots.contains(&slot).then_some(g.id),
                Node::Split { children, .. } => children.iter().find_map(|c| go(c, slot)),
            }
        }
        self.root
            .as_ref()
            .and_then(|r| go(r, slot))
            .or_else(|| self.autohide.iter().find(|a| a.group.slots.contains(&slot)).map(|a| a.group.id))
    }

    pub fn slots(&self) -> Vec<SlotId> {
        let mut v = Vec::new();
        if let Some(r) = &self.root {
            collect_slots(r, &mut v);
        }
        for a in &self.autohide {
            v.extend(a.group.slots.iter().copied());
        }
        v
    }

    pub fn is_autohidden(&self, slot: SlotId) -> bool {
        self.autohide.iter().any(|a| a.group.slots.contains(&slot))
    }

    /// (bandes, inner) pour un client donné.
    fn regions(&self, client: Rect, m: &Metrics) -> (Vec<BandGeom>, Rect) {
        let has = |s: Side| self.autohide.iter().any(|a| a.side == s);
        let top = if has(Side::Top) { m.band.min(client.h.max(0)) } else { 0 };
        let bottom = if has(Side::Bottom) { m.band.min((client.h - top).max(0)) } else { 0 };
        let left = if has(Side::Left) { m.band.min(client.w.max(0)) } else { 0 };
        let right = if has(Side::Right) { m.band.min((client.w - left).max(0)) } else { 0 };
        let mid_y = client.y + top;
        let mid_h = (client.h - top - bottom).max(0);
        let rect_of = |s: Side| match s {
            Side::Top => Rect::new(client.x, client.y, client.w.max(0), top),
            Side::Bottom => Rect::new(client.x, client.y + client.h - bottom, client.w.max(0), bottom),
            Side::Left => Rect::new(client.x, mid_y, left, mid_h),
            Side::Right => Rect::new(client.x + client.w - right, mid_y, right, mid_h),
        };
        let mut bands = Vec::new();
        for side in [Side::Top, Side::Bottom, Side::Left, Side::Right] {
            if !has(side) {
                continue;
            }
            let groups = self
                .autohide
                .iter()
                .filter(|a| a.side == side)
                .map(|a| (a.group.id, a.group.slots.clone()))
                .collect();
            bands.push(BandGeom { side, rect: rect_of(side), groups });
        }
        let inner = Rect::new(client.x + left, client.y + top, (client.w - left - right).max(0), mid_h);
        (bands, inner)
    }

    pub fn compute(&self, client: Rect, m: &Metrics) -> Computed {
        let (bands, inner) = self.regions(client, m);
        let mut out = Computed { bands, inner, ..Default::default() };
        if let Some(root) = &self.root {
            compute_node(root, inner, m, &mut Vec::new(), &mut out);
        }
        if let Some(gid) = self.panel
            && let Some(a) = self.autohide.iter().find(|a| a.group.id == gid)
        {
            let horiz = matches!(a.side, Side::Left | Side::Right);
            let axis = if horiz { inner.w } else { inner.h };
            let t = panel_thickness(a.ratio as f64, axis, m);
            let r = match a.side {
                Side::Left => Rect::new(inner.x, inner.y, t, inner.h),
                Side::Right => Rect::new(inner.x + inner.w - t, inner.y, t, inner.h),
                Side::Top => Rect::new(inner.x, inner.y, inner.w, t),
                Side::Bottom => Rect::new(inner.x, inner.y + inner.h - t, inner.w, t),
            };
            let grip = match a.side {
                Side::Left => Rect::new(r.x + r.w, r.y, m.splitter, r.h),
                Side::Right => Rect::new(r.x - m.splitter, r.y, m.splitter, r.h),
                Side::Top => Rect::new(r.x, r.y + r.h, r.w, m.splitter),
                Side::Bottom => Rect::new(r.x, r.y - m.splitter, r.w, m.splitter),
            };
            let strip_h = m.tab_strip_h.min(r.h);
            out.panel = Some(PanelGeom {
                side: a.side,
                group: GroupGeom {
                    id: a.group.id,
                    strip: Rect::new(r.x, r.y, r.w, strip_h),
                    content: Rect::new(r.x, r.y + strip_h, r.w, (r.h - strip_h).max(0)),
                    slots: a.group.slots.clone(),
                    active: a.group.active,
                },
                grip: intersect(grip, inner),
            });
        }
        out
    }

    /// Réduit le groupe en bande sur le bord le plus proche. `None` si le groupe n'est pas dans l'arbre.
    pub fn unpin(&mut self, group: GroupId, client: Rect, m: &Metrics) -> Option<Side> {
        let c = self.compute(client, m);
        let geom = c.groups.iter().find(|g| g.id == group)?;
        let rect = Rect::new(geom.strip.x, geom.strip.y, geom.strip.w, geom.strip.h + geom.content.h);
        let side = nearest_side(rect, client);
        let ratio = match side {
            Side::Left | Side::Right => geom.content.w as f64 / c.inner.w.max(1) as f64,
            Side::Top | Side::Bottom => (geom.strip.h + geom.content.h) as f64 / c.inner.h.max(1) as f64,
        } as f32;
        let slots = geom.slots.clone();
        let active = geom.active;

        let root = self.root.as_ref()?;
        let mut path = Vec::new();
        if !find_path(root, group, &mut path) {
            return None;
        }
        let anchor = path.split_last().and_then(|(&idx, parent)| {
            let mut n = root;
            for &i in parent {
                if let Node::Split { children, .. } = n {
                    n = &children[i];
                }
            }
            let Node::Split { orientation, children, .. } = n else { return None };
            let horiz = *orientation == Orientation::Horizontal;
            if idx + 1 < children.len() {
                Some((first_group(&children[idx + 1]), if horiz { Side::Left } else { Side::Top }))
            } else if idx > 0 {
                Some((first_group(&children[idx - 1]), if horiz { Side::Right } else { Side::Bottom }))
            } else {
                None
            }
        });

        for &s in &slots {
            let root = self.root.as_mut()?;
            let (_, empty) = remove_in(root, s);
            if empty {
                self.root = None;
            }
        }
        self.autohide.push(AutoHide { side, group: Group { id: group, slots, active }, anchor, ratio });
        Some(side)
    }

    /// Remet un groupe auto-hide dans l'arbre (même `GroupId`). Ferme le panneau s'il était ouvert.
    pub fn pin(&mut self, group: GroupId) -> bool {
        let Some(i) = self.autohide.iter().position(|a| a.group.id == group) else {
            return false;
        };
        let a = self.autohide.remove(i);
        if self.panel == Some(group) {
            self.panel = None;
        }
        let first = a.group.slots[0];
        let target = match a.anchor {
            Some((anchor, side))
                if self.root.as_ref().is_some_and(|r| find_path(r, anchor, &mut Vec::new())) =>
            {
                DropTarget::Group { group: anchor, side: Some(side) }
            }
            _ if self.root.is_some() => DropTarget::FrameEdge(a.side),
            _ => DropTarget::Root,
        };
        self.dock(first, target);
        // Le groupe créé par `dock` reprend l'identifiant d'origine.
        if let Some(g) = find_group_mut(self.root.as_mut().unwrap(), &|g| g.slots.contains(&first)) {
            g.id = group;
        }
        for &s in &a.group.slots[1..] {
            self.dock(s, DropTarget::Group { group, side: None });
        }
        if let Some(g) = find_group_mut(self.root.as_mut().unwrap(), &|g| g.id == group) {
            g.active = a.group.active.min(g.slots.len() - 1);
        }
        true
    }

    pub fn open_panel(&mut self, slot: SlotId) -> bool {
        let Some(a) = self.autohide.iter_mut().find(|a| a.group.slots.contains(&slot)) else {
            return false;
        };
        a.group.active = a.group.slots.iter().position(|&s| s == slot).unwrap();
        self.panel = Some(a.group.id);
        true
    }

    pub fn close_panel(&mut self) {
        self.panel = None;
    }

    pub fn open_panel_slot(&self) -> Option<SlotId> {
        let gid = self.panel?;
        let a = self.autohide.iter().find(|a| a.group.id == gid)?;
        a.group.slots.get(a.group.active).copied()
    }

    pub fn set_panel_extent(&mut self, pos_px: i32, client: Rect, m: &Metrics) {
        let Some(gid) = self.panel else { return };
        let (_, inner) = self.regions(client, m);
        let Some(a) = self.autohide.iter_mut().find(|a| a.group.id == gid) else { return };
        let (dist, axis) = match a.side {
            Side::Left => (pos_px - inner.x, inner.w),
            Side::Right => (inner.x + inner.w - pos_px, inner.w),
            Side::Top => (pos_px - inner.y, inner.h),
            Side::Bottom => (inner.y + inner.h - pos_px, inner.h),
        };
        if axis <= 0 {
            return;
        }
        let t = panel_thickness(dist as f64 / axis as f64, axis, m);
        a.ratio = (t as f64 / axis as f64) as f32;
    }

    pub fn drag_splitter(&mut self, id: &SplitterId, pos_px: i32, client: Rect, m: &Metrics) {
        // L'arbre vit dans `inner` (client moins les bandes auto-hide).
        let mut rect = self.regions(client, m).1;
        let Some(mut node) = self.root.as_mut() else { return };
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

    const M: Metrics = Metrics { tab_strip_h: 30, splitter: 6, min_pane: 80, band: 24 };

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

    fn two_groups() -> (Layout, Rect) {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Right) });
        (l, Rect::new(0, 0, 1006, 800))
    }

    #[test]
    fn nearest_side_picks_closest_edge_with_tie_order() {
        let c = Rect::new(0, 0, 1000, 800);
        assert_eq!(nearest_side(Rect::new(0, 0, 200, 800), c), Side::Left);
        assert_eq!(nearest_side(Rect::new(800, 0, 200, 800), c), Side::Right);
        assert_eq!(nearest_side(Rect::new(0, 0, 1000, 100), c), Side::Top);
        assert_eq!(nearest_side(Rect::new(0, 700, 1000, 100), c), Side::Bottom);
        assert_eq!(nearest_side(Rect::new(0, 0, 1000, 800), c), Side::Left);
    }

    #[test]
    fn unpin_left_group_reserves_left_band() {
        let (mut l, client) = two_groups();
        let g1 = g(&l, 1);
        assert_eq!(l.unpin(g1, client, &M), Some(Side::Left));
        let c = l.compute(client, &M);
        assert_eq!(c.bands.len(), 1);
        assert_eq!(c.bands[0].side, Side::Left);
        assert_eq!(c.bands[0].rect, Rect::new(0, 0, 24, 800));
        assert_eq!(c.inner, Rect::new(24, 0, 982, 800));
        assert_eq!(c.groups.len(), 1);
        assert_eq!((c.groups[0].content.x, c.groups[0].content.w), (24, 982));
    }

    #[test]
    fn open_panel_uses_saved_ratio() {
        let (mut l, client) = two_groups();
        let g1 = g(&l, 1);
        l.unpin(g1, client, &M);
        assert!(l.open_panel(1));
        let p = l.compute(client, &M).panel.unwrap();
        assert_eq!(p.side, Side::Left);
        assert_eq!(p.group.strip, Rect::new(24, 0, 488, 30));
        assert_eq!(p.grip, Rect::new(512, 0, 6, 800));
        assert_eq!(l.open_panel_slot(), Some(1));
    }

    #[test]
    fn pin_restores_next_to_anchor() {
        let (mut l, client) = two_groups();
        let g1 = g(&l, 1);
        l.unpin(g1, client, &M);
        l.open_panel(1);
        assert!(l.pin(g1));
        let c = l.compute(client, &M);
        assert_eq!(c.groups.len(), 2);
        assert!(c.bands.is_empty());
        assert!(c.panel.is_none());
        let a = c.groups.iter().find(|x| x.id == g1).unwrap();
        let b = c.groups.iter().find(|x| x.slots == vec![2]).unwrap();
        assert!(a.content.x < b.content.x);
    }

    #[test]
    fn pin_without_anchor_uses_frame_edge() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Bottom) });
        let client = Rect::new(0, 0, 1000, 806);
        let g1 = g(&l, 1);
        l.unpin(g1, client, &M);
        l.remove(2);
        assert!(l.pin(g1));
        let c = l.compute(client, &M);
        assert_eq!(c.groups.len(), 1);
        assert!(c.bands.is_empty());
    }

    fn stacked() -> (Layout, Rect) {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Bottom) });
        (l, Rect::new(0, 0, 1000, 806))
    }

    #[test]
    fn unpin_right_group_reserves_right_band() {
        let (mut l, client) = two_groups();
        let g2 = g(&l, 2);
        assert_eq!(l.unpin(g2, client, &M), Some(Side::Right));
        let c = l.compute(client, &M);
        assert_eq!(c.bands[0].side, Side::Right);
        assert_eq!(c.bands[0].rect, Rect::new(982, 0, 24, 800));
        assert_eq!(c.inner, Rect::new(0, 0, 982, 800));
    }

    #[test]
    fn unpin_top_group_reserves_top_band() {
        let (mut l, client) = stacked();
        let g1 = g(&l, 1);
        assert_eq!(l.unpin(g1, client, &M), Some(Side::Top));
        let c = l.compute(client, &M);
        assert_eq!(c.bands[0].side, Side::Top);
        assert_eq!(c.bands[0].rect, Rect::new(0, 0, 1000, 24));
        assert_eq!(c.inner, Rect::new(0, 24, 1000, 782));
    }

    #[test]
    fn unpin_bottom_group_reserves_bottom_band() {
        let (mut l, client) = stacked();
        let g2 = g(&l, 2);
        assert_eq!(l.unpin(g2, client, &M), Some(Side::Bottom));
        let c = l.compute(client, &M);
        assert_eq!(c.bands[0].side, Side::Bottom);
        assert_eq!(c.bands[0].rect, Rect::new(0, 782, 1000, 24));
        assert_eq!(c.inner, Rect::new(0, 0, 1000, 782));
    }

    #[test]
    fn pin_with_anchor_gone_but_tree_nonempty_uses_frame_edge_side() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Right) });
        l.dock(3, DropTarget::Group { group: g(&l, 2), side: Some(Side::Right) });
        let client = Rect::new(0, 0, 1012, 800);
        let g1 = g(&l, 1);
        assert_eq!(l.unpin(g1, client, &M), Some(Side::Left));
        l.remove(2);
        assert!(l.pin(g1));
        let c = l.compute(client, &M);
        assert_eq!(c.groups.len(), 2);
        let a = c.groups.iter().find(|x| x.id == g1).unwrap();
        let b = c.groups.iter().find(|x| x.slots == vec![3]).unwrap();
        assert!(a.content.x < b.content.x);
        assert!(a.content.w < b.content.w, "quart du cadre a gauche");
    }

    #[test]
    fn group_id_slots_and_active_preserved_across_unpin_pin() {
        let (mut l, client) = two_groups();
        l.dock(3, DropTarget::Group { group: g(&l, 1), side: None });
        let g1 = g(&l, 1);
        l.activate(1);
        l.unpin(g1, client, &M);
        assert!(l.pin(g1));
        let c = l.compute(client, &M);
        let a = c.groups.iter().find(|x| x.id == g1).expect("meme GroupId");
        assert_eq!(a.slots, vec![1, 3]);
        assert_eq!(a.active, 0);
        assert_eq!(g(&l, 3), g1);
    }

    #[test]
    fn unpin_last_group_keeps_band_and_root_dock_works() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        let client = Rect::new(0, 0, 1000, 800);
        let g1 = g(&l, 1);
        assert!(l.unpin(g1, client, &M).is_some());
        assert!(!l.is_empty());
        l.dock(5, DropTarget::Root);
        let c = l.compute(client, &M);
        assert_eq!(c.groups.len(), 1);
        assert_eq!(c.bands.len(), 1);
        assert!(!l.is_empty());
    }

    #[test]
    fn removing_last_autohide_slot_drops_band() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: None });
        let client = Rect::new(0, 0, 1000, 800);
        let g1 = g(&l, 1);
        l.unpin(g1, client, &M);
        l.open_panel(2);
        assert!(l.remove(1));
        assert!(l.remove(2));
        let c = l.compute(client, &M);
        assert!(c.bands.is_empty());
        assert!(c.panel.is_none());
        assert!(l.is_empty());
    }

    #[test]
    fn open_panel_in_tiny_client_never_negative() {
        let (mut l, client) = two_groups();
        let g1 = g(&l, 1);
        l.unpin(g1, client, &M);
        l.open_panel(1);
        let c = l.compute(Rect::new(0, 0, 50, 20), &M);
        let p = c.panel.unwrap();
        let mut rs = vec![c.inner, p.grip, p.group.strip, p.group.content];
        rs.extend(c.bands.iter().map(|b| b.rect));
        rs.extend(c.groups.iter().flat_map(|g| [g.strip, g.content]));
        for r in rs {
            assert!(r.w >= 0 && r.h >= 0, "{r:?}");
        }
    }

    #[test]
    fn set_panel_extent_clamps_to_80_percent() {
        let (mut l, client) = two_groups();
        let g1 = g(&l, 1);
        l.unpin(g1, client, &M);
        l.open_panel(1);
        l.set_panel_extent(1006, client, &M);
        let p = l.compute(client, &M).panel.unwrap();
        assert_eq!(p.group.strip.w, (0.8f64 * 982.0).round() as i32);
        l.set_panel_extent(0, client, &M);
        assert_eq!(l.compute(client, &M).panel.unwrap().group.strip.w, 80);
    }

    #[test]
    fn drag_splitter_uses_inner_region_with_left_band() {
        let mut l = Layout::new();
        l.dock(1, DropTarget::Root);
        l.dock(2, DropTarget::Group { group: g(&l, 1), side: Some(Side::Right) });
        l.dock(3, DropTarget::Group { group: g(&l, 2), side: Some(Side::Right) });
        let client = Rect::new(0, 0, 1012, 800);
        let g1 = g(&l, 1);
        assert_eq!(l.unpin(g1, client, &M), Some(Side::Left));
        let c = l.compute(client, &M);
        assert_eq!(c.groups.len(), 2);
        let id = c.splitters[0].id.clone();
        l.drag_splitter(&id, 500, client, &M);
        let c = l.compute(client, &M);
        let left = c.groups.iter().find(|x| x.slots == vec![2]).unwrap();
        assert_eq!(left.content.x + left.content.w, 500);
        match l.root.as_ref().unwrap() {
            Node::Split { ratios, .. } => assert!((ratios.iter().sum::<f32>() - 1.0).abs() < 1e-4),
            _ => panic!("split attendu"),
        }
    }

    #[test]
    fn group_of_and_slots_cover_autohidden() {
        let (mut l, client) = two_groups();
        let g1 = g(&l, 1);
        l.unpin(g1, client, &M);
        assert_eq!(l.group_of(1), Some(g1));
        assert!(l.slots().contains(&1));
        assert!(l.is_autohidden(1));
        assert!(!l.is_autohidden(2));
    }
}
