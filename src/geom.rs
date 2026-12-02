#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }

    /// Bords droit et bas exclus.
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.x + self.w && p.y >= self.y && p.y < self.y + self.h
    }

    pub fn center(&self) -> Point {
        Point { x: self.x + self.w / 2, y: self.y + self.h / 2 }
    }

    /// max(|dx|, |dy|) entre les origines.
    pub fn distance_to(&self, other: &Rect) -> i32 {
        (self.x - other.x).abs().max((self.y - other.y).abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_excludes_right_and_bottom() {
        let r = Rect::new(10, 20, 100, 50);
        assert!(r.contains(Point { x: 10, y: 20 }));
        assert!(r.contains(Point { x: 109, y: 69 }));
        assert!(!r.contains(Point { x: 110, y: 30 }));
        assert!(!r.contains(Point { x: 50, y: 70 }));
    }

    #[test]
    fn center_and_distance() {
        assert_eq!(Rect::new(0, 0, 100, 40).center(), Point { x: 50, y: 20 });
        assert_eq!(Rect::new(0, 0, 1, 1).distance_to(&Rect::new(3, -7, 1, 1)), 7);
    }
}
