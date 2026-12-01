//! Clip sets from content (ENG-ANIM, Animation logic; Streaming, hot reload, and failures):
//! the clips of the clip sets that animators play load as assets, and each set reaches the
//! [`Animation`] resource once its clips have loaded, and again whenever its entry or one of
//! its clips changes. The animators that play a set given again fit their cues to it in their
//! next playback: they keep their cues by name, a cue's time is clamped to its new clip's
//! length, and a cue the set no longer has is dropped.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_assets::{AssetRef, AssetState, Assets, OwningHandle};
use mudwright_ecs::{Entity, World};

use super::clip::Clip;
use super::clip_def::ClipSetDef;
use super::playback::Animator;
use super::systems::Animation;
use crate::models::MODEL_PRIORITY;
use crate::stream::Streaming;

/// Step 2's clip set work, after spawning and beside the world layer's models: requests the
/// clips of the content clip sets that animators play, at the priority of a run-time spawn's
/// mesh, and gives the [`Animation`] resource each set once none of its clips is loading. A
/// set whose entry or clips changed, as hot reload changes them, is given again once its new
/// clips have loaded; until then its animators play the set as it was. The clips of a set no
/// animator plays are released. A clip that failed plays as the clip placeholder.
#[derive(Default)]
pub struct ClipLoads {
    /// The content clip sets that animators play, by name.
    held: BTreeMap<Arc<str>, Held>,
}

/// A clip set in use.
struct Held {
    /// Its entry, as its clips were requested for.
    def: Arc<ClipSetDef>,
    /// The handle that keeps each of its clips loaded, by asset path; `None` for a path that
    /// isn't valid.
    handles: BTreeMap<Arc<str>, Option<OwningHandle>>,
    /// The clips the animation resource has the set with, once it has it; `None` for one that
    /// plays as the placeholder.
    given: Option<BTreeMap<Arc<str>, Option<Arc<Clip>>>>,
}

impl Held {
    /// Requests the clips of `def`.
    fn request(def: &Arc<ClipSetDef>, assets: &mut Assets) -> Self {
        let paths: BTreeSet<&Arc<str>> = def.cues.values().map(|c| &c.clip).collect();
        let handles = paths
            .into_iter()
            .map(|path| {
                let handle = match AssetRef::parse(path) {
                    Ok(r) => Some(assets.request(&r, MODEL_PRIORITY)),
                    Err(e) => {
                        log::error!(
                            "the clip set `{}` names the clip `{path}`, which isn't a valid \
                             asset path: {e}; it plays as the bind pose",
                            def.name
                        );
                        None
                    }
                };
                (Arc::clone(path), handle)
            })
            .collect();
        Self {
            def: Arc::clone(def),
            handles,
            given: None,
        }
    }

    /// Its clips as loaded, or `None` while one is still loading.
    fn loaded(&self, assets: &Assets) -> Option<BTreeMap<Arc<str>, Option<Arc<Clip>>>> {
        let mut out = BTreeMap::new();
        for (path, handle) in &self.handles {
            let clip = match handle {
                Some(h) if assets.state(h.id()) == AssetState::Loading => return None,
                Some(h) => assets.value(h.id()).and_then(|v| v.downcast::<Clip>().ok()),
                None => None,
            };
            out.insert(Arc::clone(path), clip);
        }
        Some(out)
    }
}

/// Whether two maps of loaded clips hold the same clips.
fn same(
    a: &BTreeMap<Arc<str>, Option<Arc<Clip>>>,
    b: &BTreeMap<Arc<str>, Option<Arc<Clip>>>,
) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((pa, ca), (pb, cb))| {
            pa == pb
                && match (ca, cb) {
                    (Some(ca), Some(cb)) => Arc::ptr_eq(ca, cb),
                    (None, None) => true,
                    _ => false,
                }
        })
}

impl ClipLoads {
    /// Nothing held yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests the clips of the content clip sets that animators play, gives the
    /// [`Animation`] resource each set whose clips loaded or changed, and has the animators
    /// that play it fit their cues to it in their next playback. A set content doesn't
    /// define, such as one a game gives from code, is left alone. Does nothing in a world
    /// without the animation resource.
    pub fn step(&mut self, world: &mut World, assets: &mut Assets, streaming: &Streaming) {
        if !world.contains_resource::<Animation>() {
            return;
        }
        let used: BTreeSet<Arc<str>> = world
            .query::<(Entity, &Animator)>()
            .map(|(_, a)| Arc::clone(&a.clip_set))
            .collect();
        self.held.retain(|name, _| used.contains(name));
        let mut given = Vec::new();
        for name in used {
            let Some(def) = streaming.definitions().clip_set(&name) else {
                self.held.remove(&name);
                continue;
            };
            match self.held.get_mut(&name) {
                Some(h) if Arc::ptr_eq(&h.def, def) => {}
                // Reloaded content that left the set as it was.
                Some(h) if *h.def == **def => h.def = Arc::clone(def),
                _ => {
                    self.held
                        .insert(Arc::clone(&name), Held::request(def, assets));
                }
            }
            let Some(held) = self.held.get_mut(&name) else {
                continue;
            };
            let Some(clips) = held.loaded(assets) else {
                continue;
            };
            if held.given.as_ref().is_some_and(|g| same(g, &clips)) {
                continue;
            }
            let set = held.def.clip_set(&mut |path| {
                clips
                    .get(path)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| Arc::new(Clip::placeholder(path)))
            });
            held.given = Some(clips);
            given.push(set);
        }
        if given.is_empty() {
            return;
        }
        let names: BTreeSet<Arc<str>> = given.iter().map(|s| Arc::clone(&s.name)).collect();
        {
            let mut anim = world.resource_mut::<Animation>();
            for set in given {
                anim.insert_clip_set(set);
            }
        }
        let animators: Vec<Entity> = world
            .query::<(Entity, &Animator)>()
            .filter(|(_, a)| names.contains(&a.clip_set))
            .map(|(e, _)| e)
            .collect();
        for e in animators {
            if let Some(mut a) = world.get_mut::<Animator>(e) {
                a.refit();
            }
        }
    }
}
