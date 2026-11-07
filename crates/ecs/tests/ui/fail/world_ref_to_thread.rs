use mudwright_ecs::World;

fn main() {
    let world: &'static World = Box::leak(Box::new(World::new()));
    std::thread::spawn(move || world.entity_count());
}
