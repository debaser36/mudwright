//! Text fields: the edits step 1 applies to the focused field, and the clipboard they copy to
//! and paste from (ENG-UI, Text; ENG-PLAT, Text input).

use mudwright_platform::{Platform, Scancode};

/// An edit of the focused text field: composed text, an editing key, or a clipboard
/// shortcut. OS key repeats of an editing key repeat the edit (ENG-PLAT-015).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Composed text, inserted at the caret; control characters, line breaks included, are
    /// dropped, since a field holds one line.
    Insert(String),
    /// Deletes the character before the caret.
    Backspace,
    /// Deletes the character after the caret.
    Delete,
    /// Moves the caret one character left.
    Left,
    /// Moves the caret one character right.
    Right,
    /// Moves the caret to the start.
    Home,
    /// Moves the caret to the end.
    End,
    /// Copies the field's text to the clipboard.
    Copy,
    /// Copies the field's text to the clipboard and empties the field.
    Cut,
    /// Inserts the clipboard's text at the caret.
    Paste,
}

impl Edit {
    /// The edit that a key press, or an OS repeat of it, asks of a focused text field, with
    /// Ctrl held or not; `None` for a key that only produces text, which arrives composed.
    pub fn of_key(key: Scancode, ctrl: bool) -> Option<Self> {
        let edit = match key {
            Scancode::BACKSPACE => Self::Backspace,
            Scancode::DELETE => Self::Delete,
            Scancode::LEFT => Self::Left,
            Scancode::RIGHT => Self::Right,
            Scancode::HOME => Self::Home,
            Scancode::END => Self::End,
            k if ctrl && k == Scancode::C => Self::Copy,
            k if ctrl && k == Scancode::X => Self::Cut,
            k if ctrl && k == Scancode::V => Self::Paste,
            _ => return None,
        };
        Some(edit)
    }
}

/// The system clipboard as plain UTF-8 text (ENG-PLAT-060).
pub trait Clipboard {
    /// The clipboard's text, if it holds text.
    fn get(&mut self) -> Option<String>;
    /// Puts text on the clipboard; returns whether it worked.
    fn set(&mut self, text: &str) -> bool;
}

impl Clipboard for Platform {
    fn get(&mut self) -> Option<String> {
        self.clipboard_text()
    }

    fn set(&mut self, text: &str) -> bool {
        self.set_clipboard_text(text)
    }
}

/// A clipboard held in memory, for tests and for runs without a window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryClipboard(pub Option<String>);

impl Clipboard for MemoryClipboard {
    fn get(&mut self) -> Option<String> {
        self.0.clone()
    }

    fn set(&mut self, text: &str) -> bool {
        self.0 = Some(text.to_owned());
        true
    }
}

/// A text field's text and caret, kept across frames by widget ID.
#[derive(Debug, Clone, Default)]
pub(crate) struct FieldState {
    pub(crate) text: String,
    /// A byte index on a character boundary of `text`.
    pub(crate) caret: usize,
    /// Step 1 changed the text since the field's last declaration.
    pub(crate) edited: bool,
}

impl FieldState {
    /// A field showing `text`, its caret at the end.
    pub(crate) fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            caret: text.len(),
            edited: false,
        }
    }

    /// Takes the text a screen declares: the field's edited text replaces the screen's, and
    /// otherwise a text the screen changed replaces the field's, the caret moved to its end.
    /// Returns whether the screen's text was edited.
    pub(crate) fn sync(&mut self, text: &mut String) -> bool {
        if std::mem::take(&mut self.edited) {
            text.clone_from(&self.text);
            return true;
        }
        if self.text != *text {
            *self = Self::new(text);
        }
        false
    }

    /// Applies an edit; returns whether the text changed.
    pub(crate) fn apply(&mut self, edit: Edit, clipboard: &mut dyn Clipboard) -> bool {
        let before = self.caret_before();
        let after = self.caret_after();
        let changed = match edit {
            Edit::Insert(text) => self.insert(&text),
            Edit::Backspace => self.remove(before, self.caret),
            Edit::Delete => self.remove(self.caret, after),
            Edit::Left => {
                self.caret = before;
                false
            }
            Edit::Right => {
                self.caret = after;
                false
            }
            Edit::Home => {
                self.caret = 0;
                false
            }
            Edit::End => {
                self.caret = self.text.len();
                false
            }
            Edit::Copy => {
                if !clipboard.set(&self.text) {
                    log::warn!("the field's text couldn't be put on the clipboard");
                }
                false
            }
            Edit::Cut => {
                if !clipboard.set(&self.text) {
                    log::warn!("the field's text couldn't be put on the clipboard; it is kept");
                    return false;
                }
                self.remove(0, self.text.len())
            }
            Edit::Paste => match clipboard.get() {
                Some(text) => self.insert(&text),
                None => false,
            },
        };
        self.edited |= changed;
        changed
    }

    fn insert(&mut self, text: &str) -> bool {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.text.insert_str(self.caret, &text);
        self.caret += text.len();
        !text.is_empty()
    }

    fn remove(&mut self, from: usize, to: usize) -> bool {
        self.text.replace_range(from..to, "");
        self.caret = from;
        from < to
    }

    fn caret_before(&self) -> usize {
        self.text[..self.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn caret_after(&self) -> usize {
        self.text[self.caret..]
            .chars()
            .next()
            .map_or(self.caret, |c| self.caret + c.len_utf8())
    }
}
