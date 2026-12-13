//! The engine's dialogue screen (ENG-UI, Default screens, Dialogue): the current line with
//! the speaker's name, the topic menu, and choice groups, which the player picks by focus and
//! confirm, by click, or by number key, and the conversation log beside them. The screen
//! reads the conversation from the world and drives it only through UI commands (ENG-DLG,
//! Running a conversation); it opens when a conversation starts and closes when it ends.

use mudwright_content::{Arg, NoValues, Number};
use mudwright_ecs::World;
use mudwright_platform::{ActionId, ActionRegistry, ActionSetId, InputMapper, ValueType};
use mudwright_ui::{Decl, Key, Length, Screen, WidgetId};
use mudwright_world::dialogue::{
    Conversation, Logged, Shown, advance_line, conversation_log, freeze_line, line_has_clip,
    pass_line_time, pick_choice, shown, skip_line, step_conversation_ui,
};
use mudwright_world::{Streaming, UiCommand};

use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, ScreenInput, Screens};
use crate::subtitle_screen::{CONVERSATION_SUBTITLES, SPEAKER_NAMES, toggle};
use crate::texts::ShownTexts;

/// The dialogue screen's name.
pub const DIALOGUE_SCREEN: &str = "dialogue";
/// The dialogue action set's name.
pub const DIALOGUE_SET: &str = "dialogue";
/// How many choices have a number key: 1 to 9.
pub const CHOICE_KEYS: usize = 9;

/// The text key of the button that advances a line.
pub const CONTINUE_TEXT: &str = "text.dialogue_continue";
/// The text key of the button that opens and closes the conversation log.
pub const LOG_TEXT: &str = "text.dialogue_log";
/// The text key of the player's name, for the lines the player speaks.
pub const PLAYER_TEXT: &str = "text.dialogue_player";
const OPTION_TEXT: &str = "text.dialogue_option";

const BODY: Key = Key::Name("body");
const LOG: Key = Key::Name("log");
const TALK: Key = Key::Name("talk");
const OPTIONS: Key = Key::Name("options");
const NAME: Key = Key::Name("name");
const TEXT: Key = Key::Name("text");

/// The dialogue action set: a pick action per number key, skip, and log. The engine
/// registers it, the dialogue screen enables it, and games bind it in their default bindings
/// like the menu actions (ENG-UI, Default screens, Dialogue).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialogueActions {
    /// The set.
    pub set: ActionSetId,
    /// Picks the shown choice of that number, 1 to 9: `choice_1` to `choice_9`.
    pub choices: [ActionId; CHOICE_KEYS],
    /// Skips the line being shown.
    pub skip: ActionId,
    /// Opens and closes the conversation log.
    pub log: ActionId,
}

impl DialogueActions {
    /// Registers the dialogue action set. A game registering a set of the same name panics.
    pub fn register(registry: &mut ActionRegistry) -> Self {
        let set = registry.add_set(DIALOGUE_SET);
        let choices = std::array::from_fn(|i| {
            registry.add_action(set, &format!("choice_{}", i + 1), ValueType::Button, false)
        });
        Self {
            set,
            choices,
            skip: registry.add_action(set, "skip", ValueType::Button, false),
            log: registry.add_action(set, "log", ValueType::Button, false),
        }
    }

    /// Step 1, beside the menu actions' routing: each press of a dialogue action goes to the
    /// screen holding input focus, which consumes it.
    pub fn route(&self, mapper: &mut InputMapper, input: &mut ScreenInput<'_>) {
        if input.holder().is_none() {
            return;
        }
        for action in self.choices.into_iter().chain([self.skip, self.log]) {
            for _ in 0..mapper.read(action).presses {
                input.action(action);
            }
            mapper.consume(action);
        }
    }
}

/// Registers the dialogue screen; a game registers it again to decide through `decl` whether
/// it pauses (ENG-DLG-017). `decl` should enable the menu set and `actions.set`.
pub fn register_dialogue_screen(screens: &mut Screens, decl: ScreenDecl, actions: DialogueActions) {
    screens.register(DIALOGUE_SCREEN, decl, DialogueScreen::new(actions));
}

/// The end of step 4, in Play, Paused, and Hold: opens the dialogue screen when a
/// conversation runs and closes it when none does, before the stack applies its requests.
pub fn follow_conversation(screens: &mut Screens, world: Option<&World>) {
    let running = world
        .and_then(|w| w.try_resource::<Conversation>())
        .is_some_and(|c| c.active);
    let open = screens.is_open(DIALOGUE_SCREEN);
    if running && !open {
        screens.open(DIALOGUE_SCREEN);
    } else if !running && open {
        screens.close(DIALOGUE_SCREEN);
    }
}

/// The end of step 4, after the UI update's commands were queued or applied: the frame's real
/// time `real` counts for the shown line in a state that runs ticks, and outside Hold in
/// another state while the dialogue screen holds input focus; otherwise the line freezes, and
/// its clip with it. In a state that runs no ticks, the runtime then steps (ENG-DLG, Running
/// a conversation). The caller lends the world what the runtime reads, such as streaming.
pub fn conversation_frame(
    screens: &Screens,
    world: &mut World,
    runs_ticks: bool,
    hold: bool,
    real: std::time::Duration,
) {
    if runs_ticks || (!hold && screens.focus_holder() == Some(DIALOGUE_SCREEN)) {
        pass_line_time(world, real);
    } else {
        freeze_line(world);
    }
    if !runs_ticks {
        step_conversation_ui(world);
    }
}

fn body() -> WidgetId {
    WidgetId::root(DIALOGUE_SCREEN).child(BODY)
}

fn talk() -> WidgetId {
    body().child(TALK)
}

/// A widget of the dialogue screen that isn't one option's or log entry's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogueWidget {
    /// The name of the line's speaker.
    Speaker,
    /// The line's text.
    Line,
    /// Advances the line; it takes the first option's place, so focus stays there.
    Continue,
    /// Opens and closes the conversation log.
    Log,
}

impl DialogueWidget {
    /// Its ID.
    pub fn id(self) -> WidgetId {
        match self {
            Self::Speaker => talk().child(NAME),
            Self::Line => talk().child(TEXT),
            Self::Continue => dialogue_option(0),
            Self::Log => body().child(Key::Name("log_button")),
        }
    }
}

/// The ID of the shown choice or menu entry `index`, counted from 0.
pub fn dialogue_option(index: usize) -> WidgetId {
    talk().child(OPTIONS).child(Key::Index(index as u32))
}

/// The ID of the text of the conversation log's entry `n`, counted from 0.
pub fn dialogue_log_text(n: usize) -> WidgetId {
    body().child(LOG).child(Key::Index(n as u32)).child(TEXT)
}

/// The ID of the speaker's name of the conversation log's line `n`.
pub fn dialogue_log_name(n: usize) -> WidgetId {
    body().child(LOG).child(Key::Index(n as u32)).child(NAME)
}

/// The text an option shows: its number key's number before its text, for the first 9.
pub fn option_text(t: ShownTexts<'_>, index: usize, text: &str) -> String {
    if index < CHOICE_KEYS {
        let number = Arg::Number(Number::Int(index as i64 + 1));
        t.engine_with(
            OPTION_TEXT,
            &[("number", number), ("text", Arg::Text(text))],
        )
    } else {
        text.to_owned()
    }
}

/// A speaker's name as a line shows it: the player's from the `engine` root, anyone else's
/// from the active content.
pub fn speaker_name(t: ShownTexts<'_>, world: &World, label: &str, by: Option<u64>) -> String {
    let key = speaker_key(world, label, by);
    if key == PLAYER_TEXT {
        t.engine(&key)
    } else {
        t.content(&key)
    }
}

/// The text key of a line's speaker: the player's, or the name of the speaker's defining
/// entry, such as `character.smith.name` (ENG-LOC, Text keys); else the line's label.
pub fn speaker_key(world: &World, label: &str, by: Option<u64>) -> String {
    let streaming = world.try_resource::<Streaming>();
    let player = streaming.as_ref().and_then(|s| s.player_id());
    if label == "player" || by.is_some_and(|id| Some(id) == player) {
        return PLAYER_TEXT.to_owned();
    }
    by.and_then(|id| streaming?.entry_of(id))
        .map_or_else(|| label.to_owned(), |e| format!("{}.{}.name", e.kind, e.id))
}

struct DialogueScreen {
    actions: DialogueActions,
    /// Whether the conversation log is open.
    log: bool,
}

impl DialogueScreen {
    fn new(actions: DialogueActions) -> Self {
        Self {
            actions,
            log: false,
        }
    }
}

/// What an option shows: a choice's or topic's text and tag, or the leave text's key.
enum OptionText<'a> {
    Element(&'a str, Option<&'a str>),
    Leave(&'a str),
}

impl OptionText<'_> {
    /// The text in the current language. A choice or topic reads the message globals' current
    /// values, since it is formatted each frame it shows (ENG-LOC, Message syntax).
    fn shown(&self, t: ShownTexts<'_>) -> String {
        match *self {
            Self::Element(text, tag) => t.dialogue(text, tag, &NoValues),
            Self::Leave(key) => t.content(key),
        }
    }
}

/// What the options are: each one's text and whether it can be picked.
fn options(shown: &Shown) -> Vec<(OptionText<'_>, bool)> {
    match shown {
        Shown::Nothing | Shown::Line { .. } => Vec::new(),
        Shown::Choices(items) => items
            .iter()
            .map(|(t, tag, ok)| (OptionText::Element(t, tag.as_deref()), *ok))
            .collect(),
        Shown::Menu(items, leave) => items
            .iter()
            .map(|(t, tag)| (OptionText::Element(t, tag.as_deref()), true))
            .chain(std::iter::once((OptionText::Leave(leave), true)))
            .collect(),
    }
}

fn pick(index: usize) -> UiCommand {
    UiCommand::new("pick", move |w| {
        pick_choice(w, index);
        Ok(())
    })
}

impl ScreenCode for DialogueScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        // Back closes the log; only the leave choice leaves a conversation.
        cx.handle_back();
        if cx.back() {
            self.log = false;
        }
        if cx.presses(self.actions.log) % 2 == 1 {
            self.log = !self.log;
        }
        let Some(world) = cx.world() else {
            return;
        };
        let shown = shown(world);
        // A conversation started in a tick shows nothing until the runtime's first step, at
        // the end of this UI update; declaring the log button alone would give it the focus
        // that the continue button or the first option takes by default.
        if shown == Shown::Nothing {
            return;
        }
        let options = options(&shown);
        // With conversation subtitles off, a line with a clip shows no text (ENG-UI, Subtitles).
        let names = toggle(cx.settings(), SPEAKER_NAMES, true);
        let subtitles = toggle(cx.settings(), CONVERSATION_SUBTITLES, true);
        let mut command = None;
        // A number key picks the option of that number, unless it is disabled.
        for (i, &action) in self.actions.choices.iter().enumerate() {
            if cx.presses(action) > 0 && options.get(i).is_some_and(|(_, ok)| *ok) {
                command = Some(pick(i));
            }
        }
        if cx.presses(self.actions.skip) > 0 && matches!(shown, Shown::Line { .. }) {
            command = Some(UiCommand::new("skip", |w| {
                skip_line(w);
                Ok(())
            }));
        }
        let body = Decl::new()
            .key(BODY)
            .style("box")
            .row()
            .gap(24.0)
            .width(Length::Units(1400.0));
        let t = cx.texts();
        s.panel(body, |s| {
            if self.log {
                declare_log(s, t, world);
            }
            s.panel(Decl::new().key(TALK).gap(16.0).grow(1.0), |s| {
                if let Shown::Line {
                    label,
                    by,
                    text,
                    tag,
                    globals,
                } = &shown
                {
                    if names {
                        let name = speaker_name(t, world, label, *by);
                        s.label(Decl::new().key(NAME).style("heading"), &name);
                    }
                    if subtitles || !line_has_clip(world) {
                        let text = t.dialogue(text, tag.as_deref(), globals);
                        s.label(Decl::new().key(TEXT), &text);
                    }
                }
                s.panel(Decl::new().key(OPTIONS).gap(8.0), |s| {
                    if matches!(shown, Shown::Line { .. }) {
                        let decl = Decl::new().key(Key::Index(0)).default_focus();
                        if s.text_button(decl, &t.engine(CONTINUE_TEXT)).activated {
                            command = Some(UiCommand::new("advance", |w| {
                                advance_line(w);
                                Ok(())
                            }));
                        }
                    }
                    for (i, (text, ok)) in options.iter().enumerate() {
                        let mut decl = Decl::new().key(Key::Index(i as u32)).disabled(!ok);
                        if i == 0 {
                            decl = decl.default_focus();
                        }
                        let text = text.shown(t);
                        if s.text_button(decl, &option_text(t, i, &text)).activated {
                            command = Some(pick(i));
                        }
                    }
                });
            });
            let log = Decl::new().key(Key::Name("log_button"));
            if s.text_button(log, &t.engine(LOG_TEXT)).activated {
                self.log = !self.log;
            }
        });
        if let Some(command) = command {
            cx.command(command);
        }
    }
}

/// The conversation log: each line with its speaker's name, and each pick, in order.
fn declare_log(s: &mut Screen<'_>, t: ShownTexts<'_>, world: &World) {
    let panel = Decl::new().key(LOG).gap(8.0).width(Length::Units(520.0));
    s.panel(panel, |s| {
        for (n, entry) in conversation_log(world).iter().enumerate() {
            s.panel(
                Decl::new().key(Key::Index(n as u32)).gap(2.0),
                |s| match entry {
                    Logged::Line {
                        label,
                        by,
                        text,
                        tag,
                        globals,
                    } => {
                        let name = speaker_name(t, world, label, *by);
                        s.label(Decl::new().key(NAME).style("heading"), &name);
                        let text = t.dialogue(text, tag.as_deref(), globals);
                        s.label(Decl::new().key(TEXT), &text);
                    }
                    Logged::Choice(text, tag) => {
                        let text = t.dialogue(text, tag.as_deref(), &NoValues);
                        s.label(Decl::new().key(TEXT).style("log_choice"), &text);
                    }
                },
            );
        }
    });
}

#[cfg(test)]
mod tests;
