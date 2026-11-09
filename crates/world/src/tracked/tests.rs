use super::*;

// req: ENG-SAVE-081, ENG-SAVE-075
#[test]
fn a_shared_copy_keeps_its_entries_and_frees_them_when_dropped() {
    let mut t: Chunked<Arc<Vec<u8>>> = Chunked::default();
    let block = Arc::new(vec![7u8; 1024]);
    t.set(1, block.clone());
    t.set(2, Arc::new(vec![8u8; 16]));
    // A write's copy of the table.
    let write = t.share();
    // A change made during the write: the table moves on, the copy doesn't.
    t.set(1, Arc::new(vec![9u8; 1024]));
    t.remove(2);
    let in_write: Vec<u8> = write.iter().map(|b| b[0]).collect();
    assert_eq!(in_write, [7, 8], "the copy holds the state as captured");
    // The old block lives while the copy refers to it, and is freed once nothing does.
    assert_eq!(Arc::strong_count(&block), 2);
    drop(write);
    assert_eq!(
        Arc::strong_count(&block),
        1,
        "only this test's handle is left"
    );
    // The newer change is what the table holds: nothing brings old state back.
    let now: Vec<u8> = t.share().iter().map(|b| b[0]).collect();
    assert_eq!(now, [9]);
}

// req: ENG-SAVE-074
#[test]
fn dead_entries_stay_bounded_under_repeated_changes() {
    let mut t: Chunked<u64> = Chunked::default();
    for id in 0..10_000 {
        t.set(id, id);
    }
    let chunks = t.share().chunk_count();
    // Entities leave stored state and others take their places, over and over.
    for round in 0..50u64 {
        for id in 0..5_000 {
            t.remove(id + round * 10_000);
        }
        for id in 0..5_000 {
            t.set(id + (round + 1) * 10_000, id);
        }
        for id in 5_000..10_000 {
            t.remove(id + round * 10_000);
            t.set(id + (round + 1) * 10_000, id);
        }
    }
    assert_eq!(t.len(), 10_000);
    assert_eq!(t.share().chunk_count(), chunks, "freed slots are reused");
}

// req: ENG-SAVE-074
#[test]
fn ten_thousand_changes_to_one_entity_leave_one_record() {
    let mut t: Chunked<Vec<u8>> = Chunked::default();
    t.set(42, vec![0; 64]);
    let chunks = t.share().chunk_count();
    for i in 0..10_000u32 {
        t.set(42, vec![(i % 256) as u8; 64]);
    }
    assert_eq!(t.len(), 1);
    assert_eq!(t.share().chunk_count(), chunks);
}
