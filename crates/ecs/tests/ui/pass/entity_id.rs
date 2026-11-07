use mudwright_ecs::{Entity, World};

fn despawn(world: &mut World, entity: Entity) {
    world.despawn(entity);
}

fn main() {
    let mut world = World::new();
    let entity = world.spawn();
    despawn(&mut world, entity);
}
