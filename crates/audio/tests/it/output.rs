//! The mixer behind the platform crate's audio output, with no output device (ENG-AUD,
//! Output devices).

use std::f64::consts::TAU;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mudwright_audio::{Audio, MixConfig, Play, SoundData};
use mudwright_platform::{AudioOut, OutputConfig, OutputDevice};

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

// req: ENG-AUD-033
#[test]
fn without_a_device_voices_start_and_end_on_time_and_one_warning_is_logged() {
    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Warn);
    let (mut audio, mixer) = Audio::open(MixConfig::default());
    let out = AudioOut::open(
        &OutputConfig {
            driver: Some("no-such-driver".to_owned()),
            ..OutputConfig::default()
        },
        Box::new(mixer),
    );
    assert_eq!(out.device(), OutputDevice::Silent);

    let rate = 48_000;
    let samples = (0..rate * 2 / 5)
        .map(|i| ((TAU * 1_000.0 * f64::from(i) / f64::from(rate)).sin() * 16_000.0) as i16)
        .collect();
    let voice = audio.play(
        Arc::new(SoundData::new(rate, 1, samples).unwrap()),
        Play::default(),
    );

    // Frames of about 1/60 s, flushing and reading reports as the main loop does.
    let start = Instant::now();
    let mut last = start;
    let (mut started, mut ended) = (None, None);
    while ended.is_none() && start.elapsed() < Duration::from_secs(5) {
        let now = Instant::now();
        audio.flush((now - last).as_secs_f64());
        last = now;
        audio.poll();
        if started.is_none() && audio.position(voice).is_some_and(|p| p > 0.0) {
            started = Some(start.elapsed().as_secs_f64());
        }
        if !audio.is_live(voice) {
            ended = Some(start.elapsed().as_secs_f64());
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    let started = started.expect("the voice started");
    let ended = ended.expect("the voice ended");
    assert!(started <= 0.1, "the voice started after {started} s");
    assert!(
        (0.35..=0.6).contains(&ended),
        "a 0.4 s voice ended after {ended} s"
    );
    let warnings = WARNINGS.lock().unwrap().clone();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("no audio output device"),
        "{warnings:?}"
    );
}
