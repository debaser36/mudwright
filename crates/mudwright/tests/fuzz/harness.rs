//! The fuzz loop: seeded mutations of valid seed inputs, each run once, with a crash (a
//! panic), a hang, or an input whose run allocates past the memory limit failing the target.
//! Every input is written to disk before it runs, so a hang or an abort leaves it behind.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mudwright_assets::Setting;
use mudwright_platform::{allocated, peak_allocated, reset_peak};

/// Inputs each target runs in every gate; `MUDWRIGHT_FUZZ_SECONDS` runs a target longer.
const SHORT_PASS: u64 = 300;
/// The most one input may run before it counts as a hang.
const HANG: Duration = Duration::from_secs(60);
/// The most one input may raise the bytes allocated, as libFuzzer's default RSS limit.
const MEMORY_LIMIT: usize = 2 << 30;

/// A fuzz input: the file the target reads first, the other files it may read by name, and
/// the import settings a cook gets.
#[derive(Debug, Clone, Default)]
pub struct Input {
    /// The files, by name; the first is the one the target opens.
    pub files: Vec<(String, Vec<u8>)>,
    /// The import settings.
    pub settings: BTreeMap<String, Setting>,
}

impl Input {
    /// One file.
    pub fn file(name: &str, bytes: Vec<u8>) -> Self {
        Self {
            files: vec![(name.to_owned(), bytes)],
            settings: BTreeMap::new(),
        }
    }

    /// Adds a file another file names.
    pub fn with(mut self, name: &str, bytes: Vec<u8>) -> Self {
        self.files.push((name.to_owned(), bytes));
        self
    }

    /// The first file's bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.files[0].1
    }
}

/// A xorshift generator: the same seed gives the same inputs.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `n`, which is at least 1.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    /// True once in `n`.
    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const INTERESTING_8: [u8; 9] = [0, 1, 0x7f, 0x80, 0xff, b'{', b'}', b'"', b'#'];
const INTERESTING_32: [u32; 10] = [
    0,
    1,
    2,
    0x7f,
    0xffff,
    0x1_0000,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_fffe,
    0xffff_ffff,
];

/// Applies 1 to 4 random byte mutations to `bytes`; `donor` is another seed to splice from,
/// and `tokens` are strings of the format worth inserting whole.
pub fn mutate_bytes(rng: &mut Rng, bytes: &mut Vec<u8>, donor: &[u8], tokens: &[&str]) {
    for _ in 0..=rng.below(4) {
        let len = bytes.len();
        let at = rng.below(len + 1);
        match rng.below(11) {
            0 if len > 0 => bytes[at.min(len - 1)] ^= 1 << rng.below(8),
            1 if len > 0 => bytes[at.min(len - 1)] = *rng.pick(&INTERESTING_8),
            2 => {
                let n = 1 + rng.below(16);
                let insert: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
                bytes.splice(at..at, insert);
            }
            3 if len > 0 => {
                let end = (at + 1 + rng.below(64)).min(len);
                bytes.drain(at.min(len - 1)..end);
            }
            4 if len > 0 => {
                let start = rng.below(len);
                let end = (start + 1 + rng.below(64)).min(len);
                let copy = bytes[start..end].to_vec();
                bytes.splice(at..at, copy);
            }
            5 | 6 if len >= 4 => {
                let at = rng.below(len - 3);
                let value = *rng.pick(&INTERESTING_32);
                let word = if rng.one_in(2) {
                    value.to_le_bytes()
                } else {
                    value.to_be_bytes()
                };
                let width = *rng.pick(&[1usize, 2, 4]);
                bytes[at..at + width].copy_from_slice(&word[..width]);
            }
            7 if len > 0 => bytes.truncate(at),
            8 if !donor.is_empty() => {
                let from = rng.below(donor.len());
                let to = (from + 1 + rng.below(256)).min(donor.len());
                bytes.splice(at..(at + rng.below(256)).min(len), donor[from..to].to_vec());
            }
            9 | 10 if !tokens.is_empty() => {
                let token = rng.pick(tokens).as_bytes().to_vec();
                bytes.splice(at..at, token);
            }
            _ => {
                let n = 1 + rng.below(4);
                let insert: Vec<u8> = (0..n).map(|_| *rng.pick(&INTERESTING_8)).collect();
                bytes.splice(at..at, insert);
            }
        }
    }
}

/// Replaces, removes, or copies 1 to 4 values of a JSON document, the interesting values
/// being those a parser's range checks must catch. With `within`, only values under that
/// top-level key change, where the document has it.
pub fn mutate_json(rng: &mut Rng, doc: &mut serde_json::Value, within: Option<&str>) {
    use serde_json::{Value, json};
    let interesting = [
        json!(0),
        json!(-1),
        json!(1),
        json!(3),
        json!(255),
        json!(65_535),
        json!(2_147_483_647u64),
        json!(4_294_967_296u64),
        json!(u64::MAX),
        json!(-1e300),
        json!(1e300),
        json!(0.5),
        json!(-0.0),
        json!(""),
        json!("x"),
        json!("../m.bin"),
        json!("data:application/octet-stream;base64,AAAA"),
        json!(null),
        json!(true),
        json!([]),
        json!({}),
        json!([0, 0, 0]),
        json!(["x"]),
    ];
    for _ in 0..=rng.below(4) {
        let root = match within.and_then(|key| doc.get_mut(key)) {
            Some(sub) => sub,
            None => &mut *doc,
        };
        // Walks down to a random value, stopping at each level with a chance of 1 in 3.
        let mut node = root;
        loop {
            let children = match &*node {
                Value::Array(a) => a.len(),
                Value::Object(o) => o.len(),
                _ => 0,
            };
            if children == 0 || rng.one_in(3) {
                break;
            }
            let i = rng.below(children);
            node = match node {
                Value::Array(a) => &mut a[i],
                Value::Object(o) => o.values_mut().nth(i).expect("i is below the length"),
                _ => unreachable!("only arrays and objects have children"),
            };
        }
        match (rng.below(5), &mut *node) {
            (0, Value::Array(a)) if !a.is_empty() => {
                let i = rng.below(a.len());
                a.remove(i);
            }
            (1, Value::Array(a)) if !a.is_empty() => {
                let i = rng.below(a.len());
                let copy = a[i].clone();
                a.push(copy);
            }
            (0 | 1, Value::Object(o)) if !o.is_empty() => {
                let key = o.keys().nth(rng.below(o.len())).cloned();
                if let Some(key) = key {
                    o.remove(&key);
                }
            }
            _ => *node = rng.pick(&interesting).clone(),
        }
    }
}

/// Replaces, removes, or copies values of a TOML document as [`mutate_json`] does, or `None`
/// where the text isn't TOML or the changed document has no TOML form.
pub fn mutate_toml(rng: &mut Rng, text: &[u8]) -> Option<Vec<u8>> {
    let table: toml::Table = std::str::from_utf8(text).ok()?.parse().ok()?;
    let mut doc = serde_json::to_value(table).ok()?;
    mutate_json(rng, &mut doc, None);
    toml::to_string(&doc).ok().map(String::into_bytes)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Rewrites the checksum of every whole chunk of a PNG file, so that a mutation reaches the
/// decoder instead of failing its checksum.
pub fn fix_png_checksums(bytes: &mut [u8]) {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return;
    }
    let mut at = 8;
    while at + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let end = at + 8 + len as usize;
        if end + 4 > bytes.len() {
            return;
        }
        let crc = crc32(&bytes[at + 4..end]);
        bytes[end..end + 4].copy_from_slice(&crc.to_be_bytes());
        at = end + 4;
    }
}

/// Values an import setting may get from a mod's rules file.
pub fn random_setting(rng: &mut Rng) -> Setting {
    match rng.below(4) {
        0 => Setting::String(
            (*rng.pick(&[
                "color", "normal", "data", "linear", "auto", "resident", "streamed", "stone", "",
                "x",
            ]))
            .to_owned(),
        ),
        1 => Setting::Integer(*rng.pick(&[0, 1, -1, 3, 4, 64, 4096, 16_384, i64::MAX, i64::MIN])),
        2 => Setting::Float(*rng.pick(&[0.0, -1.0, 0.5, 1e30, f64::NAN, f64::INFINITY])),
        _ => Setting::Boolean(rng.one_in(2)),
    }
}

/// A target's settings for one run, read from the environment.
struct Plan {
    seed: u64,
    deadline: Option<Instant>,
}

impl Plan {
    fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok().and_then(|s| s.parse::<u64>().ok());
        Self {
            seed: var("MUDWRIGHT_FUZZ_SEED").unwrap_or(0x5eed_f00d),
            deadline: var("MUDWRIGHT_FUZZ_SECONDS")
                .filter(|&s| s > 0)
                .map(|s| Instant::now() + Duration::from_secs(s)),
        }
    }
}

/// The directory an input in progress is written to, removed when the target passes.
struct Workdir(PathBuf);

impl Workdir {
    fn new(target: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("mudwright-fuzz-{target}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// Replaces the directory's files with `input`'s.
    fn save(&self, input: &Input) {
        let _ = std::fs::remove_dir_all(&self.0);
        std::fs::create_dir_all(&self.0).unwrap();
        for (i, (name, bytes)) in input.files.iter().enumerate() {
            let file = name.rsplit('/').next().unwrap_or(name);
            std::fs::write(self.0.join(format!("{i}-{file}")), bytes).unwrap();
        }
        let settings = format!("{:?}\n", input.settings);
        std::fs::write(self.0.join("settings.txt"), settings).unwrap();
    }
}

/// Runs `run` over every seed, each of which it must accept, and then over mutated inputs:
/// a short pass by default, or for `MUDWRIGHT_FUZZ_SECONDS` seconds. `run` returns whether
/// the input was accepted; a panic, a hang, or an input that raises the memory allocated past
/// the limit fails the target, keeping the input in a directory the failure names.
pub fn fuzz(
    target: &str,
    seeds: &[Input],
    mutate: impl Fn(&mut Rng, &[Input]) -> Input,
    run: impl Fn(&Input) -> bool,
) {
    let plan = Plan::from_env();
    let workdir = Workdir::new(target);
    let place = workdir.0.display().to_string();
    // The watchdog: an input still running after HANG ends the process, keeping it on disk.
    let started = Arc::new(Mutex::new(Instant::now()));
    let (stop, stopped) = channel::<()>();
    let watchdog = {
        let started = started.clone();
        let place = place.clone();
        let target = target.to_owned();
        std::thread::spawn(move || {
            loop {
                match stopped.recv_timeout(Duration::from_secs(1)) {
                    Err(RecvTimeoutError::Timeout) => {}
                    _ => return,
                }
                let since = started.lock().map(|s| s.elapsed()).unwrap_or_default();
                if since > HANG {
                    eprintln!(
                        "fuzz target {target}: an input hung for {since:?}; it is in {place}"
                    );
                    std::process::abort();
                }
            }
        })
    };
    let one = |input: &Input, what: &str| -> bool {
        workdir.save(input);
        if let Ok(mut s) = started.lock() {
            *s = Instant::now();
        }
        let before = allocated();
        reset_peak();
        let accepted = match catch_unwind(AssertUnwindSafe(|| run(input))) {
            Ok(accepted) => accepted,
            Err(panic) => {
                eprintln!("fuzz target {target}: {what} panicked; the input is in {place}");
                resume_unwind(panic);
            }
        };
        let rise = peak_allocated().saturating_sub(before);
        assert!(
            rise <= MEMORY_LIMIT,
            "fuzz target {target}: {what} allocated {rise} bytes; the input is in {place}"
        );
        accepted
    };
    for (i, seed) in seeds.iter().enumerate() {
        assert!(
            one(seed, &format!("seed {i}")),
            "fuzz target {target}: seed {i} isn't accepted; it is in {place}"
        );
    }
    let mut rng = Rng::new(plan.seed);
    let mut runs = 0u64;
    let mut accepted = 0u64;
    while runs < SHORT_PASS || plan.deadline.is_some_and(|d| Instant::now() < d) {
        let input = mutate(&mut rng, seeds);
        let what = format!("input {runs} of fuzz seed {:#x}", plan.seed);
        accepted += u64::from(one(&input, &what));
        runs += 1;
    }
    drop(stop);
    let _ = watchdog.join();
    println!("fuzz target {target}: {runs} inputs, {accepted} accepted");
    let _ = std::fs::remove_dir_all(&workdir.0);
}

/// The usual mutation: a random seed, one of its files changed by bytes (a PNG file's
/// checksums mostly rewritten to match), and now and then an import setting changed.
pub fn mutate_input(rng: &mut Rng, seeds: &[Input], tokens: &[&str]) -> Input {
    let mut input = rng.pick(seeds).clone();
    let donor = rng.pick(seeds).bytes().to_vec();
    // The first file most of the time: it is the one the target parses.
    let file = if input.files.len() > 1 && rng.one_in(4) {
        1 + rng.below(input.files.len() - 1)
    } else {
        0
    };
    mutate_bytes(rng, &mut input.files[file].1, &donor, tokens);
    // Mostly with the checksums right, so the changed bytes reach the decoder.
    if !rng.one_in(8) {
        fix_png_checksums(&mut input.files[file].1);
    }
    mutate_settings(rng, &mut input);
    input
}

/// Changes one import setting once in 4 inputs.
pub fn mutate_settings(rng: &mut Rng, input: &mut Input) {
    if !input.settings.is_empty() && rng.one_in(4) {
        let key = input.settings.keys().nth(rng.below(input.settings.len()));
        if let Some(key) = key.cloned() {
            input.settings.insert(key, random_setting(rng));
        }
    }
}

/// Inserts one of `tokens` up to 65,536 times in a row, for deep nesting and long chains.
pub fn repeat_token(rng: &mut Rng, seeds: &[Input], tokens: &[&str]) -> Input {
    let mut input = rng.pick(seeds).clone();
    let bytes = &mut input.files[0].1;
    let at = rng.below(bytes.len() + 1);
    let run = rng.pick(tokens).repeat(1 << rng.below(17));
    bytes.splice(at..at, run.into_bytes());
    input
}

/// Up to 40 random `tokens` as the whole file.
pub fn random_tokens(rng: &mut Rng, seeds: &[Input], tokens: &[&str]) -> Input {
    let mut input = rng.pick(seeds).clone();
    let text: String = (0..rng.below(40)).map(|_| *rng.pick(tokens)).collect();
    input.files[0].1 = text.into_bytes();
    input
}

/// Applies 1 to 4 changes to whole lines: one removed, copied elsewhere, taken from another
/// seed, or indented differently.
pub fn mutate_lines(rng: &mut Rng, seeds: &[Input]) -> Input {
    let mut input = rng.pick(seeds).clone();
    let donor = String::from_utf8_lossy(rng.pick(seeds).bytes()).into_owned();
    let donor: Vec<&str> = donor.lines().collect();
    let text = String::from_utf8_lossy(input.bytes()).into_owned();
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    for _ in 0..=rng.below(4) {
        let at = rng.below(lines.len() + 1);
        let line = lines.get(at).cloned();
        match (rng.below(4), line) {
            (0, Some(_)) => {
                lines.remove(at);
            }
            (1, Some(line)) => lines.insert(rng.below(lines.len() + 1), line),
            (2, Some(line)) => {
                let indent = rng.pick(&[" ", "\t"]).repeat(rng.below(9));
                lines[at] = format!("{indent}{}", line.trim_start());
            }
            _ if !donor.is_empty() => lines.insert(at, (*rng.pick(&donor)).to_owned()),
            _ => {}
        }
    }
    input.files[0].1 = lines.join("\n").into_bytes();
    input
}
