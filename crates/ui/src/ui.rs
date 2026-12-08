//! The toolkit's frame: screens declare their widget trees in step 4, input in step 1 runs
//! against the previous frame's layout, and each screen keeps one focused widget (ENG-UI,
//! Toolkit model; Screens and focus; Navigation).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use mudwright_core::math::Vec2;
use mudwright_platform::{MouseButton, PointerEvent};

use crate::atlas::{GLYPH_PAGE_SIZE, GlyphAtlas, GlyphKey};
use crate::decl::Decl;
use crate::draw::{DrawList, DrawTexture, Quad};
use crate::font::{FontError, FontId};
use crate::id::{Key, WidgetId};
use crate::layout::Layouter;
use crate::nav::{self, Dir};
use crate::raster;
use crate::rect::Rect;
use crate::scale::Viewport;
use crate::text::{TextStyle, TextSystem};
use crate::theme::{self, Background, Look, Theme, WidgetKind, WidgetState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Panel,
    Button,
    /// Text: the index of its [`Label`] in the tree.
    Label(u32),
}

impl Kind {
    fn widget(self) -> WidgetKind {
        match self {
            Self::Panel => WidgetKind::Panel,
            Self::Button => WidgetKind::Button,
            Self::Label(_) => WidgetKind::Label,
        }
    }
}

/// A label's text and style.
#[derive(Debug, Clone)]
struct Label {
    text: String,
    style: TextStyle,
}

#[derive(Debug, Clone)]
struct Node {
    id: WidgetId,
    key: Key,
    parent: Option<u32>,
    /// One past the last node of its subtree: the tree is stored in pre-order.
    end: u32,
    kind: Kind,
    decl: Decl,
    /// A second widget with an ID already declared this frame: drawn, never focused.
    duplicate: bool,
}

impl Node {
    fn focusable(&self) -> bool {
        self.kind == Kind::Button && !self.duplicate
    }

    /// Its look in a state, from its style in the theme.
    fn look<'t>(&self, theme: &'t Theme, state: WidgetState) -> &'t Look {
        theme
            .style(self.kind.widget(), self.decl.style.as_deref())
            .look(state)
    }
}

/// One frame's widget tree of a screen and its layout.
#[derive(Debug, Default)]
struct Tree {
    nodes: Vec<Node>,
    rects: Vec<Rect>,
    index: HashMap<WidgetId, u32>,
    labels: Vec<Label>,
}

impl Tree {
    fn clear(&mut self) {
        self.nodes.clear();
        self.rects.clear();
        self.index.clear();
        self.labels.clear();
    }

    fn node(&self, i: u32) -> &Node {
        &self.nodes[i as usize]
    }

    fn rect(&self, i: u32) -> Rect {
        self.rects.get(i as usize).copied().unwrap_or_default()
    }

    fn focusable(&self, id: WidgetId) -> Option<u32> {
        self.index
            .get(&id)
            .copied()
            .filter(|&i| self.node(i).focusable())
    }

    fn all(&self) -> std::ops::Range<u32> {
        0..self.nodes.len() as u32
    }

    fn first_focusable(&self) -> Option<u32> {
        self.all().find(|&i| self.node(i).focusable())
    }

    /// The parent chain of node `i`, innermost first.
    fn ancestors(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::successors(self.node(i).parent, |&p| self.node(p).parent)
    }

    fn contains(&self, ancestor: u32, i: u32) -> bool {
        ancestor < i && i < self.node(ancestor).end
    }

    /// The node's keys from below the root down to it, for messages.
    fn path(&self, i: u32) -> String {
        let mut keys: Vec<String> = std::iter::once(i)
            .chain(self.ancestors(i))
            .filter(|&a| a != 0)
            .map(|a| self.node(a).key.to_string())
            .collect();
        keys.reverse();
        keys.join("/")
    }
}

/// State the toolkit keeps per widget ID across frames.
#[derive(Debug, Default, Clone, Copy)]
struct State {
    /// Confirm or a click activated the widget in step 1; its declaration reports it.
    activated: bool,
    /// For a focus group that remembers: the widget last focused in it.
    remembered: Option<WidgetId>,
    /// The state its look was last drawn in, the state before it, and the seconds since it
    /// changed, for transitions.
    look: Option<WidgetState>,
    look_from: Option<WidgetState>,
    look_age: f32,
}

#[derive(Debug)]
struct ScreenData {
    name: String,
    /// The last frame's tree and layout, which input runs against.
    shown: Tree,
    /// The tree being declared this frame.
    building: Tree,
    declared: bool,
    /// No frame has shown the screen yet.
    opened: bool,
    focused: Option<WidgetId>,
    pressed: Option<WidgetId>,
    states: HashMap<WidgetId, State>,
    duplicates: Vec<WidgetId>,
}

impl ScreenData {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            shown: Tree::default(),
            building: Tree::default(),
            declared: false,
            opened: true,
            focused: None,
            pressed: None,
            states: HashMap::new(),
            duplicates: Vec::new(),
        }
    }

    /// Focuses node `i` of `tree`, and remembers it in the focus groups around it.
    fn focus(&mut self, building: bool, i: u32) {
        let tree = if building {
            &self.building
        } else {
            &self.shown
        };
        let id = tree.node(i).id;
        self.focused = Some(id);
        for g in tree.ancestors(i) {
            if tree.node(g).decl.group.is_some_and(|g| g.remember) {
                self.states.entry(tree.node(g).id).or_default().remembered = Some(id);
            }
        }
    }

    /// After layout: keeps exactly one focused widget whenever one is focusable.
    fn settle_focus(&mut self) {
        let t = &self.building;
        let kept = self.focused.and_then(|id| t.focusable(id));
        let target = if kept.is_some() {
            kept
        } else if self.opened {
            t.all()
                .find(|&i| t.node(i).focusable() && t.node(i).decl.default_focus)
                .or_else(|| t.first_focusable())
        } else {
            let lost = self
                .focused
                .and_then(|id| self.shown.index.get(&id).copied())
                .map(|i| self.shown.rect(i).center());
            match lost {
                Some(c) => t.all().filter(|&i| t.node(i).focusable()).min_by(|&a, &b| {
                    let da = t.rect(a).center().distance_squared(c);
                    let db = t.rect(b).center().distance_squared(c);
                    da.total_cmp(&db)
                }),
                None => t.first_focusable(),
            }
        };
        match target {
            Some(i) => self.focus(true, i),
            None => self.focused = None,
        }
    }

    /// Where a navigate input in `dir` moves focus from node `cur` of the shown tree.
    fn nav_target(&self, cur: u32, dir: Dir) -> Option<u32> {
        let t = &self.shown;
        if let Some(to) = t.node(cur).decl.neighbors[dir.index()]
            && let Some(i) = t.focusable(to)
        {
            return Some(i);
        }
        let from = t.rect(cur);
        let candidates = |r: std::ops::Range<u32>| {
            r.filter(move |&i| i != cur && t.node(i).focusable())
                .map(|i| (i, t.rect(i)))
        };
        let mut found = None;
        for g in t.ancestors(cur) {
            let Some(group) = t.node(g).decl.group else {
                continue;
            };
            let inside = g + 1..t.node(g).end;
            found = nav::best(dir, &from, candidates(inside.clone()));
            if found.is_none() && group.wrap {
                let from = nav::wrapped(dir, &from, &t.rect(g));
                found = nav::best(dir, &from, candidates(inside));
            }
            if found.is_some() {
                break;
            }
        }
        let found = found.or_else(|| nav::best(dir, &from, candidates(t.all())))?;
        let entered = t
            .ancestors(found)
            .filter(|&g| t.node(g).decl.group.is_some_and(|g| g.remember) && !t.contains(g, cur))
            .last();
        if let Some(g) = entered
            && let Some(r) = self.states.get(&t.node(g).id).and_then(|s| s.remembered)
            && let Some(i) = t.focusable(r)
            && t.contains(g, i)
        {
            return Some(i);
        }
        Some(found)
    }

    /// The topmost focusable widget of the shown tree under `p`, in UI units.
    fn hit(&self, p: Vec2) -> Option<u32> {
        let t = &self.shown;
        t.all()
            .rev()
            .find(|&i| t.node(i).focusable() && t.rect(i).contains(p))
    }

    /// Activates node `i` of the shown tree, which was in `state`, unless it is disabled, and
    /// reports its look's activation sound.
    fn activate(&mut self, i: u32, state: WidgetState, theme: &Theme, sounds: &mut Vec<String>) {
        let node = self.shown.node(i);
        if !node.decl.disabled {
            self.states.entry(node.id).or_default().activated = true;
            sounds.extend(node.look(theme, state).activate_sound.clone());
        }
    }

    /// Reports the focus sound of the widget focused since `before`, if focus moved.
    fn focus_moved(&self, before: Option<WidgetId>, theme: &Theme, sounds: &mut Vec<String>) {
        if self.focused == before {
            return;
        }
        if let Some(i) = self.focused.and_then(|id| self.shown.focusable(id)) {
            let state = self.state(&self.shown, i);
            let node = self.shown.node(i);
            sounds.extend(node.look(theme, state).focus_sound.clone());
        }
    }

    /// What each node of the tree being built draws: its look in its state, part way through
    /// a running transition from the state before, which `dt` seconds advance.
    fn looks(&mut self, theme: &Theme, dt: f32) -> Vec<Drawn> {
        let mut out = Vec::with_capacity(self.building.nodes.len());
        for i in self.building.all() {
            let state = self.state(&self.building, i);
            let node = self.building.node(i);
            let to = node.look(theme, state);
            if node.duplicate {
                out.push(Drawn::of(to));
                continue;
            }
            let st = self.states.entry(node.id).or_default();
            match st.look {
                Some(prev) if prev != state => {
                    st.look_from = Some(prev);
                    st.look = Some(state);
                    st.look_age = 0.0;
                }
                Some(_) => st.look_age += dt,
                None => st.look = Some(state),
            }
            let running = st
                .look_from
                .and_then(|from| theme.transition(from, state).map(|t| (from, t)))
                .filter(|(_, t)| st.look_age < t.duration);
            out.push(match running {
                Some((from, t)) => {
                    let progress = t.easing.apply(st.look_age / t.duration);
                    Drawn::of(node.look(theme, from)).blend(&Drawn::of(to), progress)
                }
                None => Drawn::of(to),
            });
        }
        out
    }

    /// The state node `i` of `tree` is drawn in.
    fn state(&self, tree: &Tree, i: u32) -> WidgetState {
        let node = tree.node(i);
        if node.decl.disabled {
            WidgetState::Disabled
        } else if node.focusable() && self.pressed == Some(node.id) {
            WidgetState::Pressed
        } else if node.focusable() && self.focused == Some(node.id) {
            WidgetState::Focused
        } else {
            WidgetState::Normal
        }
    }
}

/// What a widget's declaration reports back to the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Response {
    /// The widget's ID.
    pub id: WidgetId,
    /// The widget holds its screen's focus.
    pub focused: bool,
    /// Confirm or a click activated the widget since its last declaration.
    pub activated: bool,
}

/// The UI toolkit: the state of every open screen across frames.
#[derive(Debug)]
pub struct Ui {
    screens: Vec<ScreenData>,
    viewport: Viewport,
    /// The scale of the shown layout, which pointer input is mapped through.
    shown_scale: f32,
    cursor_visible: bool,
    layouter: Layouter,
    text: TextSystem,
    atlas: GlyphAtlas,
    draw: DrawList,
    theme: Theme,
    built_in_font: Option<FontId>,
    sounds: Vec<String>,
    /// Real seconds since the previous frame, for transitions.
    frame_time: f32,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Ui {
    /// A toolkit with no screens open, the built-in font registered, and the built-in theme.
    pub fn new() -> Self {
        let viewport = Viewport::new(1920, 1080);
        let mut text = TextSystem::new();
        let built_in_font = match text.fonts.add_static(theme::BUILT_IN_FONT) {
            Ok(id) => Some(id),
            Err(e) => {
                log::error!("the built-in font can't be used: {e}");
                None
            }
        };
        Self {
            screens: Vec::new(),
            viewport,
            shown_scale: viewport.scale(),
            cursor_visible: true,
            layouter: Layouter::new(),
            text,
            atlas: GlyphAtlas::new(),
            draw: DrawList::default(),
            theme: Theme::built_in(built_in_font),
            built_in_font,
            sounds: Vec::new(),
            frame_time: 0.0,
        }
    }

    /// Registers a TrueType or OpenType font for text styles to name.
    pub fn add_font(&mut self, bytes: Vec<u8>) -> Result<FontId, FontError> {
        self.text.fonts.add(bytes)
    }

    /// The built-in font, with Latin, Cyrillic, and Greek glyphs: the last fallback of text.
    pub fn built_in_font(&self) -> Option<FontId> {
        self.built_in_font
    }

    /// Makes `theme` the theme of every screen from the next frame drawn. Widget state, such as
    /// focus, is kept: it is keyed by widget ID, not by style (ENG-UI-022).
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    /// The theme in use.
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Sets the real seconds since the previous frame, which transitions run on.
    pub fn set_frame_time(&mut self, seconds: f32) {
        self.frame_time = seconds.max(0.0);
    }

    /// Takes the sound events that this frame's input in step 1 reported, in order: a focus
    /// sound when input moved focus, and an activation sound when it activated a widget. A
    /// higher layer plays them after step 1; [`Ui::begin_frame`] drops those not taken.
    pub fn take_sounds(&mut self) -> Vec<String> {
        std::mem::take(&mut self.sounds)
    }

    fn screen(&self, name: &str) -> Option<&ScreenData> {
        self.screens.iter().find(|s| s.name == name)
    }

    fn screen_mut(&mut self, name: &str) -> Option<&mut ScreenData> {
        self.screens.iter_mut().find(|s| s.name == name)
    }

    /// Starts step 4's declarations, in a window of this size.
    pub fn begin_frame(&mut self, viewport: Viewport) {
        self.viewport = viewport;
        self.sounds.clear();
        for s in &mut self.screens {
            s.declared = false;
        }
    }

    /// Declares one screen's widget tree for this frame. Screens are declared from the bottom
    /// of the stack up; a screen not declared in a frame is closed, and its state dropped.
    pub fn declare(&mut self, screen: &str, body: impl FnOnce(&mut Screen<'_>)) {
        let i = match self.screens.iter().position(|s| s.name == screen) {
            Some(i) => i,
            None => {
                self.screens.push(ScreenData::new(screen));
                self.screens.len() - 1
            }
        };
        let data = &mut self.screens[i];
        if data.declared {
            log::error!("screen `{screen}` was declared twice in one frame; the second is ignored");
            return;
        }
        data.declared = true;
        let id = WidgetId::root(screen);
        data.building.index.insert(id, 0);
        data.building.nodes.push(Node {
            id,
            key: Key::Name(""),
            parent: None,
            end: 1,
            kind: Kind::Panel,
            decl: Decl::new(),
            duplicate: false,
        });
        let mut root = Screen {
            data: &mut *data,
            theme: &self.theme,
            parent: 0,
            next_index: 0,
        };
        body(&mut root);
        let end = data.building.nodes.len() as u32;
        data.building.nodes[0].end = end;
    }

    /// Ends step 4: lays out every declared screen, settles its focus, and produces the draw
    /// list.
    pub fn end_frame(&mut self) {
        self.screens.retain(|s| s.declared);
        let size = self.viewport.size_units();
        let scale = self.viewport.scale();
        self.draw.quads.clear();
        for s in &mut self.screens {
            let tree = &s.building;
            let text = &mut self.text;
            let nodes = tree
                .nodes
                .iter()
                .map(|n| (n.parent, &n.decl, matches!(n.kind, Kind::Label(_))));
            let measure = |i: u32, wrap: Option<f32>| {
                let Kind::Label(l) = tree.node(i).kind else {
                    return Vec2::ZERO;
                };
                let label = &tree.labels[l as usize];
                let width = wrap.map(|w| w * scale);
                text.shape(&label.text, &label.style, width, scale).size / scale
            };
            let rects = match self.layouter.layout(size, nodes, measure) {
                Ok(rects) => rects,
                Err(e) => {
                    log::error!("screen `{}`: layout failed: {e}", s.name);
                    vec![Rect::default(); s.building.nodes.len()]
                }
            };
            s.building.rects = rects;
            s.settle_focus();
            let index = &s.building.index;
            s.states.retain(|id, _| index.contains_key(id));
            if s.pressed.is_some_and(|id| !index.contains_key(&id)) {
                s.pressed = None;
            }
            let looks = s.looks(&self.theme, self.frame_time);
            let tree = &s.building;
            draw_tree(
                tree,
                &looks,
                &self.theme,
                scale,
                text,
                &mut self.atlas,
                &mut self.draw,
            );
            std::mem::swap(&mut s.shown, &mut s.building);
            s.building.clear();
            s.duplicates.clear();
            s.opened = false;
        }
        self.text.end_frame();
        self.atlas.end_frame();
        self.shown_scale = scale;
    }

    /// The draw list of the last frame's screens.
    pub fn draw_list(&self) -> &DrawList {
        &self.draw
    }

    /// The glyph atlas's pages: [`crate::GLYPH_PAGE_SIZE`] squared texels of coverage each.
    pub fn glyph_pages(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        self.atlas.pages()
    }

    #[cfg(test)]
    pub(crate) fn atlas(&self) -> &GlyphAtlas {
        &self.atlas
    }

    /// Texts shaped in the last frame rather than taken from the layout cache (ENG-UI-021).
    pub fn texts_shaped(&self) -> u32 {
        self.text.shaped_last_frame()
    }

    /// A navigate input in step 1, +y up: moves the screen's focus in its dominant direction
    /// (ENG-UI-007, ENG-UI-045), and hides the cursor.
    pub fn navigate(&mut self, screen: &str, input: Vec2) {
        let Some(dir) = Dir::of(input) else {
            return;
        };
        self.cursor_visible = false;
        let Some(s) = self.screens.iter_mut().find(|s| s.name == screen) else {
            return;
        };
        let before = s.focused;
        let cur = s.focused.and_then(|id| s.shown.focusable(id));
        let target = match cur {
            Some(cur) => s.nav_target(cur, dir),
            None => s.shown.first_focusable(),
        };
        if let Some(i) = target {
            s.focus(false, i);
        }
        s.focus_moved(before, &self.theme, &mut self.sounds);
    }

    /// A confirm input in step 1: activates the focused widget unless it is disabled, and
    /// hides the cursor.
    pub fn confirm(&mut self, screen: &str) {
        self.cursor_visible = false;
        let Some(s) = self.screens.iter_mut().find(|s| s.name == screen) else {
            return;
        };
        if let Some(i) = s.focused.and_then(|id| s.shown.focusable(id)) {
            let state = s.state(&s.shown, i);
            s.activate(i, state, &self.theme, &mut self.sounds);
        }
    }

    /// Pointer input in step 1, in physical pixels: shows the cursor, focuses the hovered
    /// widget, and activates a widget the left button was pressed and released on.
    pub fn pointer(&mut self, screen: &str, event: &PointerEvent) {
        self.cursor_visible = true;
        let scale = self.shown_scale;
        let Some(s) = self.screens.iter_mut().find(|s| s.name == screen) else {
            return;
        };
        let before = s.focused;
        match *event {
            PointerEvent::Moved(p) => {
                if let Some(i) = s.hit(p / scale) {
                    s.focus(false, i);
                }
            }
            PointerEvent::Button {
                button: MouseButton::Left,
                down,
                position,
            } => {
                let hit = s.hit(position / scale);
                let hit_id = hit.map(|i| s.shown.node(i).id);
                if down {
                    s.pressed = hit_id;
                    if let Some(i) = hit {
                        s.focus(false, i);
                    }
                } else if let Some(i) = hit
                    && s.pressed == hit_id
                {
                    let state = s.state(&s.shown, i);
                    s.pressed = None;
                    s.activate(i, state, &self.theme, &mut self.sounds);
                } else {
                    s.pressed = None;
                }
            }
            PointerEvent::Button { .. } | PointerEvent::Wheel(_) => {}
        }
        s.focus_moved(before, &self.theme, &mut self.sounds);
    }

    /// Focuses a focusable widget of the screen's shown layout; false if there is none with
    /// this ID.
    pub fn set_focus(&mut self, screen: &str, id: WidgetId) -> bool {
        let Some(s) = self.screen_mut(screen) else {
            return false;
        };
        match s.shown.focusable(id) {
            Some(i) => {
                s.focus(false, i);
                true
            }
            None => false,
        }
    }

    /// The screen's focused widget.
    pub fn focused(&self, screen: &str) -> Option<WidgetId> {
        self.screen(screen).and_then(|s| s.focused)
    }

    /// Whether the OS cursor should show: after pointer input, not after navigate or confirm.
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    /// Physical pixels per UI unit in the shown layout.
    pub fn scale(&self) -> f32 {
        self.shown_scale
    }

    /// A widget's rectangle in the shown layout, in UI units.
    pub fn rect(&self, screen: &str, id: WidgetId) -> Option<Rect> {
        let s = self.screen(screen)?;
        s.shown.index.get(&id).map(|&i| s.shown.rect(i))
    }

    /// A widget's rectangle in the shown layout, in physical pixels.
    pub fn rect_px(&self, screen: &str, id: WidgetId) -> Option<Rect> {
        self.rect(screen, id).map(|r| r.scaled(self.shown_scale))
    }
}

/// A screen's declaration in progress, positioned in one container.
#[derive(Debug)]
pub struct Screen<'a> {
    data: &'a mut ScreenData,
    theme: &'a Theme,
    parent: u32,
    next_index: u32,
}

impl Screen<'_> {
    /// The screen's name.
    pub fn name(&self) -> &str {
        &self.data.name
    }

    /// The ID of the container the next widget goes into.
    pub fn parent_id(&self) -> WidgetId {
        self.data.building.node(self.parent).id
    }

    fn push(&mut self, kind: Kind, mut decl: Decl) -> u32 {
        let key = decl.key.take().unwrap_or(Key::Index(self.next_index));
        decl.padding += self
            .theme
            .style(kind.widget(), decl.style.as_deref())
            .look(WidgetState::Normal)
            .padding;
        self.next_index += 1;
        let id = self.parent_id().child(key);
        let tree = &mut self.data.building;
        let i = tree.nodes.len() as u32;
        let duplicate = match tree.index.entry(id) {
            Entry::Occupied(_) => true,
            Entry::Vacant(v) => {
                v.insert(i);
                false
            }
        };
        tree.nodes.push(Node {
            id,
            key,
            parent: Some(self.parent),
            end: i + 1,
            kind,
            decl,
            duplicate,
        });
        if duplicate && !self.data.duplicates.contains(&id) {
            self.data.duplicates.push(id);
            if cfg!(debug_assertions) {
                log::error!(
                    "screen `{}`: two widgets have the ID `{}` in one frame; the second is \
                     drawn but takes no input",
                    self.data.name,
                    tree.path(i)
                );
            }
        }
        i
    }

    /// A box that holds other widgets, declared by `body`.
    pub fn panel(&mut self, decl: Decl, body: impl FnOnce(&mut Screen<'_>)) -> WidgetId {
        let i = self.push(Kind::Panel, decl);
        let mut inner = Screen {
            data: &mut *self.data,
            theme: self.theme,
            parent: i,
            next_index: 0,
        };
        body(&mut inner);
        let tree = &mut self.data.building;
        let end = tree.nodes.len() as u32;
        tree.nodes[i as usize].end = end;
        tree.nodes[i as usize].id
    }

    /// A label: text in the text style its look names, wrapped at the label's width.
    pub fn label(&mut self, decl: Decl, text: &str) -> WidgetId {
        let state = if decl.disabled {
            WidgetState::Disabled
        } else {
            WidgetState::Normal
        };
        let theme = self.theme;
        let look = theme
            .style(WidgetKind::Label, decl.style.as_deref())
            .look(state);
        self.label_in(decl, text, theme.text_style(look))
    }

    /// A label in a text style of its own rather than its look's.
    pub fn label_in(&mut self, decl: Decl, text: &str, style: &TextStyle) -> WidgetId {
        let tree = &mut self.data.building;
        let l = tree.labels.len() as u32;
        tree.labels.push(Label {
            text: text.to_owned(),
            style: style.clone(),
        });
        let i = self.push(Kind::Label(l), decl);
        self.data.building.node(i).id
    }

    /// A button.
    pub fn button(&mut self, decl: Decl) -> Response {
        let i = self.push(Kind::Button, decl);
        let node = self.data.building.node(i);
        let id = node.id;
        if node.duplicate {
            return Response {
                id,
                focused: false,
                activated: false,
            };
        }
        let disabled = node.decl.disabled;
        let activated = self
            .data
            .states
            .get_mut(&id)
            .is_some_and(|s| std::mem::take(&mut s.activated));
        Response {
            id,
            focused: self.data.focused == Some(id),
            activated: activated && !disabled,
        }
    }
}

/// What a look draws, which transitions blend.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drawn {
    background: Background,
    border: Option<theme::Border>,
}

impl Drawn {
    fn of(look: &Look) -> Self {
        Self {
            background: look.background,
            border: look.border,
        }
    }

    /// `self` blended toward `to` by `t` from 0 to 1: colors and widths in between, anything
    /// else switches to `to`'s.
    fn blend(&self, to: &Self, t: f32) -> Self {
        let mix = |a: [u8; 4], b: [u8; 4]| {
            std::array::from_fn(|k| (a[k] as f32 + (b[k] as f32 - a[k] as f32) * t).round() as u8)
        };
        let background = match (self.background, to.background) {
            (Background::Color(a), Background::Color(b)) => Background::Color(mix(a, b)),
            (_, b) => b,
        };
        let border = match (self.border, to.border) {
            (Some(a), Some(b)) => Some(theme::Border {
                width: a.width + (b.width - a.width) * t,
                color: mix(a.color, b.color),
            }),
            (_, b) => b,
        };
        Self { background, border }
    }
}

/// Draws a laid-out tree in pre-order: each widget's background and border, then a label's
/// text, so children cover their parents.
fn draw_tree(
    tree: &Tree,
    looks: &[Drawn],
    theme: &Theme,
    scale: f32,
    text: &mut TextSystem,
    atlas: &mut GlyphAtlas,
    out: &mut DrawList,
) {
    // The root is the screen itself, not a widget, and draws nothing.
    for i in 1..tree.nodes.len() {
        let rect = tree.rect(i as u32).scaled(scale);
        if let Some(d) = looks.get(i) {
            draw_look(d, rect, theme, scale, out);
        }
        if let Kind::Label(l) = tree.nodes[i].kind {
            draw_label(&tree.labels[l as usize], rect, scale, text, atlas, out);
        }
    }
}

fn solid(out: &mut DrawList, min: Vec2, max: Vec2, color: [u8; 4]) {
    if max.x > min.x && max.y > min.y && color[3] > 0 {
        out.quads.push(Quad {
            rect: Rect { min, max },
            uv: Rect::default(),
            texture: DrawTexture::None,
            color,
        });
    }
}

/// Draws a look's background and border over `rect`, in physical pixels.
fn draw_look(d: &Drawn, rect: Rect, theme: &Theme, scale: f32, out: &mut DrawList) {
    let (min, max) = (rect.min.round(), rect.max.round());
    match d.background {
        Background::None => {}
        Background::Color(c) => solid(out, min, max, c),
        Background::Image { image, insets } => {
            let size = theme
                .images
                .get(image as usize)
                .map_or([1, 1], |i| i.size)
                .map(|s| s.max(1) as f32);
            // Column and row edges: on screen in pixels, and in the image from 0 to 1.
            let xs = [
                min.x,
                (min.x + insets[0] * scale).round(),
                (max.x - insets[2] * scale).round(),
                max.x,
            ];
            let ys = [
                min.y,
                (min.y + insets[1] * scale).round(),
                (max.y - insets[3] * scale).round(),
                max.y,
            ];
            let us = [0.0, insets[0] / size[0], 1.0 - insets[2] / size[0], 1.0];
            let vs = [0.0, insets[1] / size[1], 1.0 - insets[3] / size[1], 1.0];
            for row in 0..3 {
                for col in 0..3 {
                    if xs[col + 1] <= xs[col] || ys[row + 1] <= ys[row] {
                        continue;
                    }
                    out.quads.push(Quad {
                        rect: Rect {
                            min: Vec2::new(xs[col], ys[row]),
                            max: Vec2::new(xs[col + 1], ys[row + 1]),
                        },
                        uv: Rect {
                            min: Vec2::new(us[col], vs[row]),
                            max: Vec2::new(us[col + 1], vs[row + 1]),
                        },
                        texture: DrawTexture::Image(image),
                        color: [255; 4],
                    });
                }
            }
        }
    }
    if let Some(b) = d.border {
        let w = (b.width * scale).round().max(1.0);
        solid(out, min, Vec2::new(max.x, min.y + w), b.color);
        solid(out, Vec2::new(min.x, max.y - w), max, b.color);
        let (top, bottom) = (min.y + w, max.y - w);
        solid(
            out,
            Vec2::new(min.x, top),
            Vec2::new(min.x + w, bottom),
            b.color,
        );
        solid(
            out,
            Vec2::new(max.x - w, top),
            Vec2::new(max.x, bottom),
            b.color,
        );
    }
}

/// Draws a label's text over `rect`, in physical pixels: each glyph from the atlas, and each
/// placeholder box as four edges.
fn draw_label(
    label: &Label,
    rect: Rect,
    scale: f32,
    text: &mut TextSystem,
    atlas: &mut GlyphAtlas,
    out: &mut DrawList,
) {
    let page = GLYPH_PAGE_SIZE as f32;
    // A hair over the laid-out width, so text measured to fit doesn't wrap again.
    let width = rect.size().x + 1e-3;
    let shaped = text.shape(&label.text, &label.style, Some(width), scale);
    let origin = rect.min.round();
    let color = label.style.color;
    for g in &shaped.glyphs {
        let key = GlyphKey::new(g.font, g.glyph, shaped.font_px);
        let fonts = &text.fonts;
        let raster = || raster::rasterize(&fonts.font_ref(g.font)?, g.glyph, key.size_px());
        let Some(p) = atlas.get(key, raster) else {
            continue;
        };
        let size = Vec2::new(p.size[0] as f32, p.size[1] as f32);
        let texel = Vec2::new(p.texel[0] as f32, p.texel[1] as f32);
        out.quads.push(Quad {
            rect: Rect::new((origin + g.pen + p.offset).round(), size),
            uv: Rect::new(texel / page, size / page),
            texture: DrawTexture::GlyphPage(p.page),
            color,
        });
    }
    let t = (shaped.font_px / 16.0).round().max(1.0);
    for b in &shaped.boxes {
        let (min, max) = ((origin + b.min).round(), (origin + b.max).round());
        solid(out, min, Vec2::new(max.x, min.y + t), color);
        solid(out, Vec2::new(min.x, max.y - t), max, color);
        solid(
            out,
            Vec2::new(min.x, min.y + t),
            Vec2::new(min.x + t, max.y - t),
            color,
        );
        solid(
            out,
            Vec2::new(max.x - t, min.y + t),
            Vec2::new(max.x, max.y - t),
            color,
        );
    }
}
