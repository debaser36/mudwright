use mudwright_core::{JobClass, WorkerPool};
use mudwright_ecs::World;

fn main() {
    let world: &'static World = Box::leak(Box::new(World::new()));
    let mut pool = WorkerPool::<()>::new();
    pool.submit(JobClass::Background, move || world.entity_count(), |_, _| {});
}
