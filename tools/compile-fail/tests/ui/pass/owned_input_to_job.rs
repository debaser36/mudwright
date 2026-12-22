use mudwright_core::{JobClass, WorkerPool};
use mudwright_ecs::World;

fn main() {
    let world = World::new();
    let count = world.entity_count();
    let mut pool = WorkerPool::<()>::new();
    pool.submit(JobClass::Background, move || count + 1, |_, _| {});
}
