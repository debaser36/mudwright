//! Widget IDs and keys (ENG-UI, Toolkit model).

use std::fmt;

/// What tells a widget apart from its siblings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// The widget's position among its siblings: the default.
    Index(u32),
    /// A value from the widget's data, such as an item's persistent ID, so the widget's state
    /// follows the data when the list around it changes.
    Data(u64),
    /// A name the screen gives the widget.
    Name(&'static str),
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Index(i) => write!(f, "#{i}"),
            Self::Data(d) => write!(f, "@{d}"),
            Self::Name(n) => f.write_str(n),
        }
    }
}

impl Key {
    /// A key from text data, such as a setting's name: [`Key::Data`] of the text's hash.
    pub fn text(text: &str) -> Self {
        Self::Data(fnv(FNV_OFFSET, text.as_bytes()))
    }
}

/// A widget's ID: a hash of its screen, its parent's ID, and its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WidgetId(u64);

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

impl WidgetId {
    /// The ID of a screen's root widget.
    pub fn root(screen: &str) -> Self {
        Self(fnv(fnv(FNV_OFFSET, b"screen"), screen.as_bytes()))
    }

    /// The ID of this widget's child with `key`.
    pub fn child(self, key: Key) -> Self {
        let h = fnv(FNV_OFFSET, &self.0.to_le_bytes());
        Self(match key {
            Key::Index(i) => fnv(fnv(h, &[0]), &i.to_le_bytes()),
            Key::Data(d) => fnv(fnv(h, &[1]), &d.to_le_bytes()),
            Key::Name(n) => fnv(fnv(h, &[2]), n.as_bytes()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_depend_on_screen_parent_and_key() {
        let a = WidgetId::root("a");
        let b = WidgetId::root("b");
        assert_ne!(a, b);
        assert_eq!(a.child(Key::Index(0)), a.child(Key::Index(0)));
        assert_ne!(a.child(Key::Index(0)), b.child(Key::Index(0)));
        assert_ne!(a.child(Key::Index(0)), a.child(Key::Data(0)));
        assert_ne!(a.child(Key::Name("x")), a.child(Key::Name("y")));
        assert_ne!(
            a.child(Key::Index(0)).child(Key::Index(0)),
            a.child(Key::Index(0))
        );
    }
}
