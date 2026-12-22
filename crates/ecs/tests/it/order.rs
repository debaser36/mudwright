//! Query iteration order across processes (ENG-CORE-026). The parent test runs this test
//! binary again as child processes; each child runs a scripted sequence of ECS operations and
//! prints the order its queries visit entities in.

use std::process::Command;

use mudwright_ecs::{Entity, World};

struct C0(u32);
struct C1(u32);
struct C2(u32);
struct C3(u32);
struct C4(u32);
struct Transient;

const MODE: &str = "MUDWRIGHT_ORDER_CHILD";

/// SplitMix64: a small seeded generator, so the script is the same in every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn insert(w: &mut World, e: Entity, ty: usize, v: u32) {
    match ty {
        0 => drop(w.insert(e, C0(v))),
        1 => drop(w.insert(e, C1(v))),
        2 => drop(w.insert(e, C2(v))),
        3 => drop(w.insert(e, C3(v))),
        _ => drop(w.insert(e, C4(v))),
    }
}

fn remove(w: &mut World, e: Entity, ty: usize) {
    match ty {
        0 => drop(w.remove::<C0>(e)),
        1 => drop(w.remove::<C1>(e)),
        2 => drop(w.remove::<C2>(e)),
        3 => drop(w.remove::<C3>(e)),
        _ => drop(w.remove::<C4>(e)),
    }
}

/// Runs the script; with `transient`, a second generator also inserts and removes a transient
/// component on random entities between the scripted operations. Returns one line per query.
fn run(transient: bool) -> Vec<String> {
    let mut w = World::new();
    w.register_transient::<C0>("order_c0");
    w.register_transient::<C1>("order_c1");
    w.register_transient::<C2>("order_c2");
    w.register_transient::<C3>("order_c3");
    w.register_transient::<C4>("order_c4");
    w.register_transient::<Transient>("order_transient");
    w.end_startup();

    let mut script = Rng(0x5EED_0026);
    let mut extra = Rng(0x0000_7EA5);
    let mut live: Vec<Entity> = Vec::new();
    for step in 0..10_000u32 {
        let op = if live.is_empty() { 0 } else { script.below(10) };
        match op {
            0..=2 => live.push(w.spawn()),
            3 => {
                let e = live.swap_remove(script.below(live.len()));
                w.despawn(e);
            }
            4..=7 => {
                let e = live[script.below(live.len())];
                let ty = script.below(5);
                insert(&mut w, e, ty, step);
            }
            _ => {
                let e = live[script.below(live.len())];
                let ty = script.below(5);
                remove(&mut w, e, ty);
            }
        }
        if transient && !live.is_empty() {
            let e = live[extra.below(live.len())];
            if extra.below(2) == 0 {
                w.insert(e, Transient);
            } else {
                w.remove::<Transient>(e);
            }
        }
    }

    fn valued<I: Iterator<Item = (Entity, u32)>>(name: &str, it: I) -> String {
        let ids: Vec<String> = it.map(|(e, v)| format!("{}:{v}", e.to_bits())).collect();
        format!("{name}: {}", ids.join(","))
    }
    fn line<I: Iterator<Item = Entity>>(name: &str, it: I) -> String {
        let ids: Vec<String> = it.map(|e| e.to_bits().to_string()).collect();
        format!("{name}: {}", ids.join(","))
    }
    vec![
        valued("c0", w.query::<(Entity, &C0)>().map(|(e, c)| (e, c.0))),
        valued("c1", w.query::<(Entity, &C1)>().map(|(e, c)| (e, c.0))),
        valued("c2", w.query::<(Entity, &C2)>().map(|(e, c)| (e, c.0))),
        valued("c3", w.query::<(Entity, &C3)>().map(|(e, c)| (e, c.0))),
        valued("c4", w.query::<(Entity, &C4)>().map(|(e, c)| (e, c.0))),
        line("c0+c1", w.query::<(Entity, &C0, &C1)>().map(|(e, ..)| e)),
        line(
            "c3+c2",
            w.query::<(Entity, &mut C3, &C2)>().map(|(e, ..)| e),
        ),
    ]
}

/// The child half: does nothing unless the parent set the mode variable.
#[test]
fn order_child() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    for line in run(mode == "transient") {
        println!("ORDER {line}");
    }
}

fn child(mode: &str) -> Vec<String> {
    let exe = std::env::current_exe().unwrap();
    let out = Command::new(exe)
        .args([
            "order::order_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(MODE, mode)
        .output()
        .unwrap();
    assert!(out.status.success(), "child failed: {out:?}");
    let lines: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        // libtest may print its own text before the first line on the same line.
        .filter_map(|l| l.split_once("ORDER ").map(|(_, rest)| rest.to_owned()))
        .collect();
    assert_eq!(lines.len(), 7, "child printed {lines:?}");
    lines
}

// req: ENG-CORE-026
#[test]
fn query_order_is_the_same_in_every_run_of_one_sequence() {
    let first = child("plain");
    let second = child("plain");
    let third = child("transient");
    assert_eq!(first, second);
    assert_eq!(first, third);
    // The script leaves every query something to order.
    assert!(first.iter().all(|l| l.contains(',')), "{first:?}");
}
