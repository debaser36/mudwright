//! Work spread across threads: the mod cook's data content and its source fingerprints
//! (ENG-MOD, Budget).

use std::sync::atomic::{AtomicUsize, Ordering};

/// At most this many threads, the reference machine's cores (ENG-GOAL, Reference machine);
/// each holds a copy of the content it validates.
pub(crate) const WORKERS: usize = 4;

/// Runs `f` on each item on up to [`WORKERS`] threads, giving the results in item order. A
/// panic in `f` is raised again here.
pub(crate) fn in_parallel<T: Sync, R: Send>(
    items: &[T],
    f: impl Fn(usize, &T) -> R + Sync,
) -> Vec<R> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, WORKERS);
    if workers == 1 || items.len() < 2 {
        return items.iter().enumerate().map(|(i, t)| f(i, t)).collect();
    }
    let next = AtomicUsize::new(0);
    let mut out: Vec<(usize, R)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers.min(items.len()))
            .map(|_| {
                s.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(t) = items.get(i) else { break };
                        done.push((i, f(i, t)));
                    }
                    done
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, r)| r).collect()
}
