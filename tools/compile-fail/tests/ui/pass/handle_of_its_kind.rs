use mudwright_core::Handle;

struct Entity;

fn despawn(_: Handle<Entity>) {}

fn main() {
    despawn(Handle::<Entity>::new(0, 0));
}
