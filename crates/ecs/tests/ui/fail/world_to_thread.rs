use mudwright_ecs::World;

fn main() {
    let world = World::new();
    std::thread::spawn(move || drop(world));
}
