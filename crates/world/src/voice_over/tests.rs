use std::sync::Arc;

use mudwright_assets::{KindRegistry, PackageStack, step2};
use mudwright_audio::{Listener, MixConfig, Mixer, sound_kind};
use mudwright_content::RunValue;
use mudwright_core::WorkerPool;

use super::*;
use crate::dialogue::{
    DialogueSettings, LineAdvance, Shown, advance_line, pass_line_time, pick_choice, shown,
    skip_line,
};
use crate::ids::placed_id;
use crate::npc::tests::Sim;
use crate::testkit::{Dir, logs, place};

const RATE: u32 = 48_000;
const DT: f64 = 1.0 / 60.0;
/// The level of a clip's constant samples, and of the next line's, which has the other sign.
const LEVEL: i16 = 8_000;

/// A mono 48 kHz WAV file of `seconds` of the constant sample `level`, so the output shows
/// exactly where the clip plays.
fn wav(seconds: f64, level: i16) -> Vec<u8> {
    let frames = (seconds * f64::from(RATE)).round() as u32;
    let data = frames * 2;
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for _ in 0..frames {
        out.extend_from_slice(&level.to_le_bytes());
    }
    out
}

const SMITH: &str = r#"[[character]]
id = "smith"
name = "Smith"
body = "bodies/smith"

[[vars]]
id = "world"
vars = { asked = false }
"#;

fn smith() -> u64 {
    placed_id("home", "s")
}

/// A conversation with the smith 1 m from the player at the origin, its clips cooked from
/// `voice/en/game/` in a development build, both audio halves, and voice-over in English.
struct Kit {
    s: Sim,
    _src: Dir,
    _cache: Dir,
    pool: WorkerPool<Assets>,
    assets: Assets,
    audio: Audio,
    mixer: Mixer,
    vo: VoiceOver,
    /// Whether an output device mixes; without one, nothing does.
    device: bool,
}

impl Kit {
    /// `clips` are source files by line tag.
    fn new(dialogue: &str, clips: &[(&str, Vec<u8>)]) -> Self {
        let src = Dir::new();
        for (tag, bytes) in clips {
            let path = src.0.join(format!("voice/en/game/{tag}.wav"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let cache = Dir::new();
        let mut kinds = KindRegistry::new();
        kinds.register(sound_kind());
        let assets = Assets::with_sources(
            Arc::new(kinds),
            Arc::new(PackageStack::new()),
            &src.0,
            &cache.0,
            4,
        );
        let people = place(
            "home",
            0.0,
            "",
            "{ id = \"s\", position = [1, 0, 0], defines = \"smith\" }",
            "tex/other",
        );
        let mut s = Sim::new(&format!("{SMITH}{people}\n#!dlg\n{dialogue}"));
        s.f.update(0.0);
        s.f.settle();
        s.player(Vec3::ZERO);
        s.f.world.resource_mut::<DialogueSettings>().advance = LineAdvance::Auto;
        s.f.world.insert_resource(VoiceClips::new());
        let (mut audio, mixer) = Audio::open(MixConfig::default());
        audio.set_listener(Listener::default());
        let mut vo = VoiceOver::new(VoiceSettings::default());
        vo.set_language(Some("en"));
        Self {
            s,
            _src: src,
            _cache: cache,
            pool: WorkerPool::with_logical_cores(4),
            assets,
            audio,
            mixer,
            vo,
            device: true,
        }
    }

    /// Runs the assets crate until every cook, read, and load has finished.
    fn settle(&mut self) {
        loop {
            step2(&mut self.pool, &mut self.assets);
            if self.pool.pending() == 0 {
                step2(&mut self.pool, &mut self.assets);
                if self.pool.pending() == 0 {
                    return;
                }
            }
            self.pool.wait_for_results(1);
        }
    }

    /// One frame of `dt`: the assets crate's step, the line's real time, a tick, then step 6
    /// with voice-over and the flush, and `dt` of output mixed if a device works. Returns the
    /// output, left and right summed.
    fn frame(&mut self, dt: f64) -> Vec<f32> {
        self.settle();
        let d = Duration::from_secs_f64(dt);
        pass_line_time(&self.s.f.world, d);
        self.s.tick();
        self.vo.update(
            &self.s.f.world,
            &self.s.f.streaming,
            1.0,
            d,
            &mut self.assets,
            &mut self.audio,
        );
        self.audio.stream(&mut self.assets);
        self.audio.flush(dt);
        if !self.device {
            return Vec::new();
        }
        let frames = (dt * f64::from(RATE)).round() as usize;
        let mut out = vec![0.0; frames * 2];
        for chunk in out.chunks_mut(960) {
            self.mixer.mix(chunk);
            self.audio.poll();
        }
        out.chunks(2).map(|c| c[0] + c[1]).collect()
    }

    /// Starts the conversation and picks the topic `menu`.
    fn talk(&mut self, menu: &str) {
        self.s
            .effect("start_conversation", vec![RunValue::Entity(smith())]);
        self.frame(DT);
        let index = match shown(&self.s.f.world) {
            Shown::Menu(items, _) => items.iter().position(|(t, _)| t == menu).unwrap(),
            other => panic!("not at the menu: {other:?}"),
        };
        pick_choice(&self.s.f.world, index);
    }

    /// Frames of 1/60 s until the shown element changes, at most `limit`, with their output.
    fn until_next(&mut self, limit: usize) -> (usize, Vec<f32>) {
        let before = shown(&self.s.f.world);
        let mut out = Vec::new();
        for n in 1..=limit {
            out.extend(self.frame(DT));
            if shown(&self.s.f.world) != before {
                return (n, out);
            }
        }
        panic!("the shown element didn't change in {limit} frames: {before:?}");
    }
}

fn line(kit: &Kit) -> String {
    match shown(&kit.s.f.world) {
        Shown::Line { text, .. } => text,
        other => panic!("no line: {other:?}"),
    }
}

const VOICED: &str = r#"dialogue v
topic speak for smith
  menu "Speak"
  speaker: A voiced line. #line:vvvvv1
  speaker: After it. #line:vvvvv2
"#;

/// Whether a sample is the clip's: silence is below a hundredth of its level.
fn audible(s: f32) -> bool {
    s.abs() > 0.01 * f32::from(LEVEL) / 32_768.0
}

// req: ENG-AUD-002, ENG-DLG-045
#[test]
fn without_an_output_device_a_voiced_line_lasts_its_cooked_clip_length() {
    for advance in [LineAdvance::Auto, LineAdvance::Wait] {
        let mut kit = Kit::new(VOICED, &[("vvvvv1", wav(4.0, LEVEL))]);
        kit.device = false;
        kit.s.f.world.resource_mut::<DialogueSettings>().advance = advance;
        kit.talk("Speak");
        kit.until_next(30);
        assert_eq!(line(&kit), "A voiced line.");
        // The clip plays though nothing mixes it.
        assert_eq!(kit.vo.playing().len(), 1);
        match advance {
            LineAdvance::Auto => {
                // 4 s ± one tick at 60 Hz.
                let (frames, _) = kit.until_next(400);
                assert!((239..=241).contains(&frames), "{frames} frames");
                assert_eq!(line(&kit), "After it.");
            }
            LineAdvance::Wait => {
                // The advance command is ignored while the clip plays, up to 3.9 s; then the
                // line waits 60 s more without input.
                for _ in 0..234 {
                    advance_line(&kit.s.f.world);
                    kit.frame(DT);
                }
                for _ in 0..(6 + 3_600) {
                    kit.frame(DT);
                }
                assert_eq!(line(&kit), "A voiced line.");
                advance_line(&kit.s.f.world);
                kit.frame(DT);
                assert_eq!(line(&kit), "After it.");
            }
        }
    }
}

// req: ENG-DLG-045
#[test]
fn with_the_advance_setting_a_voiced_line_advances_within_one_tick_of_its_clips_end() {
    let mut kit = Kit::new(VOICED, &[("vvvvv1", wav(4.0, LEVEL))]);
    kit.talk("Speak");
    let (_, out) = kit.until_next(30);
    assert_eq!(line(&kit), "A voiced line.");
    // The clip starts in the frame the line does.
    let frame = (DT * f64::from(RATE)).round() as usize;
    assert!(out[out.len() - frame..].iter().any(|&s| audible(s)));
    let (frames, out) = kit.until_next(400);
    assert_eq!(line(&kit), "After it.");
    let end = out.iter().rposition(|&s| audible(s)).unwrap() + 1;
    let line_end = (frames - 1) * frame;
    let apart = line_end.abs_diff(end) as f64 / f64::from(RATE);
    assert!(apart <= DT, "the line ends {apart} s from its clip");
}

// req: ENG-DLG-046
#[test]
fn a_skip_1_s_into_a_voiced_line_shows_the_next_one_at_once_and_stops_its_clip() {
    let mut kit = Kit::new(VOICED, &[("vvvvv1", wav(4.0, LEVEL))]);
    kit.s.f.world.resource_mut::<DialogueSettings>().advance = LineAdvance::Wait;
    kit.talk("Speak");
    kit.until_next(30);
    for _ in 0..60 {
        let out = kit.frame(DT);
        assert!(out.iter().all(|&s| audible(s)), "the clip plays");
    }
    skip_line(&kit.s.f.world);
    let out = kit.frame(DT);
    assert_eq!(line(&kit), "After it.");
    // The clip fades out within the frame and stays silent.
    assert!(!audible(*out.last().unwrap()));
    for _ in 0..30 {
        assert!(kit.frame(DT).iter().all(|&s| !audible(s)));
    }
    assert!(kit.vo.playing().is_empty());
    assert_eq!(kit.audio.live_voices(), 0);
}

// req: ENG-AUD-045
#[test]
fn a_line_whose_clip_failed_to_cook_lasts_its_reading_time_and_one_error_names_the_file() {
    logs::start();
    let mut kit = Kit::new(VOICED, &[("vvvvv1", b"RIFF, but not a WAV file".to_vec())]);
    kit.talk("Speak");
    let (waited, _) = kit.until_next(30);
    assert_eq!(line(&kit), "A voiced line.");
    assert!(
        waited <= 2,
        "the line didn't wait for a clip: {waited} frames"
    );
    let (frames, out) = kit.until_next(400);
    // 1 s plus 14 times 0.05 s: 1.7 s, 102 frames ± one tick.
    assert!((101..=103).contains(&frames), "{frames} frames");
    assert!(out.iter().all(|&s| !audible(s)), "no clip plays");
    let errors: Vec<String> = logs::at(log::Level::Error)
        .into_iter()
        .filter(|e| e.contains("vvvvv1"))
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("voice/en/game/vvvvv1"), "{errors:?}");
}

/// The lengths of the 100 lines: 1 s to 10 s, in tenths of a second.
fn lengths() -> Vec<f64> {
    (0..100u32)
        .map(|k| 1.0 + f64::from(k * 37 % 91) / 10.0)
        .collect()
}

/// Where each clip plays in the output, as runs of samples of one sign; each clip's samples
/// have the other sign of its neighbors'.
#[derive(Default)]
struct Runs {
    at: usize,
    /// The sign and start of the run being read.
    open: Option<(bool, usize)>,
    /// Each finished run: its sign, start, and end.
    done: Vec<(bool, usize, usize)>,
}

impl Runs {
    fn read(&mut self, out: &[f32]) {
        for &s in out {
            let sign = audible(s).then_some(s > 0.0);
            match (self.open, sign) {
                (Some((open, _)), Some(now)) if open == now => {}
                (Some((open, start)), _) => {
                    self.done.push((open, start, self.at));
                    self.open = sign.map(|now| (now, self.at));
                }
                (None, Some(now)) => self.open = Some((now, self.at)),
                (None, None) => {}
            }
            self.at += 1;
        }
    }
}

// req: ENG-AUD-047
#[test]
fn across_100_voiced_lines_with_stalls_each_line_ends_within_50_ms_of_its_clip() {
    let lengths = lengths();
    let mut dialogue = String::from("dialogue many\ntopic hundred for smith\n  menu \"All\"\n");
    let mut clips = Vec::new();
    for (k, &len) in lengths.iter().enumerate() {
        let tag = format!("line{k:02}");
        dialogue.push_str(&format!("  speaker: Line {k}. #line:{tag}\n"));
        let level = if k % 2 == 0 { LEVEL } else { -LEVEL };
        clips.push((tag, wav(len, level)));
    }
    let clips: Vec<(&str, Vec<u8>)> = clips.iter().map(|(t, b)| (t.as_str(), b.clone())).collect();
    let mut kit = Kit::new(&dialogue, &clips);
    kit.talk("All");
    let mut runs = Runs::default();
    let (_, out) = kit.until_next(30);
    runs.read(&out);
    let frame = (DT * f64::from(RATE)).round() as usize;
    // Each line's end, in output frames: where the frame in which the next one shows starts.
    let mut ends = Vec::new();
    for (k, &len) in lengths.iter().enumerate() {
        assert_eq!(line(&kit), format!("Line {k}."));
        // Every fourth line of 2 s or more stalls the main thread for 1 s, 0.5 s in, while
        // the output plays on.
        let stall = k % 4 == 1 && len >= 2.0;
        let before = shown(&kit.s.f.world);
        let mut frames = 0;
        loop {
            let dt = if stall && frames == 30 { 1.0 } else { DT };
            let start = runs.at;
            let out = kit.frame(dt);
            runs.read(&out);
            frames += 1;
            if shown(&kit.s.f.world) != before {
                ends.push(start);
                break;
            }
            assert!(frames < 700, "line {k} never ended");
        }
    }
    runs.read(&vec![0.0; frame]);
    assert_eq!(runs.done.len(), 100, "one run per clip");
    for (k, (&(sign, _, end), &line_end)) in runs.done.iter().zip(&ends).enumerate() {
        assert_eq!(sign, k % 2 == 0, "clip {k} plays in its place");
        let apart = line_end.abs_diff(end) as f64 / f64::from(RATE);
        assert!(apart <= 0.05, "line {k} ends {apart} s from its clip");
    }
}

/// A `do` before the voiced line, so its clip is first wanted one step before the line.
const AFTER_DO: &str = r#"dialogue d
topic speak for smith
  menu "Speak"
  do vars.world.asked = true
  speaker: A voiced line. #line:vvvvv1
  speaker: After it. #line:vvvvv2
"#;

// req: ENG-AUD-047
#[test]
fn a_clip_read_150_ms_late_starts_with_its_line_and_one_300_ms_late_doesnt_play() {
    // 150 ms: the line waits for its clip, and both start in the same frame.
    let mut kit = Kit::new(AFTER_DO, &[("vvvvv1", wav(4.0, LEVEL))]);
    kit.vo.set_read_delay(Duration::from_millis(150));
    kit.talk("Speak");
    let (waited, out) = kit.until_next(60);
    assert_eq!(line(&kit), "A voiced line.");
    assert!(waited >= 8, "the line waited {waited} frames for its clip");
    let frame = (DT * f64::from(RATE)).round() as usize;
    let first = out.iter().position(|&s| audible(s)).unwrap();
    assert!(first >= out.len() - frame, "the clip starts with its line");
    let (frames, _) = kit.until_next(400);
    assert!((239..=241).contains(&frames), "{frames} frames");

    // 300 ms: after 200 ms the line starts on its reading time, and the clip never plays.
    let mut kit = Kit::new(AFTER_DO, &[("vvvvv1", wav(4.0, LEVEL))]);
    kit.vo.set_read_delay(Duration::from_millis(300));
    kit.talk("Speak");
    let (waited, out) = kit.until_next(60);
    assert_eq!(line(&kit), "A voiced line.");
    assert!((12..=15).contains(&waited), "it waited {waited} frames");
    let (frames, more) = kit.until_next(400);
    // 1 s plus 14 times 0.05 s: 1.7 s, 102 frames ± one tick.
    assert!((101..=103).contains(&frames), "{frames} frames");
    assert!(
        out.iter().chain(&more).all(|&s| !audible(s)),
        "no clip plays"
    );
}
