use mudwright_core::math::Vec3;

use crate::clock::set_clock_rate_hook;
use crate::ids::placed_id;
use crate::npc::tests::Sim;
use crate::sim::tests::{GUARD, region};
use crate::stream::Resolved;

const ROLES: &str = "{ post = \"work#post\", bed = \"bed\", desk = \"work#desk\" }";
const DESK: Vec3 = Vec3::new(400.0, 0.0, 5.0);

/// The guard's routine with its day period at the desk instead of the post.
fn at_desk() -> String {
    GUARD.replace("role = \"post\"", "role = \"desk\"")
}

fn guard() -> u64 {
    placed_id("home", "g")
}

fn is_live(s: &Sim, id: u64) -> bool {
    matches!(s.f.streaming.resolve(id), Resolved::Live(_))
}

// req: ENG-SIM-034
#[test]
fn editing_a_live_npcs_current_period_sends_it_to_the_new_marker() {
    // A routine edit, and a `roles` edit that binds its role elsewhere.
    let rebound = "{ post = \"work#desk\", bed = \"bed\", desk = \"work#desk\" }";
    for edited in [region(&at_desk(), ROLES, ""), region(GUARD, rebound, "")] {
        let mut s = Sim::new(&region(GUARD, ROLES, ""));
        s.set_time(12, 0);
        s.f.update(400.0);
        s.f.settle();
        let g = guard();
        s.ticks(30);
        assert_eq!(s.at(g), Vec3::new(400.0, 0.0, 0.0), "at its post");
        s.reload(&edited);
        // Within 2 s it is on its way to the desk, 5 m off.
        s.ticks(120);
        let p = s.at(g);
        assert!(p.distance(DESK) < 4.0, "{p:?}");
        s.ticks(600);
        assert_eq!(s.at(g), DESK);
    }
}

// req: ENG-SIM-034
#[test]
fn an_unloaded_npc_spawns_where_the_changed_routine_places_it() {
    let mut s = Sim::new(&region(GUARD, ROLES, ""));
    s.set_time(12, 0);
    s.f.update(0.0);
    s.f.settle();
    let g = guard();
    assert!(!is_live(&s, g), "at work, unloaded");
    s.reload(&region(&at_desk(), ROLES, ""));
    s.f.update(400.0);
    s.f.settle();
    assert_eq!(s.at(g), DESK);
}

// req: ENG-SIM-034
#[test]
fn binding_a_role_to_a_marker_in_a_loaded_area_lists_the_npc_and_it_arrives() {
    let farmer = |roles: &str| {
        region(GUARD, ROLES, "").replace(
            "{ id = \"barn\", position = [3000, 0, 0] }",
            &format!(
                "{{ id = \"barn\", position = [3000, 0, 0] }}, {{ id = \"f\", position = [3000, 0, 1], defines = \"guard\", roles = {roles} }}"
            ),
        )
    };
    let mut s = Sim::new(&farmer("{ post = \"barn\", bed = \"barn\" }"));
    // At 1 clock second per real second, a walk from the farm ends long before 11:00.
    s.set_time(11, 0);
    set_clock_rate_hook(&s.f.world, 1);
    s.f.update(400.0);
    s.f.settle();
    let f = placed_id("farm", "f");
    let listed = |s: &Sim| s.f.streaming.table().areas["work"].visitors.contains(&f);
    assert!(!listed(&s));
    s.ticks(10);
    assert!(!is_live(&s, f));
    s.reload(&farmer("{ post = \"work#desk\", bed = \"barn\" }"));
    assert!(listed(&s));
    s.ticks(10);
    assert!(is_live(&s, f), "it arrives");
    assert_eq!(s.at(f), DESK);
}
