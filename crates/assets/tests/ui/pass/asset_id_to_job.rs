use mudwright_assets::{AssetId, OwningHandle};
use mudwright_core::{JobClass, WorkerPool};

fn hand_over(handle: &OwningHandle, pool: &mut WorkerPool<()>) {
    // A job gets the plain ID, not the owning handle.
    let id: AssetId = handle.id();
    pool.submit(JobClass::Background, move || id, |_, _| {});
}

fn main() {
    let _ = hand_over;
}
