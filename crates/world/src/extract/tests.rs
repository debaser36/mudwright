use mudwright_ecs::{Schedule, add_transform_propagation};
use mudwright_render::{MeshInfo, Sphere};

use super::*;

/// A world with the extract systems, frames run as the frame sequence runs them.
struct Sim {
    s: Schedule,
    w: World,
    mesh: MeshHandle,
}

impl Sim {
    fn new() -> Self {
        let mut w = World::new();
        register_extract(&mut w);
        w.end_startup();
        let mesh = w.resource_mut::<Scene>().add_mesh(MeshInfo {
            bounds: Sphere {
                center: Vec3::ZERO,
                radius: 1.0,
            },
            levels: 1,
            parts: 1,
            uv_density: 1.0,
        });
        let mut b = ScheduleBuilder::new();
        add_transform_propagation(&mut b);
        add_extract_systems(&mut b);
        let s = b.build(&mut w);
        Self { s, w, mesh }
    }

    fn spawn(&mut self, x: f32, parent: Option<Entity>) -> Entity {
        let e = self.w.spawn();
        self.w.insert(e, at(x));
        if let Some(p) = parent {
            self.w.attach(e, p);
        }
        self.w.insert(e, Model::new(self.mesh));
        e
    }

    fn tick(&mut self, during: impl FnOnce(&mut World)) {
        self.w.copy_previous_transforms();
        self.s.run_phase(&mut self.w, Phase::PreTick);
        during(&mut self.w);
        self.s.run_phase(&mut self.w, Phase::Tick);
        self.s.run_phase(&mut self.w, Phase::PostTick);
    }

    fn extract(&mut self, factor: f32) {
        self.w.resource_mut::<Scene>().interpolation = factor;
        self.s.run_phase(&mut self.w, Phase::RenderExtract);
    }

    fn drawn_x(&self, e: Entity) -> Option<f32> {
        let h = self.w.resource::<Extracted>().instance(e)?;
        let scene = self.w.resource::<Scene>();
        scene.instance(h).map(|i| i.transform.translation.x)
    }

    fn visited(&self) -> usize {
        self.w.resource::<Extracted>().visited_last()
    }
}

fn at(x: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, 0.0, 0.0))
}

fn move_by(w: &mut World, e: Entity, dx: f32) {
    let mut t = w.get_mut::<Transform>(e).unwrap();
    t.translation.x += dx;
}

// req: ENG-REN-027
#[test]
fn unchanged_entities_cost_no_extraction_work() {
    let mut sim = Sim::new();
    let still: Vec<Entity> = (0..10_000).map(|i| sim.spawn(i as f32, None)).collect();
    let mover = sim.spawn(0.0, None);
    sim.tick(|_| {});
    sim.extract(0.0);
    assert_eq!(
        sim.visited(),
        10_001,
        "the first frame creates every instance"
    );
    let before: Vec<Option<f32>> = still.iter().map(|&e| sim.drawn_x(e)).collect();
    for frame in 0..10 {
        // Every other frame runs a tick that moves only the mover.
        if frame % 2 == 0 {
            sim.tick(|w| move_by(w, mover, 1.0));
        }
        sim.extract(0.5);
        assert_eq!(sim.visited(), 1, "frame {frame} visits only the mover");
    }
    let after: Vec<Option<f32>> = still.iter().map(|&e| sim.drawn_x(e)).collect();
    assert_eq!(before, after);
    // Once the mover stops, it costs nothing either, after the frame that settles it.
    sim.tick(|_| {});
    sim.extract(0.5);
    sim.extract(0.7);
    assert_eq!(sim.visited(), 0);
}

// req: ENG-ARCH-021
#[test]
fn moving_entities_are_drawn_between_ticks_by_the_factor() {
    let mut sim = Sim::new();
    let e = sim.spawn(0.0, None);
    sim.tick(|_| {});
    sim.extract(0.0);
    sim.tick(|w| move_by(w, e, 1.0));
    for (factor, x) in [(0.0, 0.0), (0.25, 0.25), (0.5, 0.5), (1.0, 1.0)] {
        sim.extract(factor);
        let drawn = sim.drawn_x(e).unwrap();
        assert!(
            (drawn - x).abs() < 1e-6,
            "factor {factor}: drawn at {drawn}"
        );
    }
}

// req: ENG-ARCH-021
#[test]
fn a_teleported_entity_and_its_child_are_never_drawn_in_between() {
    let mut sim = Sim::new();
    let parent = sim.spawn(0.0, None);
    let child = sim.spawn(1.0, Some(parent));
    sim.tick(|_| {});
    sim.extract(0.0);
    // The teleport happens in a frame with a tick, and the next two frames run none.
    sim.tick(|w| w.teleport(parent, at(50.0)));
    for factor in [0.2, 0.5, 0.9] {
        sim.extract(factor);
        assert_eq!(sim.drawn_x(parent), Some(50.0));
        assert_eq!(sim.drawn_x(child), Some(51.0));
    }
    let h = sim.w.resource::<Extracted>().instance(parent).unwrap();
    assert!(sim.w.resource::<Scene>().instance(h).is_some());
    // The next tick settles them where they are.
    sim.tick(|_| {});
    for factor in [0.0, 0.5] {
        sim.extract(factor);
        assert_eq!(sim.drawn_x(parent), Some(50.0));
        assert_eq!(sim.drawn_x(child), Some(51.0));
    }
}

#[test]
fn removing_the_model_or_the_transform_or_despawning_removes_the_instance() {
    let mut sim = Sim::new();
    let a = sim.spawn(0.0, None);
    let b = sim.spawn(1.0, None);
    let c = sim.spawn(2.0, None);
    sim.tick(|_| {});
    sim.extract(0.0);
    let handles: Vec<InstanceHandle> = [a, b, c]
        .iter()
        .map(|&e| sim.w.resource::<Extracted>().instance(e).unwrap())
        .collect();
    sim.w.remove::<Model>(a);
    sim.w.remove::<Transform>(b);
    sim.w.despawn(c);
    sim.extract(0.0);
    let scene = sim.w.resource::<Scene>();
    for h in handles {
        assert!(scene.instance(h).is_none());
    }
    drop(scene);
    // A model back on a carried entity's ground position draws it again.
    sim.w.insert(b, at(3.0));
    sim.extract(0.0);
    assert_eq!(sim.drawn_x(b), Some(3.0));
}

#[test]
fn a_replaced_model_updates_its_instance() {
    let mut sim = Sim::new();
    let e = sim.spawn(0.0, None);
    sim.tick(|_| {});
    sim.extract(0.0);
    sim.w.get_mut::<Model>(e).unwrap().casts_shadows = false;
    sim.extract(0.0);
    assert_eq!(sim.visited(), 1);
    let h = sim.w.resource::<Extracted>().instance(e).unwrap();
    assert!(!sim.w.resource::<Scene>().instance(h).unwrap().casts_shadows);
}
