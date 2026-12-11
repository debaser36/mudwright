//! Text fields through the toolkit's frame: edits in step 1, the text written back in step 4,
//! the caret, and the clipboard.

use mudwright_platform::Scancode;

use crate::testing::frame;
use crate::{Decl, Edit, MemoryClipboard, Response, Ui, WidgetId};

const SCREEN: &str = "f";

/// A frame with a text field over a button, the field focused when the screen opens.
fn field_frame(ui: &mut Ui, text: &mut String) -> Response {
    let mut out = None;
    frame(ui, SCREEN, |s| {
        s.panel(Decl::new().gap(10.0), |s| {
            out = Some(s.text_field(Decl::new().size(600.0, 40.0).default_focus(), text));
            s.button(Decl::new().size(600.0, 40.0));
        });
    });
    out.unwrap()
}

fn keys(ui: &mut Ui, clipboard: &mut MemoryClipboard, list: &[(Scancode, bool)]) {
    for &(key, ctrl) in list {
        let edit = Edit::of_key(key, ctrl).unwrap();
        assert!(ui.edit(SCREEN, edit, clipboard));
    }
}

// req: ENG-PLAT-015
#[test]
fn repeated_backspaces_delete_repeatedly() {
    let mut ui = Ui::new();
    let mut clip = MemoryClipboard::default();
    let mut text = "Holding the key".to_owned();
    field_frame(&mut ui, &mut text);
    // The press and 5 OS repeats of Backspace each delete a character.
    keys(&mut ui, &mut clip, &[(Scancode::BACKSPACE, false); 6]);
    let r = field_frame(&mut ui, &mut text);
    assert!(r.edited);
    assert_eq!(text, "Holding t");
    assert_eq!(ui.text(SCREEN, r.id), Some("Holding t"));
    // Reported once.
    assert!(!field_frame(&mut ui, &mut text).edited);
}

// req: ENG-PLAT-045
#[test]
fn editing_keys_move_the_caret_and_text_goes_in_at_it() {
    let mut ui = Ui::new();
    let mut clip = MemoryClipboard::default();
    let mut text = "ab".to_owned();
    field_frame(&mut ui, &mut text);
    let end = ui.caret_rect(SCREEN).unwrap();
    keys(&mut ui, &mut clip, &[(Scancode::LEFT, false)]);
    field_frame(&mut ui, &mut text);
    let one_left = ui.caret_rect(SCREEN).unwrap();
    assert!(one_left.min.x < end.min.x, "{one_left:?} {end:?}");
    assert!(one_left.size().y > 0.0);
    assert!(ui.edit(SCREEN, Edit::Insert("E".to_owned()), &mut clip));
    keys(&mut ui, &mut clip, &[(Scancode::HOME, false)]);
    assert!(ui.edit(SCREEN, Edit::Insert("Ж".to_owned()), &mut clip));
    keys(
        &mut ui,
        &mut clip,
        &[(Scancode::END, false), (Scancode::DELETE, false)],
    );
    keys(&mut ui, &mut clip, &[(Scancode::RIGHT, false)]);
    field_frame(&mut ui, &mut text);
    assert_eq!(text, "ЖaEb");
    // A line break or a control character never enters the field.
    assert!(ui.edit(SCREEN, Edit::Insert("c\nd\t".to_owned()), &mut clip));
    field_frame(&mut ui, &mut text);
    assert_eq!(text, "ЖaEbcd");
    // Text keys come composed: a key alone asks no edit.
    assert_eq!(Edit::of_key(Scancode::E, false), None);
    assert_eq!(Edit::of_key(Scancode::UP, false), None);
}

// req: ENG-PLAT-060
#[test]
fn the_clipboard_pastes_and_copies_utf8_text_unchanged() {
    let mut ui = Ui::new();
    let pasted = "Привет, Γειά σου";
    let mut clip = MemoryClipboard(Some(pasted.to_owned()));
    let mut text = String::new();
    field_frame(&mut ui, &mut text);
    keys(&mut ui, &mut clip, &[(Scancode::V, true)]);
    field_frame(&mut ui, &mut text);
    assert_eq!(text, pasted);
    clip.0 = None;
    keys(&mut ui, &mut clip, &[(Scancode::C, true)]);
    assert_eq!(clip.0.as_deref(), Some(pasted));
    keys(&mut ui, &mut clip, &[(Scancode::X, true)]);
    field_frame(&mut ui, &mut text);
    assert_eq!(text, "");
    assert_eq!(clip.0.as_deref(), Some(pasted));
}

#[test]
fn a_field_without_focus_takes_no_edit_and_a_screen_change_replaces_its_text() {
    let mut ui = Ui::new();
    let mut clip = MemoryClipboard::default();
    let mut text = "name".to_owned();
    field_frame(&mut ui, &mut text);
    let r = field_frame(&mut ui, &mut text);
    assert!(r.focused);
    let button = WidgetId::root(SCREEN)
        .child(crate::Key::Index(0))
        .child(crate::Key::Index(1));
    assert!(ui.set_focus(SCREEN, button));
    assert!(!ui.edit(SCREEN, Edit::Backspace, &mut clip));
    field_frame(&mut ui, &mut text);
    assert_eq!(ui.caret_rect(SCREEN), None);
    assert_eq!(text, "name");
    // The screen sets another text: the field shows it, its caret at the end.
    text = "others".to_owned();
    assert!(ui.set_focus(SCREEN, r.id));
    field_frame(&mut ui, &mut text);
    keys(&mut ui, &mut clip, &[(Scancode::BACKSPACE, false)]);
    field_frame(&mut ui, &mut text);
    assert_eq!(text, "other");
}
