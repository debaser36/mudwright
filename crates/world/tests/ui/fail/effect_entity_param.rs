// An effect's entity parameter takes a persistent ID, never a runtime entity ID.
use mudwright_ecs::Entity;

mudwright_core::serial_struct! {
    pub struct Push {
        pub who: Entity,
    }
}

fn main() {}
