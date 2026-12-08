//! Layout of a screen's widget tree on taffy (ADR-0029). Only this module sees taffy's types.

use mudwright_core::math::Vec2;
use taffy::prelude::{
    AvailableSpace, Dimension, Display, FlexDirection, LengthPercentage, LengthPercentageAuto,
    NodeId, Position, Rect as TRect, Size, Style, TaffyTree,
};

use crate::decl::{Axis, Decl, Length};
use crate::rect::Rect;

/// Lays out widget trees; keeps taffy's node storage from frame to frame.
pub(crate) struct Layouter {
    tree: TaffyTree<()>,
    ids: Vec<NodeId>,
}

impl std::fmt::Debug for Layouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layouter").finish_non_exhaustive()
    }
}

fn dimension(l: Length) -> Dimension {
    match l {
        Length::Auto => Dimension::auto(),
        Length::Units(u) => Dimension::length(u),
        Length::Fraction(f) => Dimension::percent(f),
    }
}

fn style(d: &Decl) -> Style {
    let p = LengthPercentage::length(d.padding);
    let g = LengthPercentage::length(d.gap);
    let (position, inset) = match d.at {
        Some(at) => (
            Position::Absolute,
            TRect {
                left: LengthPercentageAuto::length(at.x),
                top: LengthPercentageAuto::length(at.y),
                right: LengthPercentageAuto::auto(),
                bottom: LengthPercentageAuto::auto(),
            },
        ),
        None => (
            Position::Relative,
            TRect {
                left: LengthPercentageAuto::auto(),
                top: LengthPercentageAuto::auto(),
                right: LengthPercentageAuto::auto(),
                bottom: LengthPercentageAuto::auto(),
            },
        ),
    };
    Style {
        display: Display::Flex,
        position,
        inset,
        size: Size {
            width: dimension(d.width),
            height: dimension(d.height),
        },
        flex_direction: match d.axis {
            Axis::Row => FlexDirection::Row,
            Axis::Column => FlexDirection::Column,
        },
        gap: Size {
            width: g,
            height: g,
        },
        padding: TRect {
            left: p,
            right: p,
            top: p,
            bottom: p,
        },
        flex_grow: d.grow,
        flex_shrink: 0.0,
        ..Style::default()
    }
}

impl Layouter {
    pub(crate) fn new() -> Self {
        let mut tree = TaffyTree::new();
        tree.disable_rounding();
        Self {
            tree,
            ids: Vec::new(),
        }
    }

    /// Lays out one tree, given in pre-order with each node's parent, its root first, in an
    /// area of `size` UI units; returns each node's rectangle in UI units, from the area's
    /// top-left corner.
    pub(crate) fn layout<'a>(
        &mut self,
        size: Vec2,
        nodes: impl ExactSizeIterator<Item = (Option<u32>, &'a Decl)>,
    ) -> Result<Vec<Rect>, taffy::TaffyError> {
        self.tree.clear();
        self.ids.clear();
        let mut parents = Vec::with_capacity(nodes.len());
        for (i, (parent, decl)) in nodes.enumerate() {
            let mut s = style(decl);
            if i == 0 {
                s.size = Size {
                    width: Dimension::length(size.x),
                    height: Dimension::length(size.y),
                };
            }
            let id = self.tree.new_leaf(s)?;
            if let Some(p) = parent {
                self.tree.add_child(self.ids[p as usize], id)?;
            }
            self.ids.push(id);
            parents.push(parent);
        }
        let Some(&root) = self.ids.first() else {
            return Ok(Vec::new());
        };
        self.tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(size.x),
                height: AvailableSpace::Definite(size.y),
            },
        )?;
        let mut rects: Vec<Rect> = Vec::with_capacity(self.ids.len());
        for (i, parent) in parents.iter().enumerate() {
            let l = self.tree.layout(self.ids[i])?;
            let origin = parent.map_or(Vec2::ZERO, |p| rects[p as usize].min);
            rects.push(Rect::new(
                origin + Vec2::new(l.location.x, l.location.y),
                Vec2::new(l.size.width, l.size.height),
            ));
        }
        Ok(rects)
    }
}
