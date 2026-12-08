//! Spatial navigation: directions and the score that picks the next focused widget (ENG-UI,
//! Navigation).

use mudwright_core::math::Vec2;

use crate::rect::Rect;

/// A navigation direction, on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    /// Toward the top of the screen.
    Up,
    /// Toward the bottom of the screen.
    Down,
    /// Toward the left edge.
    Left,
    /// Toward the right edge.
    Right,
}

impl Dir {
    /// The four directions.
    pub const ALL: [Self; 4] = [Self::Up, Self::Down, Self::Left, Self::Right];

    /// The direction of a navigate input, +y up: its dominant axis, horizontal on a tie; none
    /// for a zero input.
    pub fn of(v: Vec2) -> Option<Self> {
        if v.x == 0.0 && v.y == 0.0 || v.is_nan() {
            None
        } else if v.x.abs() >= v.y.abs() {
            Some(if v.x > 0.0 { Self::Right } else { Self::Left })
        } else {
            Some(if v.y > 0.0 { Self::Up } else { Self::Down })
        }
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }

    /// A rectangle in direction space, where the direction points along +a:
    /// (near edge, far edge, center across).
    fn span(self, r: &Rect) -> (f32, f32, f32) {
        let c = r.center();
        match self {
            Self::Right => (r.min.x, r.max.x, c.y),
            Self::Left => (-r.max.x, -r.min.x, c.y),
            Self::Down => (r.min.y, r.max.y, c.x),
            Self::Up => (-r.max.y, -r.min.y, c.x),
        }
    }
}

/// The score of moving focus from `from` to `to` in `dir`: the gap from `from`'s leading edge
/// to `to`'s near edge, plus twice the offset between their centers across the direction. None
/// unless `to`'s center lies past `from`'s leading edge.
pub(crate) fn score(dir: Dir, from: &Rect, to: &Rect) -> Option<f32> {
    let (_, lead, across) = dir.span(from);
    let (near, far, to_across) = dir.span(to);
    if (near + far) * 0.5 <= lead {
        return None;
    }
    Some((near - lead).max(0.0) + 2.0 * (to_across - across).abs())
}

/// The candidate with the lowest score, the earliest on a tie.
pub(crate) fn best<T: Copy>(
    dir: Dir,
    from: &Rect,
    candidates: impl IntoIterator<Item = (T, Rect)>,
) -> Option<T> {
    let mut best: Option<(T, f32)> = None;
    for (c, r) in candidates {
        if let Some(s) = score(dir, from, &r)
            && best.is_none_or(|(_, b)| s < b)
        {
            best = Some((c, s));
        }
    }
    best.map(|(c, _)| c)
}

/// Where `from` stands for a wrapping search: moved along `dir` until its leading edge meets
/// the group's trailing edge, so the search finds the group's other end.
pub(crate) fn wrapped(dir: Dir, from: &Rect, group: &Rect) -> Rect {
    let (_, lead, _) = dir.span(from);
    let (start, _, _) = dir.span(group);
    let shift = start - lead;
    let d = match dir {
        Dir::Right => Vec2::new(shift, 0.0),
        Dir::Left => Vec2::new(-shift, 0.0),
        Dir::Down => Vec2::new(0.0, shift),
        Dir::Up => Vec2::new(0.0, -shift),
    };
    Rect {
        min: from.min + d,
        max: from.max + d,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::new(Vec2::new(x, y), Vec2::new(w, h))
    }

    #[test]
    fn score_is_gap_plus_twice_the_offset_across() {
        let from = r(0.0, 100.0, 40.0, 40.0);
        assert_eq!(
            score(Dir::Right, &from, &r(140.0, 40.0, 40.0, 40.0)),
            Some(220.0)
        );
        assert_eq!(
            score(Dir::Right, &from, &r(200.0, 100.0, 40.0, 40.0)),
            Some(160.0)
        );
        assert_eq!(score(Dir::Left, &from, &r(140.0, 40.0, 40.0, 40.0)), None);
        assert_eq!(score(Dir::Up, &from, &r(0.0, 0.0, 40.0, 40.0)), Some(60.0));
        assert_eq!(
            score(Dir::Down, &from, &r(30.0, 200.0, 40.0, 40.0)),
            Some(120.0)
        );
    }

    #[test]
    fn wrapped_meets_the_far_edge() {
        let group = r(0.0, 0.0, 500.0, 50.0);
        let last = r(400.0, 0.0, 100.0, 50.0);
        assert_eq!(
            wrapped(Dir::Right, &last, &group),
            r(-100.0, 0.0, 100.0, 50.0)
        );
        let first = r(0.0, 0.0, 100.0, 50.0);
        assert_eq!(
            wrapped(Dir::Left, &first, &group),
            r(500.0, 0.0, 100.0, 50.0)
        );
    }
}
