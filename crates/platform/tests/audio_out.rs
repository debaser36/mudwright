//! The audio output on SDL's `dummy` and `disk` drivers, and with no driver at all (ENG-AUD,
//! Output devices). SDL's audio state is global, so the tests take turns.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

use mudwright_platform::{
    AudioOut, AudioSource, OutputConfig, OutputDevice, OutputFormat, SILENT_FORMAT,
};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    let guard = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    capture_warnings();
    guard
}

static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        if record.level() <= log::Level::Warn {
            WARNINGS.lock().unwrap().push(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

fn capture_warnings() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    WARNINGS.lock().unwrap().clear();
}

fn warnings() -> Vec<String> {
    WARNINGS.lock().unwrap().clone()
}

/// Fills silence in the device's own format, taking `delay` per call, and keeps the formats
/// it was asked to fill.
struct Source {
    delay: Duration,
    formats: std::sync::Arc<Mutex<Vec<OutputFormat>>>,
}

impl Source {
    fn new() -> Box<Self> {
        Self::slow(Duration::ZERO)
    }

    fn slow(delay: Duration) -> Box<Self> {
        Box::new(Self {
            delay,
            formats: std::sync::Arc::default(),
        })
    }
}

impl AudioSource for Source {
    fn format(&self, device: OutputFormat) -> OutputFormat {
        device
    }

    fn fill(&mut self, format: OutputFormat, out: &mut [f32]) {
        out.fill(0.0);
        let mut formats = self.formats.lock().unwrap();
        if formats.last() != Some(&format) {
            formats.push(format);
        }
        drop(formats);
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
    }
}

fn config(driver: &str) -> OutputConfig {
    OutputConfig {
        driver: Some(driver.to_owned()),
        ..OutputConfig::default()
    }
}

/// Waits for `done`, polling, up to 5 s; returns whether it came.
fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}

/// Waits until `out` has filled `seconds` more of audio, and returns how long that took.
fn fill_time(out: &AudioOut, seconds: f64) -> f64 {
    let rate = f64::from(out.device_format().rate);
    let until = out.stats().frames + (seconds * rate) as u64;
    let start = Instant::now();
    assert!(
        wait_for(|| out.stats().frames >= until),
        "the output stalled"
    );
    start.elapsed().as_secs_f64()
}

// req: ENG-AUD-033
#[test]
fn without_an_audio_driver_the_output_is_silent_paced_by_real_time_with_one_warning() {
    let _turn = turn();
    let out = AudioOut::open(&config("no-such-driver"), Source::new());
    assert_eq!(out.device(), OutputDevice::Silent);
    assert_eq!(out.device_format(), SILENT_FORMAT);
    let took = fill_time(&out, 0.5);
    assert!(took >= 0.45, "0.5 s of audio filled in {took} s");
    let warnings = warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("no audio output device"),
        "{warnings:?}"
    );
}

// req: ENG-AUD-033
#[test]
fn a_device_that_fails_to_open_plays_silently_until_a_device_appears() {
    let _turn = turn();
    let dir = std::env::temp_dir().join(format!("mudwright-audio-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let capture: PathBuf = dir.join("out.raw");
    let mut out = AudioOut::open(
        &OutputConfig {
            disk_file: Some(capture.clone()),
            ..config("disk")
        },
        Source::new(),
    );
    assert_eq!(
        out.device(),
        OutputDevice::Silent,
        "its directory is missing"
    );
    assert!(fill_time(&out, 0.2) >= 0.15);
    assert_eq!(warnings().len(), 1, "{:?}", warnings());

    // The file can be written now, as a device that was plugged in can be opened.
    std::fs::create_dir_all(&dir).unwrap();
    out.set_pinned(None);
    assert_eq!(out.device(), OutputDevice::Default);
    assert!(fill_time(&out, 0.2) >= 0.15);
    assert!(
        wait_for(|| std::fs::metadata(&capture).map_or(0, |m| m.len()) >= 4096),
        "the disk driver writes the output"
    );
    assert_eq!(warnings().len(), 1, "{:?}", warnings());
    drop(out);
    std::fs::remove_dir_all(&dir).unwrap();
}

// req: ENG-AUD-031
#[test]
fn an_unpinned_output_plays_on_the_default_device_in_its_own_format() {
    let _turn = turn();
    let source = Source::new();
    let formats = std::sync::Arc::clone(&source.formats);
    let out = AudioOut::open(&config("dummy"), source);
    assert_eq!(out.device(), OutputDevice::Default);
    let took = fill_time(&out, 0.3);
    assert!(took >= 0.25, "0.3 s of audio filled in {took} s");
    assert_eq!(*formats.lock().unwrap(), [out.device_format()]);
    assert!(warnings().is_empty(), "{:?}", warnings());
}

// req: ENG-AUD-032
#[test]
fn a_pinned_device_is_played_on_while_present_and_the_default_otherwise() {
    let _turn = turn();
    let mut out = AudioOut::open(
        &OutputConfig {
            pinned: Some("USB Headset".to_owned()),
            ..config("dummy")
        },
        Source::new(),
    );
    assert_eq!(
        out.device(),
        OutputDevice::Default,
        "the headset is missing"
    );
    fill_time(&out, 0.1);

    let name = out.devices().into_iter().next().unwrap();
    out.set_pinned(Some(name.clone()));
    assert_eq!(out.device(), OutputDevice::Pinned(name));
    assert!(
        fill_time(&out, 0.2) >= 0.15,
        "it keeps playing after the move"
    );

    out.set_pinned(None);
    assert_eq!(out.device(), OutputDevice::Default);
    fill_time(&out, 0.1);
    out.update();
    assert_eq!(out.device(), OutputDevice::Default);
    assert!(warnings().is_empty(), "{:?}", warnings());
}

// req: ENG-AUD-004
#[test]
fn fill_calls_slower_than_real_time_count_as_missed_deadlines() {
    let _turn = turn();
    let out = AudioOut::open(&config("dummy"), Source::new());
    assert!(wait_for(|| out.stats().calls >= 20));
    let stats = out.stats();
    assert_eq!(stats.missed, 0, "{stats:?}");
    drop(out);

    // Each call takes longer than SDL's buffer of about 21 ms lasts.
    let out = AudioOut::open(&config("dummy"), Source::slow(Duration::from_millis(60)));
    assert!(wait_for(|| out.stats().calls >= 3));
    let stats = out.stats();
    assert!(stats.missed >= 3, "{stats:?}");
}
