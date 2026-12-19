//! The profiler's network exposure in a build with the profiler feature (ENG-DIAG-023), read
//! from the OS's socket tables. The features behind it are checked on every platform by
//! archcheck's profiler check.
#![cfg(all(feature = "profiler", target_os = "linux"))]

use std::collections::BTreeSet;
use std::fs;
use std::time::{Duration, Instant};

/// The inodes of this process's sockets.
fn own_sockets() -> BTreeSet<String> {
    fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|e| fs::read_link(e.ok()?.path()).ok())
        .filter_map(|target| {
            let target = target.to_string_lossy().into_owned();
            Some(
                target
                    .strip_prefix("socket:[")?
                    .strip_suffix(']')?
                    .to_owned(),
            )
        })
        .collect()
}

/// The local address, in /proc's hex, and state of each of `table`'s sockets in `own`.
fn rows(table: &str, own: &BTreeSet<String>) -> Vec<(String, String)> {
    let Ok(text) = fs::read_to_string(format!("/proc/net/{table}")) else {
        return Vec::new();
    };
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let cols: Vec<&str> = line.split_whitespace().collect();
            let (local, state, inode) = (cols.get(1)?, cols.get(3)?, cols.get(9)?);
            own.contains(*inode)
                .then(|| ((*local).to_owned(), (*state).to_owned()))
        })
        .collect()
}

/// Whether a local address of /proc/net/tcp or tcp6 is a loopback address: 127.0.0.0/8, or
/// ::1, or ::ffff:127.0.0.0/104. /proc writes each 32-bit word in the machine's byte order.
fn loopback(address: &str) -> bool {
    let host = address.split(':').next().unwrap_or_default();
    // The bytes of word `i` as the address holds them.
    let word = |i: usize| {
        u32::from_str_radix(&host[i * 8..i * 8 + 8], 16)
            .unwrap_or(u32::MAX)
            .to_ne_bytes()
    };
    match host.len() {
        8 => word(0)[0] == 127,
        32 => {
            let words: Vec<[u8; 4]> = (0..4).map(word).collect();
            let v4_mapped =
                words[0] == [0; 4] && words[1] == [0; 4] && words[2] == [0, 0, 255, 255];
            words[..3].iter().all(|w| *w == [0; 4]) && words[3] == [0, 0, 0, 1]
                || v4_mapped && words[3][0] == 127
        }
        _ => false,
    }
}

// A viewer on another machine finds nothing, since the listener is bound to loopback and no
// broadcast announces it; the facade's capture test connects a viewer on the same machine.
// req: ENG-DIAG-023
#[test]
fn the_profiler_listens_on_the_loopback_address_only_and_sends_no_broadcast() {
    mudwright_core::profiler::start();
    mudwright_core::span!("listening");
    // Tracy opens its listening socket on a thread of its own: wait for it.
    let deadline = Instant::now() + Duration::from_secs(20);
    let listening = loop {
        let own = own_sockets();
        let listening: Vec<String> = ["tcp", "tcp6"]
            .iter()
            .flat_map(|t| rows(t, &own))
            .filter(|(_, state)| state == "0A")
            .map(|(local, _)| local)
            .collect();
        if !listening.is_empty() {
            break listening;
        }
        assert!(Instant::now() < deadline, "the profiler never listened");
        std::thread::sleep(Duration::from_millis(5));
    };
    for local in &listening {
        assert!(loopback(local), "the profiler listens on {local}");
    }
    let own = own_sockets();
    let udp: Vec<_> = ["udp", "udp6"].iter().flat_map(|t| rows(t, &own)).collect();
    assert!(udp.is_empty(), "the profiler has UDP sockets: {udp:?}");
}

#[test]
fn loopback_addresses_are_told_from_others() {
    let v4 = |a: [u8; 4]| format!("{:08X}:1F96", u32::from_ne_bytes(a));
    assert!(loopback(&v4([127, 0, 0, 1])));
    assert!(!loopback(&v4([0, 0, 0, 0])));
    assert!(!loopback(&v4([192, 168, 1, 2])));
    let v6 = |words: [[u8; 4]; 4]| {
        let hex: String = words
            .iter()
            .map(|w| format!("{:08X}", u32::from_ne_bytes(*w)))
            .collect();
        format!("{hex}:1F96")
    };
    assert!(loopback(&v6([[0; 4], [0; 4], [0; 4], [0, 0, 0, 1]])));
    assert!(loopback(&v6([
        [0; 4],
        [0; 4],
        [0, 0, 255, 255],
        [127, 0, 0, 1]
    ])));
    assert!(!loopback(&v6([[0; 4]; 4])));
}
