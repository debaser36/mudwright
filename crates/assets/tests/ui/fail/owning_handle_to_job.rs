use mudwright_assets::OwningHandle;
use mudwright_core::{JobClass, WorkerPool};

fn hand_over(handle: OwningHandle, pool: &mut WorkerPool<()>) {
    pool.submit(JobClass::Background, move || drop(handle), |_, _| {});
}

fn main() {
    let _ = hand_over;
}
