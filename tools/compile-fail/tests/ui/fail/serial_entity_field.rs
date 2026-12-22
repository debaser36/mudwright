// A serializable component can't hold a runtime entity ID (ENG-CORE, Component registry).
use mudwright_ecs::Entity;

mudwright_core::serial_struct! {
    pub struct Target {
        pub who: Entity,
    }
}

fn main() {}
