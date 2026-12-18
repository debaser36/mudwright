use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_assets::{AssetId, CookedAsset, step2};
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, World};
use mudwright_physics::{NavPath, Pose, Shape, TileBuild};

use super::*;
use crate::ids::placed_id;
use crate::physics::BodyCollision;
use crate::physics::scenery::tests::{PLAY, ROCKS, model, models, physical, pump, shape, tick};
use crate::stream::AreaStage;
use crate::testkit::Fixture;

/// The bound ENG-PHYS-045 gives for paths to follow a change.
const FOLLOW: Duration = Duration::from_secs(2);

/// The rock and the slab, and a wall: 1 × 3 × 22 m along Z, standing on its position.
fn assets() -> Vec<CookedAsset> {
    let wall = shape(
        Pose::at(Vec3::new(0.0, 1.5, 0.0)),
        Shape::Box {
            half_extents: Vec3::new(0.5, 1.5, 11.0),
        },
    );
    let mut all = models();
    all.extend(model("models/wall", wall));
    all
}

fn item(p: Vec3, asset: &str) -> String {
    format!(
        "{{ position = [{}, {}, {}], asset = \"models/{asset}\" }}",
        p.x, p.y, p.z
    )
}

fn place(id: &str, extra: &str, scenery: &[String], entities: &str) -> String {
    format!(
        "[[place]]\nid = \"{id}\"\nregion = \"vale\"\n{extra}scenery = [{}]\nentities = [{entities}]\n\n",
        scenery.join(", ")
    )
}

fn spawn_player(f: &mut Fixture, at: Vec3) -> Entity {
    let e = f.world.spawn();
    f.world
        .insert(e, mudwright_ecs::Transform::from_translation(at));
    f.world.insert(e, Player);
    e
}

/// One frame of step 2 as Play runs it: worker results, spawning, then navigation.
fn frame(f: &mut Fixture) {
    step2(&mut f.pool, &mut f.assets);
    f.streaming.step(&mut f.world, &f.assets, PLAY);
    step_navigation(&mut f.world, &f.streaming, &mut f.pool, PLAY);
}

/// Runs frames until `done` holds after one, waiting for a job between frames rather than
/// spinning.
fn until(f: &mut Fixture, mut done: impl FnMut(&mut Fixture) -> bool) {
    for _ in 0..10_000 {
        frame(f);
        if done(f) {
            return;
        }
        if f.pool.pending() > 0 {
            f.pool.wait_for_results(1);
        }
    }
    panic!("never done");
}

/// Whether every wanted tile is built from its current inputs and no build runs.
fn settled(world: &World) -> bool {
    let p = world.resource::<Physics>();
    p.nav.building() == 0 && p.nav.is_current()
}

fn path(world: &World, from: Vec3, to: Vec3) -> Option<NavPath> {
    let mut p = world.resource_mut::<Physics>();
    p.world.find_path(from, to).filter(|p| p.complete)
}

/// Whether any point of the path, sampled every 5 cm, lies over the XZ rectangle.
fn crosses(path: &NavPath, min: [f32; 2], max: [f32; 2]) -> bool {
    path.points.windows(2).any(|pair| {
        let n = ((pair[1] - pair[0]).length() / 0.05).ceil().max(1.0) as usize;
        (0..=n).any(|i| {
            let p = pair[0].lerp(pair[1], i as f32 / n as f32);
            p.x > min[0] && p.x < max[0] && p.z > min[1] && p.z < max[1]
        })
    })
}

/// A quarry: 3,000 rocks in rows of 60, 2 m apart from the origin, on 12 slabs of ground,
/// with a wall along Z at x 60, z 101–123, north of the rocks.
fn quarry() -> String {
    let mut scenery: Vec<String> = (0..ROCKS)
        .map(|i| {
            let p = Vec3::new((i % 60) as f32 * 2.0, 0.0, (i / 60) as f32 * 2.0);
            item(p, "rock")
        })
        .collect();
    for x in [20.0, 60.0, 100.0] {
        for z in [20.0, 60.0, 100.0, 140.0] {
            scenery.push(item(Vec3::new(x, 0.0, z), "slab"));
        }
    }
    scenery.push(item(Vec3::new(60.0, 0.0, 112.0), "wall"));
    place("quarry", "", &scenery, "")
}

// req: ENG-PHYS-062, ENG-PHYS-045
#[test]
fn an_area_spawning_over_tiles_costs_one_build_each_and_shows_its_walls_from_the_first() {
    let (mut f, _) = physical(&quarry(), assets());
    let at = Vec3::new(60.5, 0.0, 112.0);
    spawn_player(&mut f, at);
    f.world.resource_mut::<Physics>().nav.record_builds();
    f.update(0.0);
    pump(&mut f);
    // The two nearest tiles start building; the area starts spawning before their results
    // apply. The step gathers without a time slice, so a loaded machine gathers both too.
    step_navigation(&mut f.world, &f.streaming, &mut f.pool, Slice::Unlimited);
    assert_eq!(f.world.resource::<Physics>().nav.building(), 2);
    f.streaming.step(&mut f.world, &f.assets, PLAY);
    assert_eq!(f.stage("quarry"), Some(AreaStage::Spawning));

    let mut log: Vec<(TileBuild, bool)> = Vec::new();
    let mut spawning = 1;
    until(&mut f, |f| {
        let loaded = f.stage("quarry") == Some(AreaStage::Loaded);
        spawning += usize::from(!loaded);
        let builds = f.world.resource_mut::<Physics>().nav.take_builds();
        log.extend(builds.into_iter().map(|b| (b, loaded)));
        // Once loaded, every tile the navmesh shows comes from a build after loading.
        let shown: Vec<TileCoord> = f.world.resource::<Physics>().world.tiles().collect();
        for c in shown {
            assert!(
                log.iter()
                    .any(|(b, after)| b.coord == c && b.added && *after),
                "tile {c:?} shown without the area's walls"
            );
        }
        loaded && settled(&f.world)
    });
    assert!(spawning > 1, "inserted over several frames");
    // The builds that ran as spawning started were discarded.
    let nearest = [TileCoord { x: 2, z: 4 }, TileCoord { x: 1, z: 4 }];
    for c in nearest {
        let first = log.iter().find(|(b, _)| b.coord == c).unwrap();
        assert!(!first.0.added, "{first:?}");
    }
    // Every wanted tile lies under the area, and each was built exactly once into the
    // navmesh, after the area counted as loaded.
    let tiles: Vec<TileCoord> = f.world.resource::<Physics>().nav.tiles().collect();
    assert_eq!(tiles.len(), 25);
    let mut added: BTreeMap<TileCoord, usize> = BTreeMap::new();
    for (b, after) in &log {
        if b.added {
            assert!(after, "{b:?} added while spawning");
            *added.entry(b.coord).or_default() += 1;
        }
    }
    assert_eq!(added.keys().copied().collect::<Vec<_>>(), tiles);
    assert!(added.values().all(|&n| n == 1), "{added:?}");
    // No path crosses the wall: west of it to east of it goes around an end.
    let (a, b) = (Vec3::new(55.0, 0.0, 112.0), Vec3::new(65.0, 0.0, 112.0));
    let p = path(&f.world, a, b).unwrap();
    assert!(!crosses(&p, [59.5, 101.0], [60.5, 123.0]), "{p:?}");
}

/// A yard: ground, a wall across it along Z at x 12–13 with a 2 m gap at z 9–11, and a static
/// barricade entity in the gap.
const YARD_WEST: Vec3 = Vec3::new(4.0, 0.0, 10.0);
const YARD_EAST: Vec3 = Vec3::new(21.0, 0.0, 10.0);

fn yard() -> String {
    let scenery = [
        item(Vec3::new(13.0, 0.0, 13.0), "slab"),
        item(Vec3::new(12.5, 0.0, -2.0), "wall"),
        item(Vec3::new(12.5, 0.0, 22.0), "wall"),
    ];
    let barricade =
        "{ id = \"barricade\", position = [12.5, 0, 10], components = { static_body = {} } }";
    place("yard", "", &scenery, barricade)
}

/// The barricade's collision: a 1 × 2 × 2 m box standing on its position.
fn barricade() -> BodyCollision {
    let parts = vec![(
        Pose::at(Vec3::new(0.0, 1.0, 0.0)),
        Shape::Box {
            half_extents: Vec3::new(0.5, 1.0, 1.0),
        },
    )];
    BodyCollision {
        asset: AssetId::of("models/barricade#collision"),
        parts: Arc::from(parts),
        surface: None,
    }
}

// req: ENG-PHYS-045
#[test]
fn destroying_a_static_barricade_rebuilds_its_tile_and_paths_pass_the_gap_within_2_s() {
    let (mut f, mut schedule) = physical(&yard(), assets());
    spawn_player(&mut f, Vec3::new(12.8, 0.0, 12.8));
    f.update(0.0);
    until(&mut f, |f| f.stage("yard") == Some(AreaStage::Loaded));
    let id = placed_id("yard", "barricade");
    let e = f.streaming.entities[&id];
    f.world.insert(e, barricade());
    // Sync in gives it its static body, which tiles build around.
    tick(&mut f, &mut schedule);
    until(&mut f, |f| settled(&f.world));
    assert!(path(&f.world, YARD_WEST, YARD_EAST).is_none());
    f.world.resource_mut::<Physics>().nav.record_builds();

    // What an effect destroying it does; Sync in removes its body in the next tick.
    let destroyed = Instant::now();
    f.streaming.destroy(&mut f.world, id);
    tick(&mut f, &mut schedule);
    until(&mut f, |f| {
        path(&f.world, YARD_WEST, YARD_EAST).is_some_and(|p| crosses(&p, [12.0, 9.0], [13.0, 11.0]))
    });
    assert!(destroyed.elapsed() <= FOLLOW, "{:?}", destroyed.elapsed());
    let rebuilt: BTreeSet<TileCoord> = f
        .world
        .resource_mut::<Physics>()
        .nav
        .take_builds()
        .iter()
        .map(|b| b.coord)
        .collect();
    assert_eq!(rebuilt, BTreeSet::from([TileCoord { x: 0, z: 0 }]));
}

/// The ground of a village, always there, and the village's wall, which the burned variant
/// replaces with another: the village's wall leaves a gap north of z 15, the burned one's south
/// of z 11.
fn village() -> String {
    let ground = place(
        "fields",
        "",
        &[item(Vec3::new(13.0, 0.0, 13.0), "slab")],
        "",
    );
    let intact = place(
        "village",
        "when = 'not vars.world.burned'\n",
        &[item(Vec3::new(12.5, 0.0, 4.0), "wall")],
        "",
    );
    let burned = place(
        "village_burned",
        "when = 'vars.world.burned'\n",
        &[item(Vec3::new(12.5, 0.0, 22.0), "wall")],
        "",
    );
    format!("{ground}{intact}{burned}[[vars]]\nid = \"world\"\nvars = {{ burned = false }}\n")
}

/// Evaluates the areas' conditions against a world whose `vars.world.burned` is set.
fn holds(burned: bool) -> impl Fn(&mudwright_content::CompiledCondition) -> bool {
    let mut world = World::new();
    let mut vars = crate::effects::WorldVars::default();
    vars.0.insert(
        "vars.world.burned".to_owned(),
        mudwright_content::RunValue::Bool(burned),
    );
    world.insert_resource(vars);
    let fns = crate::effects::LogicFns::default();
    move |c| crate::effects::condition_holds(&world, &fns, c)
}

// req: ENG-PHYS-022
#[test]
fn after_a_refresh_swaps_a_village_for_its_burned_variant_paths_follow_only_the_new_walls() {
    let (mut f, _) = physical(&village(), assets());
    f.streaming.check_conditions(&holds(false));
    spawn_player(&mut f, Vec3::new(12.8, 0.0, 12.8));
    f.update(0.0);
    until(&mut f, |f| {
        f.stage("village") == Some(AreaStage::Loaded) && settled(&f.world)
    });
    let p = path(&f.world, YARD_WEST, YARD_EAST).unwrap();
    assert!(!crosses(&p, [12.0, -7.0], [13.0, 15.0]), "{p:?}");
    assert!(crosses(&p, [12.0, 15.0], [13.0, 33.0]), "{p:?}");

    f.streaming
        .refresh(&holds(true), &mut f.assets, &mut f.pool, &f.places);
    until(&mut f, |f| {
        f.stage("village").is_none()
            && f.stage("village_burned") == Some(AreaStage::Loaded)
            && settled(&f.world)
    });
    let p = path(&f.world, YARD_WEST, YARD_EAST).unwrap();
    assert!(!crosses(&p, [12.0, 11.0], [13.0, 33.0]), "{p:?}");
    // Through where the village's wall stood.
    assert!(crosses(&p, [12.0, -7.0], [13.0, 11.0]), "{p:?}");
}
