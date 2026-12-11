//! What a screen says about a widget when it declares it: key, layout, and focus behavior.

use mudwright_core::math::Vec2;

use crate::id::{Key, WidgetId};
use crate::nav::Dir;

/// A length along one axis.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Length {
    /// Sized by the content and the parent's layout.
    #[default]
    Auto,
    /// A length in UI units.
    Units(f32),
    /// A fraction of the parent's inner size, 1.0 for all of it.
    Fraction(f32),
}

/// The axis along which a container places its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Axis {
    /// Left to right.
    Row,
    /// Top to bottom.
    #[default]
    Column,
}

/// A container whose focusable descendants are navigated among themselves first (ENG-UI,
/// Navigation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FocusGroup {
    /// A navigate input past the group's edge moves focus to its other end.
    pub wrap: bool,
    /// Entering the group from outside returns focus to the widget last focused in it.
    pub remember: bool,
}

/// A widget's declaration, built with chained calls.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decl {
    pub(crate) key: Option<Key>,
    pub(crate) width: Length,
    pub(crate) height: Length,
    pub(crate) axis: Axis,
    pub(crate) gap: f32,
    pub(crate) padding: f32,
    pub(crate) grow: f32,
    pub(crate) at: Option<Vec2>,
    pub(crate) disabled: bool,
    pub(crate) neighbors: [Option<WidgetId>; 4],
    pub(crate) group: Option<FocusGroup>,
    pub(crate) default_focus: bool,
    pub(crate) style: Option<String>,
    /// The opacity of the widget and its descendants; `None` draws them as the theme does.
    pub(crate) opacity: Option<f32>,
    /// Moves the widget up or down from its place in the parent's flow by this many UI units,
    /// as a list scrolls its rows.
    pub(crate) shift: f32,
}

impl Decl {
    /// A widget with the default key, its position among its siblings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether layout reads the same from both declarations.
    pub(crate) fn lays_out_as(&self, other: &Self) -> bool {
        (
            self.width,
            self.height,
            self.axis,
            self.gap,
            self.padding,
            self.grow,
            self.at,
            self.shift,
        ) == (
            other.width,
            other.height,
            other.axis,
            other.gap,
            other.padding,
            other.grow,
            other.at,
            other.shift,
        )
    }

    /// Keys the widget, for example by its data, instead of by position.
    pub fn key(mut self, key: Key) -> Self {
        self.key = Some(key);
        self
    }

    /// A fixed size in UI units.
    pub fn size(self, width: f32, height: f32) -> Self {
        self.width(Length::Units(width))
            .height(Length::Units(height))
    }

    /// The width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// The height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Places the children left to right.
    pub fn row(mut self) -> Self {
        self.axis = Axis::Row;
        self
    }

    /// Places the children top to bottom, the default.
    pub fn column(mut self) -> Self {
        self.axis = Axis::Column;
        self
    }

    /// Space between children, in UI units.
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    /// Space inside the edges, in UI units, besides the padding of the widget's normal look.
    pub fn padding(mut self, padding: f32) -> Self {
        self.padding = padding;
        self
    }

    /// How much of the parent's spare room along its axis the widget takes.
    pub fn grow(mut self, grow: f32) -> Self {
        self.grow = grow;
        self
    }

    /// Takes the widget out of the parent's flow and places its top-left corner at `x`, `y`
    /// UI units from the parent's.
    pub fn at(mut self, x: f32, y: f32) -> Self {
        self.at = Some(Vec2::new(x, y));
        self
    }

    /// A disabled widget can be focused but not activated (ENG-UI-023).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Navigating in `dir` from this widget focuses `to`, overriding spatial navigation.
    pub fn neighbor(mut self, dir: Dir, to: WidgetId) -> Self {
        self.neighbors[dir.index()] = Some(to);
        self
    }

    /// Makes the widget a focus group.
    pub fn focus_group(mut self, group: FocusGroup) -> Self {
        self.group = Some(group);
        self
    }

    /// Names the widget as the one the screen focuses when it opens (ENG-UI-010).
    pub fn default_focus(mut self) -> Self {
        self.default_focus = true;
        self
    }

    /// The theme's style of the widget's kind with this name; without one, or when the theme
    /// lacks it, the kind's `default` style.
    pub fn style(mut self, name: &str) -> Self {
        self.style = Some(name.to_owned());
        self
    }

    /// Draws the widget and everything inside it at this opacity, from 0, invisible, to 1, as
    /// the theme draws it, such as a message fading out. Layout and input don't change.
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = Some(opacity.clamp(0.0, 1.0));
        self
    }
}
