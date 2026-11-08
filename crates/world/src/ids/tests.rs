use super::*;

// req: ENG-WORLD-026, ENG-ARCH-025
#[test]
fn placed_ids_match_an_independent_xxh3_with_the_top_bit_set() {
    let reference = include_str!("xxh3_reference.tsv");
    let mut checked = 0;
    for line in reference.lines().filter(|l| !l.starts_with('#')) {
        let [entry, name, hash] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("a line of three fields: {line}");
        };
        let raw = u64::from_str_radix(hash, 16).unwrap();
        let id = placed_id(entry, name);
        assert_eq!(id, raw | PLACED_BIT, "{entry}#{name}");
        assert_ne!(id & PLACED_BIT, 0);
        // The same entry and name give the same ID every time.
        assert_eq!(placed_id(entry, name), id);
        checked += 1;
    }
    assert_eq!(checked, 1000);
}
