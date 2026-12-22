// A serializable component names another entity by its persistent ID.
use mudwright_core::serial::PersistentId;

mudwright_core::serial_struct! {
    pub struct Target {
        pub who: PersistentId,
    }
}

fn main() {
    let _ = Target { who: PersistentId(1) };
}
