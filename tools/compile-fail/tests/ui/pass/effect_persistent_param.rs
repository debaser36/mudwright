// An effect's entity parameter is a persistent ID.
use mudwright_core::serial::PersistentId;
use mudwright_world::{Effect, EffectCx};

mudwright_core::serial_struct! {
    pub struct Push {
        pub who: PersistentId,
    }
}

fn push(_: &Push, _: &mut EffectCx<'_, '_>) {}

fn main() {
    let _ = Effect::typed("quest:q", "push", Push { who: PersistentId(1) }, push);
}
