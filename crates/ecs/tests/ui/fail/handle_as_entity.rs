use mudwright_core::Handle;
use mudwright_ecs::{Entity, World};

enum Texture {}

fn despawn(world: &mut World, entity: Entity) {
    world.despawn(entity);
}

fn main() {
    let mut world = World::new();
    despawn(&mut world, Handle::<Texture>::new(0, 0));
}
