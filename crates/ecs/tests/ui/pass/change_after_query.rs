use mudwright_ecs::World;

struct A;
struct Score;

fn main() {
    let mut world = World::new();
    world.register_transient::<A>("a");
    let query = world.query::<&A>();
    drop(query);
    world.spawn();
    world.insert_resource(Score);
}
