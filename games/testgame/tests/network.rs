//! No diagnostics feature opens a network socket (ENG-DIAG-006): the OS's socket list for the
//! test game and its crash helper, sampled through a run with a hang and a crash, holds only
//! local inter-process sockets. Linux's list is read from `/proc`.
#![cfg(target_os = "linux")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The socket tables of `/proc/<pid>/net` that list network sockets, with the column that holds
/// each socket's inode. Unix and netlink sockets don't leave the machine, so they aren't here.
const NETWORK_TABLES: [(&str, usize); 9] = [
    ("tcp", 9),
    ("tcp6", 9),
    ("udp", 9),
    ("udp6", 9),
    ("udplite", 9),
    ("udplite6", 9),
    ("raw", 9),
    ("raw6", 9),
    ("packet", 8),
];

/// TCP's listening state in `/proc/net/tcp`.
const LISTEN: &str = "0A";

/// The ports Tracy's listener tries, from 8086, when `TRACY_PORT` doesn't name one.
const TRACY_PORTS: std::ops::Range<u16> = 8086..8106;

/// One network socket a process held.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct NetSocket {
    table: String,
    local: String,
    remote: String,
    state: String,
}

impl NetSocket {
    /// A TCP socket listening on the loopback address only, on one of the ports Tracy's
    /// listener searches, as the profiler does in a profiling build (ADR-0033). No other
    /// socket is allowed, so a build without the profiler, which drops Tracy, opens none.
    fn is_tracy_listener(&self) -> bool {
        let (address, port) = self.local.split_once(':').unwrap_or_default();
        let tracy = u16::from_str_radix(port, 16).is_ok_and(|p| TRACY_PORTS.contains(&p));
        let loopback = match self.table.as_str() {
            "tcp" => address == "0100007F",
            "tcp6" => address == "00000000000000000000000001000000",
            _ => false,
        };
        loopback && tracy && self.state == LISTEN
    }
}

/// The socket inodes among a process's open files.
fn socket_inodes(pid: u32) -> BTreeSet<u64> {
    let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return BTreeSet::new();
    };
    fds.filter_map(Result::ok)
        .filter_map(|fd| std::fs::read_link(fd.path()).ok())
        .filter_map(|target| {
            let target = target.to_string_lossy().into_owned();
            target
                .strip_prefix("socket:[")?
                .strip_suffix(']')?
                .parse()
                .ok()
        })
        .collect()
}

/// The network sockets among a process's sockets, from the tables of its network namespace.
fn network_sockets(pid: u32, inodes: &BTreeSet<u64>) -> Vec<NetSocket> {
    let mut found = Vec::new();
    if inodes.is_empty() {
        return found;
    }
    for (table, column) in NETWORK_TABLES {
        let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/net/{table}")) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let inode = fields.get(column).and_then(|f| f.parse::<u64>().ok());
            if inode.is_some_and(|i| inodes.contains(&i)) {
                let field = |i: usize| fields.get(i).copied().unwrap_or_default().to_owned();
                found.push(NetSocket {
                    table: table.to_owned(),
                    local: field(1),
                    remote: field(2),
                    state: field(3),
                });
            }
        }
    }
    found
}

/// The processes whose parent is `pid`.
fn children(pid: u32) -> Vec<u32> {
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    procs
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|child| {
            // The parent is the second field after the command name, which may hold spaces.
            std::fs::read_to_string(format!("/proc/{child}/stat")).is_ok_and(|stat| {
                stat.rsplit_once(')')
                    .and_then(|(_, rest)| rest.split_whitespace().nth(1)?.parse::<u32>().ok())
                    == Some(pid)
            })
        })
        .collect()
}

/// Whether a process still runs: it exists and isn't a zombie waiting to be reaped.
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .is_some_and(|state| state != "Z")
    })
}

/// A running game, ended on drop if the test fails before it exits.
struct Game(Child);

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A fresh user data folder, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-network-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.0.join("log.txt")).unwrap_or_default()
    }

    fn reports(&self) -> Vec<String> {
        let dir = self.0.join(mudwright::CRASH_REPORTS);
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|d| {
                d.filter_map(Result::ok)
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// req: ENG-DIAG-006
#[test]
fn the_game_and_its_crash_helper_open_no_network_socket_through_a_hang_and_a_crash() {
    let dir = Dir::new();
    // A 12 s block gives a hang report after 10 s; the game runs on, then crashes in a C
    // library call, and the helper writes the crash report.
    let game = Command::new(env!("CARGO_BIN_EXE_testgame"))
        .arg("--user-data")
        .arg(&dir.0)
        .args([
            "--test-hooks",
            "--test-block-at-frame",
            "10",
            "12",
            "--test-crash-at-frame",
            "40",
            "c-null",
        ])
        .env("SDL_VIDEO_DRIVER", "dummy")
        // Without a server named, libpulse starts a daemon when none runs, a short-lived second
        // child of the game that would count as a crash helper.
        .env("PULSE_SERVER", "unix:/nonexistent")
        .env_remove("TRACY_PORT")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the test game");
    let mut game = Game(game);
    let game_pid = game.0.id();
    // Every process sampled, and the network sockets each held, by process.
    let mut helpers = BTreeSet::new();
    let mut seen: BTreeMap<u32, BTreeSet<NetSocket>> = BTreeMap::new();
    let mut samples = 0_u32;
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut status = None;
    loop {
        if status.is_none() {
            helpers.extend(children(game_pid));
        }
        let mut sampled = vec![game_pid];
        sampled.extend(helpers.iter().copied().filter(|&p| alive(p)));
        for &pid in &sampled {
            let sockets = network_sockets(pid, &socket_inodes(pid));
            seen.entry(pid).or_default().extend(sockets);
        }
        samples += 1;
        if status.is_none() {
            status = game.0.try_wait().unwrap();
        }
        if status.is_some() && !helpers.iter().any(|&p| alive(p)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the run doesn't end: {}",
            dir.log()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let log = dir.log();
    assert!(!status.unwrap().success(), "the game crashes: {log}");
    assert_eq!(helpers.len(), 1, "one crash helper: {helpers:?} {log}");
    let reports = dir.reports();
    assert!(
        reports
            .iter()
            .any(|n| n.contains("-hang") && n.ends_with(".txt")),
        "{reports:?}"
    );
    assert!(
        reports
            .iter()
            .any(|n| n.contains("-crash") && n.ends_with(".txt")),
        "{reports:?}"
    );
    assert!(samples > 100, "only {samples} samples");

    // A profiling build's Tracy listens on loopback, in the game and in the helper, which
    // is the game's executable; without the profiler nothing is allowed. The gate's builds
    // have the profiler, so they allow only Tracy's listener: what a build without it keeps.
    let allowed = |s: &NetSocket| mudwright_core::profiler::ENABLED && s.is_tracy_listener();
    let network: Vec<(u32, &NetSocket)> = seen
        .iter()
        .flat_map(|(&pid, sockets)| sockets.iter().map(move |s| (pid, s)))
        .filter(|&(_, s)| !allowed(s))
        .collect();
    assert!(
        network.is_empty(),
        "network sockets (game {game_pid}): {network:?}"
    );
}
