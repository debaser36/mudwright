//! Activity props (ENG-ANIM, Activities): the meshes an activity attaches to the NPC's sockets
//! while its phase is `enter`, `loop` (with its variations), or `exit`. They have no entity of
//! their own: every tick after the pose system, [`PROPS`] keeps each NPC's [`ActivityProps`]
//! in step with its activity and its tick pose, the world layer's models load their meshes,
//! and render-extract draws them at the NPC's drawn transform.

use std::sync::Arc;

use mudwright_ecs::{Entity, Transform, World};

use super::activity::{Activity, ActivityPhase};
use super::systems::Animation;
use super::worn::socket_transform;
use crate::npc::RoutineState;
use crate::stream::Streaming;

/// The tick system that attaches activity props, after [`super::WORN`].
pub const PROPS: &str = "animation_props";

/// A prop at its socket.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldProp {
    /// The mesh's asset path.
    pub mesh: Arc<str>,
    /// The socket it sits at.
    pub socket: Arc<str>,
    /// Its transform relative to the NPC in this tick's pose.
    pub transform: Transform,
    /// Its transform in the previous tick's pose, which render-extract blends from; this
    /// tick's in the tick it was attached.
    pub previous: Transform,
}

/// The props of the activity an NPC does, at their sockets. Transient: [`PROPS`] sets it
/// while the NPC's phase is `enter`, `loop`, or `exit`, and takes it away otherwise
/// (ENG-ANIM-037). A prop whose NPC has no skeleton isn't shown.
#[derive(Clone, Debug, PartialEq)]
pub struct ActivityProps(pub Vec<HeldProp>);

/// Whether an NPC in `phase` holds its activity's props.
fn holds(phase: ActivityPhase) -> bool {
    !matches!(phase, ActivityPhase::Align)
}

/// The props system: attaches the props of each NPC's activity in the phases that hold them,
/// at their sockets in its tick pose, and takes them away in the others.
pub(super) fn props(world: &mut World) {
    let Some(defs) = world
        .try_resource::<Streaming>()
        .map(|s| Arc::clone(s.definitions()))
    else {
        return;
    };
    let doing: Vec<(Entity, Option<Arc<Activity>>)> = world
        .query::<(Entity, &RoutineState)>()
        .map(|(e, state)| {
            let def = state
                .doing
                .as_ref()
                .filter(|d| holds(d.phase))
                .and_then(|d| defs.activity(&d.activity))
                .filter(|def| !def.props.is_empty())
                .cloned();
            (e, def)
        })
        .collect();
    let mut placed: Vec<(Entity, Vec<HeldProp>)> = Vec::new();
    {
        let Some(mut anim) = world.try_resource_mut::<Animation>() else {
            return;
        };
        for (e, def) in doing {
            let Some(def) = def else {
                placed.push((e, Vec::new()));
                continue;
            };
            let old = world.get::<ActivityProps>(e);
            let held = def
                .props
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    let at = socket_transform(world, &mut anim, e, &p.socket)?;
                    let before = old
                        .as_ref()
                        .and_then(|o| o.0.get(i))
                        .filter(|h| *h.mesh == *p.mesh && *h.socket == *p.socket);
                    Some(HeldProp {
                        mesh: before.map_or_else(|| Arc::from(p.mesh.as_str()), |h| h.mesh.clone()),
                        socket: before
                            .map_or_else(|| Arc::from(p.socket.as_str()), |h| h.socket.clone()),
                        transform: at,
                        previous: before.map_or(at, |h| h.transform),
                    })
                })
                .collect();
            placed.push((e, held));
        }
    }
    // NPCs that lost their routine let go of their props too.
    let orphans: Vec<Entity> = world
        .query::<(Entity, &ActivityProps)>()
        .map(|(e, _)| e)
        .filter(|&e| !world.has::<RoutineState>(e))
        .collect();
    placed.extend(orphans.into_iter().map(|e| (e, Vec::new())));
    for (e, held) in placed {
        if held.is_empty() {
            if world.has::<ActivityProps>(e) {
                world.remove::<ActivityProps>(e);
            }
        } else if let Some(mut own) = world.get_mut::<ActivityProps>(e) {
            if own.0 != held {
                own.0 = held;
            }
        } else {
            world.insert(e, ActivityProps(held));
        }
    }
}
