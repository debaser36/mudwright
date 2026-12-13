//! The subtitle overlay (ENG-UI, Default screens, Subtitles): the subtitles of barks whose
//! speakers are within the bark subtitle distance of the camera and in front of it, stacked
//! newest at the bottom, up to 3, and the player's subtitle settings, which the overlay and
//! the dialogue screen follow.

use mudwright_core::math::Vec3;
use mudwright_ecs::{Transform, World};
use mudwright_ui::{Decl, Key, Length, Screen, WidgetId};
use mudwright_world::GlobalValues;
use mudwright_world::dialogue::barks;
use mudwright_world::{Resolved, Streaming};

use crate::dialogue_screen::speaker_name;
use crate::settings::{SettingDef, SettingValue, Settings, SettingsError, SettingsView};
use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens, ViewCamera};

/// The subtitle overlay's name.
pub const SUBTITLE_SCREEN: &str = "subtitles";
/// The bark subtitle distance a game gets unless it sets its own, in meters.
pub const BARK_SUBTITLE_DISTANCE: f32 = 15.0;
/// The most bark subtitles shown at once.
pub const SUBTITLES_SHOWN: usize = 3;
/// The text size setting's choices with their sizes in UI units.
pub const SUBTITLE_SIZES: [(&str, f32); 3] = [("small", 28.0), ("medium", 36.0), ("large", 46.0)];
/// The theme's text style whose size the text size setting overrides.
pub const SUBTITLE_STYLE: &str = "subtitle";

/// The setting that shows the lines of conversations.
pub const CONVERSATION_SUBTITLES: &str = "ui.subtitles.conversation";
/// The setting that shows the subtitles of barks.
pub const BARK_SUBTITLES: &str = "ui.subtitles.barks";
/// The text size setting, a choice of [`SUBTITLE_SIZES`].
pub const SUBTITLE_SIZE: &str = "ui.subtitles.size";
/// The background opacity setting, from 0 to 1.
pub const SUBTITLE_BACKGROUND: &str = "ui.subtitles.background";
/// The setting that shows speakers' names.
pub const SPEAKER_NAMES: &str = "ui.subtitles.speaker_names";
/// The settings screen page of the subtitle settings.
pub const SUBTITLES_CATEGORY: &str = "subtitles";

const AREA: Key = Key::Name("area");
const ROW: Key = Key::Name("row");
const LIST: Key = Key::Name("list");
const BACK: Key = Key::Name("back");
const NAME: Key = Key::Name("name");
const LINE: Key = Key::Name("line");

/// The subtitle overlay's game settings, set at registration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubtitleSetup {
    /// The bark subtitle distance in meters.
    pub bark_distance: f32,
}

impl Default for SubtitleSetup {
    fn default() -> Self {
        Self {
            bark_distance: BARK_SUBTITLE_DISTANCE,
        }
    }
}

/// Registers the subtitle settings on their own page. Their apply functions do nothing:
/// the overlay and the dialogue screen read them through the settings view.
pub fn register_subtitle_settings<C: ?Sized>(
    settings: &mut Settings<C>,
) -> Result<(), SettingsError> {
    let sizes = SUBTITLE_SIZES.map(|(name, _)| name);
    let defs = [
        SettingDef::toggle(CONVERSATION_SUBTITLES, true),
        SettingDef::toggle(BARK_SUBTITLES, true),
        SettingDef::choice(SUBTITLE_SIZE, &sizes, "medium"),
        SettingDef::decimal(SUBTITLE_BACKGROUND, 0.0, 1.0, 0.05, 0.5),
        SettingDef::toggle(SPEAKER_NAMES, true),
    ];
    for def in defs {
        settings.register(def.category(SUBTITLES_CATEGORY), |_: &mut C, _| {})?;
    }
    Ok(())
}

/// Registers the subtitle overlay and shows it in every state; a game registers it again to
/// set its own bark subtitle distance.
pub fn register_subtitle_screen(screens: &mut Screens, setup: SubtitleSetup) {
    screens.register(
        SUBTITLE_SCREEN,
        ScreenDecl::overlay(),
        SubtitleScreen {
            setup,
            shown: Vec::new(),
            dropped: Vec::new(),
        },
    );
    screens.show_in_every_state(SUBTITLE_SCREEN);
}

/// Whether a speaker at `at` is close enough to `camera` for its bark's subtitle, and in
/// front of it: the direction to it makes an angle below 90° with the camera's forward one.
pub fn in_subtitle_view(camera: &ViewCamera, at: Vec3, distance: f32) -> bool {
    let to = at - camera.position;
    to.length() <= distance && to.dot(camera.forward()) > 0.0
}

/// The widget of the bark subtitle of the speaker with this persistent ID.
pub fn subtitle_widget(speaker: u64) -> WidgetId {
    WidgetId::root(SUBTITLE_SCREEN)
        .child(AREA)
        .child(ROW)
        .child(LIST)
        .child(Key::Data(speaker))
}

/// The label of a bark subtitle's line.
pub fn subtitle_line(speaker: u64) -> WidgetId {
    subtitle_widget(speaker).child(LINE)
}

/// The label of a bark subtitle's speaker name.
pub fn subtitle_name(speaker: u64) -> WidgetId {
    subtitle_widget(speaker).child(NAME)
}

/// The backing drawn behind a bark subtitle, at the background opacity setting.
pub fn subtitle_backing(speaker: u64) -> WidgetId {
    subtitle_widget(speaker).child(BACK)
}

/// The size in UI units of a text size setting's value; medium for anything else.
pub fn subtitle_size(value: Option<&SettingValue>) -> f32 {
    let name = match value {
        Some(SettingValue::Choice(c)) => c.as_str(),
        _ => "medium",
    };
    SUBTITLE_SIZES
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(SUBTITLE_SIZES[1].1, |&(_, size)| size)
}

/// The opacity of the subtitles' backing for a background opacity setting's value; half
/// for anything else.
#[expect(clippy::cast_possible_truncation, reason = "an opacity from 0 to 1")]
pub fn backing_opacity(value: Option<&SettingValue>) -> f32 {
    match value {
        Some(&SettingValue::Decimal(x)) => x as f32,
        _ => 0.5,
    }
}

/// A toggle setting's value, or `default` where it isn't a registered toggle.
pub(crate) fn toggle(settings: &dyn SettingsView, name: &str, default: bool) -> bool {
    match settings.value(name) {
        Some(&SettingValue::Toggle(on)) => on,
        _ => default,
    }
}

/// A bark's shown line: its text, tag, and globals' values, which it is formatted with.
#[derive(Debug, Clone, PartialEq)]
struct BarkLine {
    speaker: u64,
    text: String,
    tag: Option<String>,
    globals: GlobalValues,
}

/// Every bark's shown line, and those whose speakers the camera sees, each by speaker ID.
fn bark_lines(world: &World, view: Option<(ViewCamera, f32)>) -> (Vec<BarkLine>, Vec<BarkLine>) {
    let mut all: Vec<BarkLine> = barks(world)
        .into_iter()
        .map(|b| BarkLine {
            speaker: b.by,
            text: b.text,
            tag: b.tag,
            globals: b.globals,
        })
        .collect();
    all.sort_by_key(|l| l.speaker);
    let streaming = world.try_resource::<Streaming>();
    let position = |id: u64| match streaming.as_ref()?.resolve(id) {
        Resolved::Live(e) => world.get::<Transform>(e).map(|t| t.translation),
        _ => None,
    };
    let seen = match view {
        Some((camera, distance)) => all
            .iter()
            .filter(|l| {
                position(l.speaker).is_some_and(|at| in_subtitle_view(&camera, at, distance))
            })
            .cloned()
            .collect(),
        None => Vec::new(),
    };
    (all, seen)
}

struct SubtitleScreen {
    setup: SubtitleSetup,
    /// The bark subtitles shown, oldest first.
    shown: Vec<BarkLine>,
    /// The lines a newer one pushed out, kept out while their barks still show them.
    dropped: Vec<BarkLine>,
}

impl SubtitleScreen {
    /// Follows the barks: a line its speaker no longer shows, or that the camera no longer
    /// sees, goes; a line newly seen comes in at the bottom; past the limit, the oldest go.
    fn follow(&mut self, all: &[BarkLine], seen: &[BarkLine]) {
        self.shown.retain(|l| seen.contains(l));
        self.dropped.retain(|l| all.contains(l));
        for line in seen {
            if !self.shown.contains(line) && !self.dropped.contains(line) {
                self.shown.push(line.clone());
            }
        }
        let over = self.shown.len().saturating_sub(SUBTITLES_SHOWN);
        self.dropped.extend(self.shown.drain(..over));
    }
}

impl ScreenCode for SubtitleScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let settings = cx.settings();
        let Some(world) = cx.world() else {
            self.shown.clear();
            self.dropped.clear();
            return;
        };
        let view = cx
            .camera()
            .filter(|_| toggle(settings, BARK_SUBTITLES, true))
            .map(|c| (c, self.setup.bark_distance));
        let (all, seen) = bark_lines(world, view);
        self.follow(&all, &seen);
        if self.shown.is_empty() {
            return;
        }
        let theme = s.theme();
        let mut style = theme
            .text_styles
            .get(SUBTITLE_STYLE)
            .unwrap_or(&theme.fallback_text)
            .clone();
        style.size = subtitle_size(settings.value(SUBTITLE_SIZE));
        let backing = backing_opacity(settings.value(SUBTITLE_BACKGROUND));
        let names = toggle(settings, SPEAKER_NAMES, true);
        // A column at the bottom center, the newest subtitle at the bottom.
        let area = Decl::new()
            .key(AREA)
            .width(Length::Fraction(1.0))
            .height(Length::Fraction(1.0))
            .padding(48.0);
        let t = cx.texts();
        s.panel(area, |s| {
            s.panel(Decl::new().grow(1.0), |_| {});
            s.panel(Decl::new().key(ROW).row(), |s| {
                s.panel(Decl::new().grow(1.0), |_| {});
                s.panel(Decl::new().key(LIST).gap(8.0), |s| {
                    for line in &self.shown {
                        let subtitle = Decl::new()
                            .key(Key::Data(line.speaker))
                            .row()
                            .gap(12.0)
                            .padding(12.0);
                        s.panel(subtitle, |s| {
                            let back = Decl::new()
                                .key(BACK)
                                .at(0.0, 0.0)
                                .width(Length::Fraction(1.0))
                                .height(Length::Fraction(1.0))
                                .style(SUBTITLE_STYLE)
                                .opacity(backing);
                            s.panel(back, |_| {});
                            if names {
                                let name = speaker_name(t, world, "speaker", Some(line.speaker));
                                s.label_in(Decl::new().key(NAME), &name, &style);
                            }
                            let text = t.dialogue(&line.text, line.tag.as_deref(), &line.globals);
                            s.label_in(Decl::new().key(LINE), &text, &style);
                        });
                    }
                });
                s.panel(Decl::new().grow(1.0), |_| {});
            });
        });
    }
}

#[cfg(test)]
mod tests;
