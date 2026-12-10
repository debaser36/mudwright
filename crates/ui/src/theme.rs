//! Themes (ENG-UI, Themes): named text styles, a style per widget kind and name with a look for
//! each widget state, transitions, and the plain built-in theme. A higher layer resolves a
//! `theme` content entry into a [`Theme`], so shared values and asset paths are resolved by
//! then.

use std::collections::HashMap;

use crate::font::FontId;
use crate::text::TextStyle;

/// The built-in font: Source Sans 3 Regular, under the SIL Open Font License (`fonts/OFL.txt`).
pub(crate) const BUILT_IN_FONT: &[u8] = include_bytes!("../fonts/SourceSans3-Regular.ttf");

/// The widget kinds a theme styles (ENG-UI, Toolkit model).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WidgetKind {
    /// A box that holds other widgets.
    Panel,
    /// Text.
    Label,
    /// A texture or a preview view.
    Image,
    /// A button.
    Button,
    /// An on-off switch.
    Toggle,
    /// A value along a range.
    Slider,
    /// A value stepped through a list with left and right.
    Cycle,
    /// Editable text.
    TextField,
    /// A scrolled box.
    ScrollArea,
    /// Rows.
    List,
    /// Cells.
    Grid,
    /// A hint shown near the focused widget.
    Tooltip,
    /// An action's binding glyph.
    InputPrompt,
}

impl WidgetKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 13] = [
        Self::Panel,
        Self::Label,
        Self::Image,
        Self::Button,
        Self::Toggle,
        Self::Slider,
        Self::Cycle,
        Self::TextField,
        Self::ScrollArea,
        Self::List,
        Self::Grid,
        Self::Tooltip,
        Self::InputPrompt,
    ];

    /// The kind's name in a theme entry.
    pub fn name(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Label => "label",
            Self::Image => "image",
            Self::Button => "button",
            Self::Toggle => "toggle",
            Self::Slider => "slider",
            Self::Cycle => "cycle",
            Self::TextField => "text_field",
            Self::ScrollArea => "scroll_area",
            Self::List => "list",
            Self::Grid => "grid",
            Self::Tooltip => "tooltip",
            Self::InputPrompt => "input_prompt",
        }
    }

    /// The kind with this name in a theme entry.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// The states a widget's look depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WidgetState {
    /// None of the others.
    Normal,
    /// It holds its screen's focus.
    Focused,
    /// The pointer pressed it and hasn't been released yet.
    Pressed,
    /// It can be focused but not activated (ENG-UI-023).
    Disabled,
}

impl WidgetState {
    /// Every state, in declaration order.
    pub const ALL: [Self; 4] = [Self::Normal, Self::Focused, Self::Pressed, Self::Disabled];

    /// The state's name in a theme entry.
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Focused => "focused",
            Self::Pressed => "pressed",
            Self::Disabled => "disabled",
        }
    }

    /// The state with this name in a theme entry.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// What a look draws behind its widget.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Background {
    /// Nothing.
    #[default]
    None,
    /// One color, premultiplied RGBA in sRGB encoding.
    Color([u8; 4]),
    /// A nine-slice image: its index in [`Theme::images`], and its insets left, top, right,
    /// and bottom in texels, which keep their size in UI units while the middle stretches.
    Image {
        /// The image's index in [`Theme::images`].
        image: u32,
        /// The insets, in texels drawn as UI units.
        insets: [f32; 4],
    },
}

/// A frame drawn inside a widget's edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    /// Its width in UI units.
    pub width: f32,
    /// Premultiplied RGBA in sRGB encoding.
    pub color: [u8; 4],
}

/// How a widget looks in one state.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Look {
    /// What is drawn behind the widget.
    pub background: Background,
    /// The frame inside its edge.
    pub border: Option<Border>,
    /// Padding in UI units, added to the declaration's. Layout takes it from the normal look,
    /// so a change of state never moves anything.
    pub padding: f32,
    /// The name of the text style of the widget's text.
    pub text: Option<String>,
    /// The sound event played when input focuses the widget (ADR-0026).
    pub focus_sound: Option<String>,
    /// The sound event played when the widget is activated.
    pub activate_sound: Option<String>,
}

const EMPTY_LOOK: Look = Look {
    background: Background::None,
    border: None,
    padding: 0.0,
    text: None,
    focus_sound: None,
    activate_sound: None,
};

/// A named style of one widget kind: a look per state.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WidgetStyle {
    /// The looks, by [`WidgetState`] in declaration order.
    pub looks: [Look; 4],
}

static EMPTY_STYLE: WidgetStyle = WidgetStyle {
    looks: [EMPTY_LOOK; 4],
};

impl WidgetStyle {
    /// A style with the same look in every state.
    pub fn uniform(look: Look) -> Self {
        Self {
            looks: [look.clone(), look.clone(), look.clone(), look],
        }
    }

    /// The look of a state.
    pub fn look(&self, state: WidgetState) -> &Look {
        &self.looks[state as usize]
    }
}

/// How a transition's progress is eased.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Easing {
    /// Constant speed.
    #[default]
    Linear,
    /// Slow, then fast.
    EaseIn,
    /// Fast, then slow.
    EaseOut,
    /// Slow at both ends.
    EaseInOut,
}

impl Easing {
    /// Every easing.
    pub const ALL: [Self; 4] = [Self::Linear, Self::EaseIn, Self::EaseOut, Self::EaseInOut];

    /// The easing's name in a theme entry.
    pub fn name(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::EaseIn => "ease_in",
            Self::EaseOut => "ease_out",
            Self::EaseInOut => "ease_in_out",
        }
    }

    /// The easing with this name in a theme entry.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == name)
    }

    /// The eased progress of a linear progress `t` from 0 to 1.
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t,
            Self::EaseOut => t * (2.0 - t),
            Self::EaseInOut => t * t * (3.0 - 2.0 * t),
        }
    }
}

/// The change of a widget's look from one state's to another's, over real frame time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    /// The state left.
    pub from: WidgetState,
    /// The state entered.
    pub to: WidgetState,
    /// Its duration in seconds.
    pub duration: f32,
    /// Its easing.
    pub easing: Easing,
}

/// An image a theme names: its logical path and its size in texels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeImage {
    /// Its logical path, which the draw list's conversion resolves.
    pub path: String,
    /// Its width and height in texels.
    pub size: [u32; 2],
}

/// A theme resolved for the toolkit.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// The text styles by name.
    pub text_styles: HashMap<String, TextStyle>,
    styles: [HashMap<String, WidgetStyle>; 13],
    /// The transitions between looks.
    pub transitions: Vec<Transition>,
    /// The images its backgrounds name.
    pub images: Vec<ThemeImage>,
    /// The text style of a look that names none.
    pub fallback_text: TextStyle,
}

impl Theme {
    /// A theme with no styles, whose text falls back to this style.
    pub fn new(fallback_text: TextStyle) -> Self {
        Self {
            text_styles: HashMap::new(),
            styles: Default::default(),
            transitions: Vec::new(),
            images: Vec::new(),
            fallback_text,
        }
    }

    /// Sets the style of a widget kind with this name.
    pub fn set_style(&mut self, kind: WidgetKind, name: &str, style: WidgetStyle) {
        self.styles[kind as usize].insert(name.to_owned(), style);
    }

    /// The style of a widget kind with this name, or the kind's `default` style for `None` or
    /// a name the theme lacks.
    pub fn style(&self, kind: WidgetKind, name: Option<&str>) -> &WidgetStyle {
        let styles = &self.styles[kind as usize];
        name.and_then(|n| styles.get(n))
            .or_else(|| styles.get("default"))
            .unwrap_or(&EMPTY_STYLE)
    }

    /// The text style a look names, or the fallback.
    pub fn text_style(&self, look: &Look) -> &TextStyle {
        look.text
            .as_deref()
            .and_then(|n| self.text_styles.get(n))
            .unwrap_or(&self.fallback_text)
    }

    /// The transition from one state's look to another's.
    pub fn transition(&self, from: WidgetState, to: WidgetState) -> Option<&Transition> {
        self.transitions
            .iter()
            .find(|t| t.from == from && t.to == to)
    }

    /// The plain built-in theme (ENG-UI-025): light text in the built-in font, and buttons
    /// and other controls as gray boxes whose border lights up on focus.
    pub fn built_in(font: Option<FontId>) -> Self {
        let fonts: Vec<FontId> = font.into_iter().collect();
        let body = TextStyle {
            color: [230, 230, 230, 255],
            ..TextStyle::new(fonts.clone(), 24.0)
        };
        let mut theme = Self::new(body.clone());
        theme.text_styles.insert("body".to_owned(), body);
        theme.text_styles.insert(
            "dim".to_owned(),
            TextStyle {
                color: [140, 140, 140, 255],
                ..TextStyle::new(fonts.clone(), 24.0)
            },
        );
        theme.text_styles.insert(
            "heading".to_owned(),
            TextStyle {
                color: [240, 240, 240, 255],
                ..TextStyle::new(fonts.clone(), 36.0)
            },
        );
        theme.text_styles.insert(
            "subtitle".to_owned(),
            TextStyle {
                color: [245, 245, 245, 255],
                ..TextStyle::new(fonts, 36.0)
            },
        );
        let control = |bg: [u8; 4], border: [u8; 4], text: &str| Look {
            background: Background::Color(bg),
            border: Some(Border {
                width: 2.0,
                color: border,
            }),
            padding: 8.0,
            text: Some(text.to_owned()),
            ..Look::default()
        };
        let controls = WidgetStyle {
            looks: [
                control([58, 58, 58, 255], [90, 90, 90, 255], "body"),
                control([74, 74, 74, 255], [224, 176, 64, 255], "body"),
                control([42, 42, 42, 255], [224, 176, 64, 255], "body"),
                control([40, 40, 40, 255], [58, 58, 58, 255], "dim"),
            ],
        };
        let text = |name: &str| Look {
            text: Some(name.to_owned()),
            ..Look::default()
        };
        for kind in WidgetKind::ALL {
            let style = match kind {
                WidgetKind::Button
                | WidgetKind::Toggle
                | WidgetKind::Slider
                | WidgetKind::Cycle
                | WidgetKind::TextField => controls.clone(),
                WidgetKind::Tooltip => WidgetStyle::uniform(Look {
                    background: Background::Color([20, 20, 20, 240]),
                    padding: 6.0,
                    ..text("body")
                }),
                _ => WidgetStyle {
                    looks: [text("body"), text("body"), text("body"), text("dim")],
                },
            };
            theme.set_style(kind, "default", style);
        }
        theme.set_style(
            WidgetKind::Panel,
            "box",
            WidgetStyle::uniform(Look {
                background: Background::Color([24, 24, 24, 235]),
                border: Some(Border {
                    width: 2.0,
                    color: [70, 70, 70, 255],
                }),
                padding: 16.0,
                ..text("body")
            }),
        );
        theme.set_style(
            WidgetKind::Label,
            "heading",
            WidgetStyle::uniform(text("heading")),
        );
        // A subtitle's backing, which the subtitle screen fades by the player's background
        // opacity setting.
        theme.set_style(
            WidgetKind::Panel,
            "subtitle",
            WidgetStyle::uniform(Look {
                background: Background::Color([0, 0, 0, 255]),
                ..Look::default()
            }),
        );
        theme
    }
}
