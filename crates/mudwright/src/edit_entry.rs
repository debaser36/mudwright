//! Entering Edit: the editor command-line option and the main menu's editor button, which
//! only a build with the editor honors (ENG-EDIT, Opening the editor; ENG-GOAL-017).

use std::ffi::OsString;

use crate::states::{Request, StateId};

/// Whether this build has the editor: the facade's `editor` feature, which no game enables by
/// default, so a release build has none (ENG-ARCH-046).
pub const EDITOR_BUILT: bool = cfg!(feature = "editor");

/// The option that starts a build with the editor in Edit.
pub const EDITOR_OPTION: &str = "--editor";

/// Takes the editor option out of the arguments: whether it was given, and the others.
pub fn take_editor_option(args: Vec<OsString>) -> (bool, Vec<OsString>) {
    let given = args.iter().any(|a| a == EDITOR_OPTION);
    let rest = args.into_iter().filter(|a| a != EDITOR_OPTION).collect();
    (given, rest)
}

/// The request that ends Boot: Edit when the editor option is given in a build with the
/// editor, Main menu otherwise. Without the editor, the option has no effect but a warning.
pub(crate) fn boot_request(editor_option: bool, built: bool) -> Request {
    if editor_option && built {
        return Request::to(StateId::EDIT, "editor option").0;
    }
    if editor_option {
        log::warn!("ignored `{EDITOR_OPTION}`: this build has no editor");
    }
    Request::to(StateId::MAIN_MENU, "boot").0
}

/// The request the main menu's editor button makes: Edit in a build with the editor. A
/// build without it never shows the button, and ignores the request with a warning.
pub(crate) fn editor_request(built: bool) -> Option<Request> {
    if built {
        return Some(Request::to(StateId::EDIT, "main menu").0);
    }
    log::warn!("ignored the request for the editor: this build has no editor");
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::states::{RequestStatus, States};

    /// The state Boot ends in with the given arguments, in a build with the editor or
    /// without it.
    fn start(list: &[&str], built: bool) -> StateId {
        let args = list.iter().map(OsString::from).collect();
        let (option, rest) = take_editor_option(args);
        assert_eq!(rest, [OsString::from("--frame-cap"), OsString::from("30")]);
        let mut states = States::with_editor(built);
        states.resolve(vec![boot_request(option, built)]);
        states.current()
    }

    /// The state the main menu's editor button leads to.
    fn from_menu(built: bool) -> StateId {
        let mut states = States::with_editor(built);
        states.resolve(vec![boot_request(false, built)]);
        assert_eq!(states.current(), StateId::MAIN_MENU);
        let request = editor_request(built);
        assert_eq!(request.is_some(), built);
        states.resolve(request.into_iter().collect());
        states.current()
    }

    /// The status of a direct request for Edit from Boot and from Main menu.
    fn direct(built: bool) -> [RequestStatus; 2] {
        let mut states = States::with_editor(built);
        let mut statuses = [RequestStatus::Pending; 2];
        for (i, from) in [StateId::BOOT, StateId::MAIN_MENU].into_iter().enumerate() {
            if from == StateId::MAIN_MENU {
                states.resolve(vec![Request::to(StateId::MAIN_MENU, "test").0]);
            }
            assert_eq!(states.current(), from);
            let (edit, ticket) = Request::to(StateId::EDIT, "test");
            states.resolve(vec![edit]);
            statuses[i] = ticket.status();
            if statuses[i] == RequestStatus::Applied {
                states = States::with_editor(built);
            }
        }
        statuses
    }

    // req: ENG-GOAL-017
    #[test]
    fn the_input_that_enters_edit_has_no_effect_without_the_editor() {
        // With the editor, the option and the main menu's button enter Edit.
        assert_eq!(
            start(&["--editor", "--frame-cap", "30"], true),
            StateId::EDIT
        );
        assert_eq!(start(&["--frame-cap", "30"], true), StateId::MAIN_MENU);
        assert_eq!(from_menu(true), StateId::EDIT);
        assert_eq!(direct(true), [RequestStatus::Applied; 2]);

        // Without it, neither the option, nor the button's request, nor a direct request for
        // Edit from Boot or Main menu has any effect.
        assert_eq!(
            start(&["--frame-cap", "--editor", "30"], false),
            StateId::MAIN_MENU
        );
        assert_eq!(from_menu(false), StateId::MAIN_MENU);
        assert_eq!(direct(false), [RequestStatus::Invalid; 2]);
    }

    // req: ENG-GOAL-017
    #[test]
    fn this_build_has_the_editor_exactly_when_the_facade_feature_is_on() {
        assert_eq!(EDITOR_BUILT, cfg!(feature = "editor"));
        let mut states = States::new();
        let (edit, ticket) = Request::to(StateId::EDIT, "test");
        states.resolve(vec![edit]);
        let expected = if EDITOR_BUILT {
            RequestStatus::Applied
        } else {
            RequestStatus::Invalid
        };
        assert_eq!(ticket.status(), expected);
    }
}
