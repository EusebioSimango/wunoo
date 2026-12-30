//! Where the pointer of the phone is. The phone only hears how far the mouse went, and draws the
//! pointer itself. So this keeps in mind where it has to be, to bring it to where the mouse comes
//! into the picture, and to notice when it leaves again over an edge.
//!
//! The phone lets a fast mouse go further, so this may be wrong by some. It is right again at each
//! edge, as neither of the two goes any further there.

/// So far somebody pushes on at an edge until it is meant, as a part of the height of the picture.
const PUSH: f32 = 0.07;

/// An edge, and how far along it the pointer is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Edge {
    Left(f32),
    Right(f32),
    Above(f32),
    Below(f32),
}

pub struct Aim {
    /// In dots of the picture.
    size: (f32, f32),
    at: (f32, f32),
    pushed: (f32, f32),
    /// Parts of dots that were not said yet.
    rest: (f32, f32),
}

impl Aim {
    /// It is in the upper left corner.
    pub fn new(size: (f32, f32)) -> Self {
        Self { size, at: (0.0, 0.0), pushed: (0.0, 0.0), rest: (0.0, 0.0) }
    }

    /// The picture has another size now.
    pub fn resize(&mut self, size: (f32, f32)) {
        self.at = (self.at.0 * size.0 / self.size.0, self.at.1 * size.1 / self.size.1);
        self.size = size;
    }

    /// How far it has to go to be there, which is a part of the picture.
    pub fn to(&mut self, part: (f32, f32)) -> (i32, i32) {
        let to = (part.0.clamp(0.0, 1.0) * (self.size.0 - 1.0), part.1.clamp(0.0, 1.0) * (self.size.1 - 1.0));
        self.pushed = (0.0, 0.0);
        let by = (to.0 - self.at.0, to.1 - self.at.1);
        self.go(by)
    }

    /// The mouse went so many dots of the picture.
    pub fn by(&mut self, by: (f32, f32)) -> (i32, i32) {
        // Whoever goes back has not meant it.
        let push = |pushed: f32, at: f32, by: f32, size: f32| {
            let beyond = (at + by).min(0.0) + (at + by - (size - 1.0)).max(0.0);
            if beyond == 0.0 { 0.0 } else if beyond.signum() == pushed.signum() { pushed + beyond } else { beyond }
        };
        self.pushed = (push(self.pushed.0, self.at.0, by.0, self.size.0), push(self.pushed.1, self.at.1, by.1, self.size.1));
        self.go(by)
    }

    fn go(&mut self, by: (f32, f32)) -> (i32, i32) {
        let one = |at: &mut f32, rest: &mut f32, by: f32, size: f32| {
            *at = (*at + by).clamp(0.0, size - 1.0);
            let all = *rest + by;
            *rest = all - all.round();
            all.round() as i32
        };
        (one(&mut self.at.0, &mut self.rest.0, by.0, self.size.0), one(&mut self.at.1, &mut self.rest.1, by.1, self.size.1))
    }

    /// Somebody wants to leave there.
    pub fn leaves(&self) -> Option<Edge> {
        let far = self.size.1 * PUSH;
        let (x, y) = (self.at.0 / (self.size.0 - 1.0), self.at.1 / (self.size.1 - 1.0));
        match self.pushed {
            (p, _) if p < -far => Some(Edge::Left(y)),
            (p, _) if p > far => Some(Edge::Right(y)),
            (_, p) if p < -far => Some(Edge::Above(x)),
            (_, p) if p > far => Some(Edge::Below(x)),
            _ => None,
        }
    }

    /// There is nothing beyond, so it does not count.
    pub fn stays(&mut self) {
        self.pushed = (0.0, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_in_where_the_mouse_does() {
        let mut a = Aim::new((1920.0, 1080.0));
        assert_eq!(a.to((0.5, 1.0)), (960, 1079));
        assert_eq!(a.to((0.5, 0.0)).1, -1079);
        // Slow moves are not lost.
        let mut a = Aim::new((1920.0, 1080.0));
        let sum = (0..10).map(|_| a.by((0.3, 0.0)).0).sum::<i32>();
        assert_eq!(sum, 3);
    }

    #[test]
    fn it_leaves_only_with_a_push() {
        let mut a = Aim::new((1920.0, 1080.0));
        a.to((0.99, 0.5));
        a.by((60.0, 0.0));
        assert_eq!(a.leaves(), None);
        a.by((-2.0, 0.0));
        a.by((60.0, 0.0));
        assert_eq!(a.leaves(), None);
        a.by((40.0, 0.0));
        assert!(matches!(a.leaves(), Some(Edge::Right(y)) if (y - 0.5).abs() < 0.01));
        a.stays();
        assert_eq!(a.leaves(), None);
        a.to((0.25, 0.0));
        a.by((0.0, -100.0));
        assert!(matches!(a.leaves(), Some(Edge::Above(x)) if (x - 0.25).abs() < 0.01));
    }
}
