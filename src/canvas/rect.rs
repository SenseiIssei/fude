//! Rectangles of whole pixels.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl IRect {
    pub const EMPTY: IRect = IRect { x0: i32::MAX, y0: i32::MAX, x1: i32::MIN, y1: i32::MIN };
    pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }
    pub fn full(w: u32, h: u32) -> Self {
        Self::new(0, 0, w as i32, h as i32)
    }
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
    pub fn union(&self, o: &IRect) -> IRect {
        IRect::new(self.x0.min(o.x0), self.y0.min(o.y0), self.x1.max(o.x1), self.y1.max(o.y1))
    }
    pub fn intersect(&self, o: &IRect) -> IRect {
        IRect::new(self.x0.max(o.x0), self.y0.max(o.y0), self.x1.min(o.x1), self.y1.min(o.y1))
    }
    pub fn add_circle(&mut self, x: f32, y: f32, r: f32) {
        let r = r + 2.0;
        *self = self.union(&IRect::new(
            (x - r).floor() as i32,
            (y - r).floor() as i32,
            ((x + r).ceil() as i32).saturating_add(1),
            ((y + r).ceil() as i32).saturating_add(1),
        ));
    }
    /// Nothing for an empty one, also when its corners are as far apart as numbers go.
    pub fn w(&self) -> u32 {
        self.x1.saturating_sub(self.x0).max(0) as u32
    }
    pub fn h(&self) -> u32 {
        self.y1.saturating_sub(self.y0).max(0) as u32
    }
}
