//! Activity props: a broom at the hand socket from the first tick of `enter` to the last tick
//! of `exit`, for an NPC that walks to its marker, one spawned there, and one loaded there,
//! with no entity of its own.

use mudwright_assets::AssetRef;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::Entity;
use mudwright_render::{Socket, bone_globals};

use super::activity_tests::{SIT, inn_with, npc, phase, set};
use super::save_tests::loaded_with;
use super::*;
use crate::models::ModelAsset;
use crate::npc::tests::Sim;

const BROOM: &str = "props/broom";

/// The patron's `sit`, which holds a broom in the hand while the patron sits.
fn sit() -> String {
    format!("{SIT}props = [{{ mesh = \"{BROOM}\", socket = \"hand\" }}]\n")
}

/// Where the hand socket sits on the right hand bone.
const GRIP: Vec3 = Vec3::new(-0.05, -0.03, 0.0);

/// The patron's clip set with the hand socket.
fn with_hand() -> ClipSet {
    set().with_socket(Socket {
        name: "hand".to_owned(),
        bone: "hand_r".to_owned(),
        translation: GRIP,
        rotation: Quat::IDENTITY,
    })
}

/// Where the hand socket of `e` is in its tick pose, in its model space.
fn hand(s: &Sim, e: Entity) -> Vec3 {
    let skeleton = &s.f.world.get::<AnimatedSkeleton>(e).unwrap().0;
    let pose = s.f.world.get::<TickPose>(e).unwrap().0.current.clone();
    let bone = skeleton
        .bones
        .iter()
        .position(|b| b.name == "hand_r")
        .unwrap();
    bone_globals(&skeleton.bones, &pose)[bone].transform_point3(GRIP)
}

/// Whether `e` holds the broom at its hand socket; it panics on a prop anywhere else.
fn broom_in_hand(s: &Sim, e: Entity) -> bool {
    let Some(props) = s.f.world.get::<ActivityProps>(e).map(|p| p.0.clone()) else {
        return false;
    };
    assert_eq!(props.len(), 1, "{props:?}");
    assert_eq!(&*props[0].mesh, BROOM);
    let (at, want) = (props[0].transform.translation, hand(s, e));
    assert!(
        at.distance(want) < 1e-4,
        "the broom at {at}, the hand at {want}"
    );
    true
}

/// Asserts that no entity is, or draws, a broom: the entity count is `count`, and no entity's
/// mesh is the broom's.
fn no_broom_entity(s: &Sim, count: usize) {
    assert_eq!(s.f.world.entity_count(), count);
    let brooms =
        s.f.world
            .query::<&ModelAsset>()
            .filter(|m| m.0.id() == AssetRef::parse(BROOM).unwrap().id())
            .count();
    assert_eq!(brooms, 0);
}

// req: ENG-ANIM-037
#[test]
fn the_broom_is_in_the_hand_from_the_first_tick_of_enter_to_the_last_tick_of_exit() {
    let mut s = inn_with(&sit(), true, (12, 0), with_hand());
    let (a, b) = (npc(&s, "a"), npc(&s, "b"));
    let count = s.f.world.entity_count();
    assert!(!broom_in_hand(&s, b));
    s.tick();
    // Spawned on its bench, the patron is in the loop with the broom in its first tick.
    assert_eq!(phase(&s, b), Some(ActivityPhase::Loop));
    assert!(broom_in_hand(&s, b));
    // The walker walks to its bench, sits, and at 06:00 stands up and walks off: it holds the
    // broom in exactly the ticks whose phase is `enter`, `loop`, or `exit`.
    let mut phases = vec![phase(&s, a)];
    for t in 0..16 * 60 {
        if t == 12 * 60 {
            s.set_time(6, 0);
        }
        s.tick();
        let now = phase(&s, a);
        let holds = matches!(
            now,
            Some(ActivityPhase::Enter | ActivityPhase::Loop | ActivityPhase::Exit)
        );
        assert_eq!(broom_in_hand(&s, a), holds, "tick {t} in {now:?}");
        if phases.last() != Some(&now) {
            phases.push(now);
        }
        no_broom_entity(&s, count);
    }
    use ActivityPhase::*;
    assert_eq!(
        phases,
        [None, Some(Align), Some(Enter), Some(Loop), Some(Exit), None]
    );
}

// req: ENG-ANIM-037
#[test]
fn an_npc_loaded_in_its_loop_has_the_broom_in_its_first_tick() {
    let mut s = inn_with(&sit(), true, (12, 0), with_hand());
    s.ticks(10);
    let b = npc(&s, "b");
    assert!(broom_in_hand(&s, b));
    let mut l = loaded_with(&s, &sit(), with_hand());
    let b = npc(&l, "b");
    // The props aren't saved: the first tick attaches them again.
    assert!(!l.f.world.has::<ActivityProps>(b));
    let count = l.f.world.entity_count();
    l.tick();
    assert_eq!(phase(&l, b), Some(ActivityPhase::Loop));
    assert!(broom_in_hand(&l, b));
    no_broom_entity(&l, count);
}
