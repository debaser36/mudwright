//! What a frame draws, decided at the start of render-extract (ENG-ARCH, Frame sequence,
//! step 5; ENG-LOOP, Hold), and ENG-GOAL's unloaded-area check over the frames submitted.

use mudwright_render::{Scene, TERRAIN_UPLOAD_CAP_LOADING, TERRAIN_UPLOAD_CAP_OTHER};

use crate::session::Session;
use crate::states::{StateId, States};

/// What a frame draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameView {
    /// Nothing: the window is hidden, so render draws and submits nothing (ENG-PLAT-007).
    Hidden,
    /// The active screens without world geometry; with `fade`, over the Hold state's fade or
    /// indicator, because the state is Hold or the surroundings the player needs are missing.
    Screens {
        /// Whether the Hold state's fade or indicator is drawn beneath the screens.
        fade: bool,
    },
    /// The world beneath the active screens.
    World,
}

impl FrameView {
    /// Whether the frame draws world geometry.
    pub fn draws_world(self) -> bool {
        self == Self::World
    }
}

impl Session {
    /// The start of render-extract: in every state with a world present except Edit, the Hold
    /// check runs again and gives the surroundings reading its value (ENG-LOOP, Hold), and the
    /// scene's terrain uploads get the state's cap (ENG-TER, Uploads). Returns what the frame
    /// draws; the state doesn't change (ENG-LOOP-053).
    pub fn begin_extract(&mut self, states: &mut States, hidden: bool) -> FrameView {
        let state = states.current();
        if let Some(mut scene) = self.world.try_resource_mut::<Scene>() {
            scene.terrain_upload_cap = if [StateId::LOADING, StateId::HOLD].contains(&state) {
                TERRAIN_UPLOAD_CAP_LOADING
            } else {
                TERRAIN_UPLOAD_CAP_OTHER
            };
        }
        let present = self.regions().is_some();
        let mut missing = false;
        if present && state != StateId::EDIT {
            missing = self.hold_check().is_some();
            states.set_surroundings_missing(missing);
        }
        if hidden {
            FrameView::Hidden
        } else if !present {
            FrameView::Screens { fade: false }
        } else if state == StateId::HOLD || missing {
            FrameView::Screens { fade: true }
        } else {
            FrameView::World
        }
    }
}

/// ENG-GOAL's unloaded-area check, a test hook: it counts the submitted frames that draw world
/// geometry outside Edit while the surroundings the player needs aren't loaded, so that what
/// they show around the player is missing or left over from an area that unloaded.
#[derive(Debug, Default)]
pub struct UnloadedAreaCheck {
    checked: u64,
    counted: u64,
}

impl UnloadedAreaCheck {
    /// Checks a frame of `view` in the current state as it is submitted; a hidden frame submits
    /// nothing.
    pub fn submitted(&mut self, session: &Session, states: &States, view: FrameView) {
        if view == FrameView::Hidden {
            return;
        }
        self.checked += 1;
        let state = states.current();
        if view.draws_world()
            && state != StateId::EDIT
            && session.regions().is_some()
            && !session.surroundings_loaded()
        {
            self.counted += 1;
            log::error!(
                "unloaded-area check: a frame in {} drew the world while the surroundings the player needs weren't loaded",
                states.name(state)
            );
        }
    }

    /// The submitted frames checked.
    pub fn checked(&self) -> u64 {
        self.checked
    }

    /// The frames counted.
    pub fn counted(&self) -> u64 {
        self.counted
    }
}
