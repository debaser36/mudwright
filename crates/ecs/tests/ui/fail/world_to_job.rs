use mudwright_core::{JobClass, WorkerPool};
use mudwright_ecs::World;

fn main() {
    let world = World::new();
    let mut pool = WorkerPool::<()>::new();
    pool.submit(JobClass::Background, move || drop(world), |(), _| {});
}
