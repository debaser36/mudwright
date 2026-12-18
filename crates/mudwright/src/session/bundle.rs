//! A bug report bundle's save (ENG-DIAG, Bug reports): requested like any save, serialized
//! at the save point, and kept in memory for the bundle, never in a slot or the save list
//! (ENG-DIAG-009).

use mudwright_core::bugreport::BundleSave;
use mudwright_world::{Listing, SaveFile, SaveKind, capture_shared, encode_body, encode_save};

use super::{Session, schema_of};
use crate::states::{StateId, States};

/// The file name of the bundle's save inside its `save` folder.
pub const BUNDLE_SAVE_NAME: &str = "world";

/// Where the bundle's save is: not asked for, waiting for the save point, or done.
#[derive(Debug, Default)]
pub(super) enum BundleState {
    #[default]
    Idle,
    Pending,
    Done(BundleSave),
}

impl Session {
    /// Asks for a save of the world for a bug report bundle. It ignores the game's rules for
    /// when saving is allowed and is serialized at the next save point, like any save; it is
    /// kept in memory, so no slot, file, or save list changes. Without a world, in Edit, or
    /// after Exit is entered, the bundle gets none at once, with the reason.
    pub fn request_bundle_save(&mut self, states: &States) {
        let state = states.current();
        let without = if self.regions.is_none() || self.pending_load {
            Some("no world is present")
        } else if state == StateId::EDIT {
            Some("bundles hold no save in Edit")
        } else if state == StateId::EXIT || self.exiting {
            Some("the game is exiting")
        } else if self.saves.is_none() {
            Some("saving isn't enabled")
        } else {
            None
        };
        self.bundle = match without {
            Some(why) => BundleState::Done(BundleSave::Without(why.to_owned())),
            None => BundleState::Pending,
        };
    }

    /// Whether the bundle's save waits for the save point.
    pub fn bundle_save_pending(&self) -> bool {
        matches!(self.bundle, BundleState::Pending)
    }

    /// The bundle's save once it is serialized, or why the bundle has none; `None` while it
    /// waits or when none was asked for.
    pub fn take_bundle_save(&mut self) -> Option<BundleSave> {
        match std::mem::take(&mut self.bundle) {
            BundleState::Done(save) => Some(save),
            other => {
                self.bundle = other;
                None
            }
        }
    }

    /// At the save point, or before the world unloads: the pending bundle save is captured
    /// and encoded on the main thread, as a save file of its own.
    pub(super) fn serialize_bundle(&mut self) {
        if !self.bundle_save_pending() {
            return;
        }
        let (Some(regions), Some((setup, _))) = (self.regions.as_ref(), self.saves.as_ref()) else {
            return;
        };
        let state = capture_shared(
            &self.world,
            regions.streaming(),
            regions.region(),
            regions.streaming().counter(),
        )
        .into_state();
        let schema = schema_of(&self.world);
        let made_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let result = encode_body(&state, &schema).map(|body| {
            let file = SaveFile {
                game_id: setup.build.game_id.clone(),
                save_version: setup.build.save_version,
                listing: Listing {
                    playthrough: self.playthrough,
                    kind: SaveKind::Manual,
                    sequence: 0,
                    made_at,
                    played: self.clock.as_secs(),
                    build: format!(
                        "{} save version {}",
                        setup.build.game_id, setup.build.save_version
                    ),
                    game_value: Vec::new(),
                    thumbnail: None,
                },
                mods: setup.mods.clone(),
                schema,
                body,
            };
            encode_save(&file).0
        });
        self.bundle = BundleState::Done(match result {
            Ok(bytes) => BundleSave::Save {
                name: BUNDLE_SAVE_NAME.to_owned(),
                bytes,
            },
            Err(e) => {
                log::warn!("the bug report's save wasn't serialized: {}", e.detail);
                BundleSave::Without(format!("the save failed: {}", e.detail))
            }
        });
    }

    /// Before the world unloads: serialized if the surroundings are loaded, else dropped.
    pub(super) fn bundle_before_unload(&mut self, loaded: bool) {
        if loaded {
            self.serialize_bundle();
        } else {
            self.bundle_dropped("the world unloaded before its surroundings loaded");
        }
    }

    /// A pending bundle save that can't be serialized any more: the bundle says why.
    pub(super) fn bundle_dropped(&mut self, why: &str) {
        if self.bundle_save_pending() {
            self.bundle = BundleState::Done(BundleSave::Without(why.to_owned()));
        }
    }
}
