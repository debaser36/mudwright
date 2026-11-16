//! Unobserved NPCs meet ENG-GOAL-019: left alone for a full in-game day, each is where its
//! routine places it when the player first comes near.

use super::*;
use std::collections::BTreeMap;

use crate::npc::derive_any;

/// A second routine with other times, and a third whose plan a world variable overrides.
const MORE: &str = r#"[[vars]]
id = "world"
vars = { festival = false }

[[character]]
id = "baker"
name = "Baker"
body = "bodies/guard"

[[character.plans]]
id = "normal"
periods = [
  { at = "04:00", role = "post", activity = "stand" },
  { at = "13:00", role = "bed", activity = "sleep" },
]

[[character]]
id = "watch"
name = "Watch"
body = "bodies/guard"

[[character.plans]]
id = "festival"
when = "vars.world.festival"
periods = [{ at = "00:00", role = "fair", activity = "stand" }]

[[character.plans]]
id = "normal"
periods = [
  { at = "06:00", role = "post", activity = "stand" },
  { at = "22:00", role = "bed", activity = "sleep" },
]

"#;

const AREAS: [(&str, f32); 3] = [("home", 0.0), ("mid", 200.0), ("work", 400.0)];
const ROLE_SETS: [&str; 4] = [
    "{ post = \"work#post\", bed = \"home#bed\" }",
    "{ post = \"mid#well\", bed = \"home#bed\" }",
    "{ post = \"work#desk\", bed = \"mid#well\" }",
    "{ post = \"home#bed\", bed = \"work#post\" }",
];

/// The region with 20 routine NPCs spread over home, the hamlet, and work, and the watch.
fn town() -> (String, Vec<u64>, u64) {
    let mut content = region(&format!("{GUARD}{MORE}"), ROLES, "");
    let mut ids = Vec::new();
    for i in 0..20 {
        let (area, x) = AREAS[i % 3];
        let character = if i % 2 == 0 { "guard" } else { "baker" };
        let name = format!("n{i}");
        let npc = format!(
            "{{ id = \"{name}\", position = [{x}, 0, {}], defines = \"{character}\", roles = {} }}",
            3 + i,
            ROLE_SETS[i % 4]
        );
        let marker = match area {
            "home" => "{ id = \"bed\", position = [0, 0, 0] }",
            "mid" => "{ id = \"well\", position = [200, 0, 0] }",
            _ => "{ id = \"post\", position = [400, 0, 0] }",
        };
        content = content.replacen(marker, &format!("{marker}, {npc}"), 1);
        ids.push(placed_id(area, &name));
    }
    let watch = "{ id = \"w\", position = [0, 0, 30], defines = \"watch\", roles = { post = \"work#post\", bed = \"home#bed\", fair = \"mid#well\" } }";
    content = content.replacen(
        "{ id = \"bed\", position = [0, 0, 0] }",
        &format!("{{ id = \"bed\", position = [0, 0, 0] }}, {watch}"),
        1,
    );
    (content, ids, placed_id("home", "w"))
}

/// What an NPC is doing: whether it rests at its marker, and its activity there.
fn doing(s: &Sim, e: Entity) -> (bool, Option<String>) {
    let state = s.f.world.get::<RoutineState>(e).unwrap();
    (state.at_rest, state.activity.clone())
}

/// Where the routine places an NPC now, and what it does there.
fn routine_says(s: &Sim, id: u64) -> (Vec3, bool, Option<String>, String) {
    let d = derive_any(&s.f.world, &s.f.streaming, id).expect("a routine NPC");
    let entry = &s.f.streaming.table().sim.npcs[&id];
    let routine =
        s.f.streaming
            .definitions()
            .routine(&entry.character)
            .unwrap()
            .clone();
    let plan = &routine.plans[d.plan];
    let activity = d.at_rest.then(|| plan.periods[d.period].activity.clone());
    (d.position, d.at_rest, activity, plan.id.clone())
}

// req: ENG-SIM-041
#[test]
fn npcs_left_unobserved_for_a_day_are_where_their_routines_place_them_when_met() {
    let (content, npcs, watch) = town();
    let mut s = Sim::new(&content);
    s.f.world.resource_mut::<SimSettings>().radius = 10.0;
    // A day passes in 60 real seconds while the player is far from every area.
    set_clock_rate_hook(&s.f.world, 1440);
    s.set_time(5, 0);
    let mut x = -1000.0;
    let player = s.player(Vec3::new(x, 0.0, 0.0));
    s.f.update(x);
    s.f.settle();
    for tick in 0..3600 {
        if tick == 1800 {
            set_var(&mut s, "festival", true);
        }
        s.tick();
    }
    let all: Vec<u64> = npcs.iter().copied().chain([watch]).collect();
    assert!(
        all.iter()
            .all(|id| !matches!(s.f.streaming.resolve(*id), Resolved::Live(_))),
        "nobody was observed"
    );
    // The player rides through the town and back at 20 m/s, at a rate at which every walk
    // fits its period, as the cooker requires without a warning.
    set_clock_rate_hook(&s.f.world, 60);
    let mut walking = 0;
    let mut met: BTreeMap<u64, (Vec3, Vec3, String)> = BTreeMap::new();
    let (west, east) = (-100.0, 450.0);
    x = west;
    let mut dir = 1.0;
    for tick in 0..12_000 {
        x += dir * 20.0 / 60.0;
        if x >= east || x <= west {
            dir = -dir;
        }
        s.f.world.get_mut::<Transform>(player).unwrap().translation = Vec3::new(x, 0.0, 0.0);
        if tick % 15 == 0 {
            s.f.update(x);
            s.f.settle();
        }
        s.tick();
        let at = Vec3::new(x, 0.0, 0.0);
        for &id in &all {
            if met.contains_key(&id) {
                continue;
            }
            let Resolved::Live(e) = s.f.streaming.resolve(id) else {
                continue;
            };
            let p = s.f.world.get::<Transform>(e).unwrap().translation;
            if p.distance(at) > 20.0 {
                continue;
            }
            assert!(
                !s.f.world.has::<FullySimulated>(e),
                "{id:#x} was fully simulated before it was met"
            );
            let (want, at_rest, activity, plan) = routine_says(&s, id);
            assert!(
                p.distance(want) <= 2.0,
                "{id:#x} at {p:?}, its routine says {want:?}"
            );
            assert_eq!(doing(&s, e), (at_rest, activity), "{id:#x}");
            if !at_rest {
                walking += 1;
            }
            met.insert(id, (p, want, plan));
        }
        if met.len() == all.len() {
            break;
        }
    }
    let missed: Vec<String> = all
        .iter()
        .filter(|id| !met.contains_key(id))
        .map(|id| format!("{id:#x}"))
        .collect();
    assert!(missed.is_empty(), "never met: {missed:?}");
    eprintln!("met {} NPCs, {walking} of them walking", met.len());
    assert!((5..=15).contains(&walking), "{walking} met walking");
    // The watch is where the festival puts it, at the well.
    let (p, _, plan) = &met[&watch];
    assert_eq!(plan, "festival");
    assert!(p.distance(Vec3::new(200.0, 0.0, 0.0)) <= 2.0, "{p:?}");
}
