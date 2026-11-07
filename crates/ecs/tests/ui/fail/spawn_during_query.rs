use mudwright_ecs::World;

struct A;

fn main() {
    let mut world = World::new();
    world.register_transient::<A>("a");
    let query = world.query::<&A>();
    world.spawn();
    drop(query);
}
