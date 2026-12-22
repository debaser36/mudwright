use mudwright_core::Handle;

struct Entity;
struct Texture;

fn despawn(_: Handle<Entity>) {}

fn main() {
    despawn(Handle::<Texture>::new(0, 0));
}
