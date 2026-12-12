use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;
use std::sync::Arc;

use mudwright_assets::{KindRegistry, PackageStack, step2};
use mudwright_audio::{AudioMode, Listener, MixConfig, Mixer, SoundData, SoundSource, sound_kind};
use mudwright_content::{RunValue, VoiceChoice, installed_voices, voice_language};
use mudwright_core::WorkerPool;
use mudwright_core::math::Quat;
use mudwright_physics::{BodyDesc, BodyKind, Layer, Layers, Owner, PhysicsWorld, Pose, Shape};

use super::*;
use crate::access::lend;
use crate::dialogue::{
    DialogueSettings, LineAdvance, Shown, advance_line, barks, freeze_line, pass_line_time,
    pick_choice, request_end, shown, skip_line, step_conversation_ui,
};
use crate::footsteps::{FOOTSTEP_ENTRY, Footstep};
use crate::ids::placed_id;
use crate::listening::{Listening, blocked};
use crate::npc::tests::Sim;
use crate::physics::Physics;
use crate::sound_event::define_sound_events;
use crate::sounds::SoundQueue;
use crate::state::{capture, encode_body, schema_of};
use crate::testkit::{Dir, logs, place};
use crate::world_audio::WorldAudio;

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

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"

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
    /// The camera, which [`Self::listening`] moves the listener to each frame.
    listener: Listener,
    /// The listener's step-6 work, if the test runs it.
    listening: Option<Listening>,
    /// How many frames each NPC's bark subtitle has shown, by persistent ID.
    bark_frames: BTreeMap<u64, usize>,
    /// The world layer's other audio, if the test runs it in step 6.
    world_audio: Option<WorldAudio>,
    /// The footsteps the world layer's audio played.
    steps_played: usize,
    /// The sound of every music track and ambience bed, if the test plays them.
    track: Option<SoundSource>,
    /// Each step 6's time, from voice-over's update to the flush.
    step6_times: Vec<Duration>,
}

impl Kit {
    /// `clips` are source files by line tag.
    fn new(dialogue: &str, clips: &[(&str, Vec<u8>)]) -> Self {
        Self::with_people(dialogue, clips, "")
    }

    /// As [`Self::new`], with more placed entities after the smith, each starting with `, `.
    fn with_people(dialogue: &str, clips: &[(&str, Vec<u8>)], more: &str) -> Self {
        Self::with_content(dialogue, clips, more, "")
    }

    /// As [`Self::with_people`], with more content entries.
    fn with_content(dialogue: &str, clips: &[(&str, Vec<u8>)], more: &str, toml: &str) -> Self {
        let src = Dir::new();
        for (tag, bytes) in clips {
            // A tag `de/<tag>` is a clip of another voice language.
            let (language, tag) = tag.split_once('/').unwrap_or(("en", tag));
            let path = src.0.join(format!("voice/{language}/game/{tag}.wav"));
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
            &format!("{{ id = \"s\", position = [1, 0, 0], defines = \"smith\" }}{more}"),
            "tex/other",
        );
        let mut s = Sim::new(&format!("{SMITH}{toml}{people}\n#!dlg\n{dialogue}"));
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
            listener: Listener::default(),
            listening: None,
            bark_frames: BTreeMap::new(),
            world_audio: None,
            steps_played: 0,
            track: None,
            step6_times: Vec::new(),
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
        pass_line_time(&self.s.f.world, Duration::from_secs_f64(dt));
        self.s.tick();
        self.step6(dt)
    }

    /// One frame of `dt` in Paused with a pause menu over the dialogue screen, or in Hold:
    /// no tick runs and the line's time doesn't count; the runtime steps at the end of the UI
    /// update, then step 6 runs as in [`Self::frame`].
    fn frozen_frame(&mut self, dt: f64) -> Vec<f32> {
        self.settle();
        freeze_line(&self.s.f.world);
        lend(
            &mut self.s.f.world,
            &mut self.s.f.streaming,
            step_conversation_ui,
        );
        self.step6(dt)
    }

    /// Step 6 of a frame of `dt`: voice-over, the listener's work if the test runs it, the
    /// flush, and the mix; and the bark subtitles shown in the frame are counted.
    fn step6(&mut self, dt: f64) -> Vec<f32> {
        for (npc, _, _) in barks(&self.s.f.world) {
            *self.bark_frames.entry(npc).or_default() += 1;
        }
        let start = std::time::Instant::now();
        let d = Duration::from_secs_f64(dt);
        self.vo.update(
            &self.s.f.world,
            &self.s.f.streaming,
            1.0,
            d,
            &mut self.assets,
            &mut self.audio,
        );
        if let Some(world_audio) = self.world_audio.as_mut() {
            let track = &self.track;
            world_audio.update(
                &self.s.f.world,
                Some(&self.s.f.streaming),
                1.0,
                &mut self.audio,
                dt,
                &mut |_| track.clone(),
            );
            self.steps_played += world_audio.sounds.played().len();
        }
        if let Some(listening) = self.listening.as_mut() {
            listening.update(
                &self.s.f.world,
                &self.s.f.streaming,
                self.listener,
                &mut self.audio,
                dt,
            );
        }
        self.audio.stream(&mut self.assets);
        self.audio.flush(dt);
        self.step6_times.push(start.elapsed());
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

/// The voice language a player's choice plays, given the clip paths installed.
fn voice_of(choice: &VoiceChoice, text: &str, paths: &[&str]) -> Option<String> {
    let installed = installed_voices(paths.iter().copied(), &["en", "de"]);
    voice_language(choice, text, &installed)
}

/// Whether most samples have the sign of `level`: which language's clip plays.
fn plays(out: &[f32], level: i16) -> bool {
    let heard = out.iter().filter(|&&s| audible(s)).count();
    let matching = out
        .iter()
        .filter(|&&s| audible(s) && (s > 0.0) == (level > 0))
        .count();
    heard > 0 && matching == heard
}

// req: ENG-LOC-024
#[test]
fn with_english_text_and_german_voice_a_line_plays_the_german_clip_until_english_is_set() {
    // English clips have a positive level, German ones a negative one.
    let clips = [
        ("vvvvv1", wav(2.0, LEVEL)),
        ("vvvvv2", wav(2.0, LEVEL)),
        ("de/vvvvv1", wav(2.0, -LEVEL)),
        ("de/vvvvv2", wav(2.0, -LEVEL)),
    ];
    let paths = [
        "voice/en/game/vvvvv1",
        "voice/en/game/vvvvv2",
        "voice/de/game/vvvvv1",
        "voice/de/game/vvvvv2",
    ];
    let mut kit = Kit::new(VOICED, &clips);
    let german = VoiceChoice::Language("de".into());
    kit.vo
        .set_language(voice_of(&german, "en", &paths).as_deref());
    kit.talk("Speak");
    kit.until_next(30);
    // The English subtitle shows, with `voice/de/game/vvvvv1` playing.
    assert_eq!(line(&kit), "A voiced line.");
    let mut out = Vec::new();
    for _ in 0..30 {
        out.extend(kit.frame(DT));
    }
    assert!(plays(&out, -LEVEL), "the German clip plays");
    // Setting English mid-line lets the German clip play to its end; the next line is
    // English.
    let english = VoiceChoice::Language("en".into());
    kit.vo
        .set_language(voice_of(&english, "en", &paths).as_deref());
    let (frames, out) = kit.until_next(400);
    assert_eq!(line(&kit), "After it.");
    // The output of the frames before the next line shows, about 1.5 s.
    let frame = (DT * f64::from(RATE)).round() as usize;
    let before = &out[..out.len() - frame];
    assert!(frames > 80, "the line lasts its clip: {frames} frames");
    assert!(plays(before, -LEVEL), "the German clip plays to its end");
    let mut out = Vec::new();
    for _ in 0..30 {
        out.extend(kit.frame(DT));
    }
    assert!(plays(&out, LEVEL), "the next line's English clip plays");
}

// req: ENG-LOC-025
#[test]
fn same_as_text_plays_german_clips_for_english_text_until_the_english_package_is_installed() {
    let clips = [("vvvvv1", wav(2.0, LEVEL)), ("de/vvvvv1", wav(2.0, -LEVEL))];
    let same = VoiceChoice::SameAsText;
    for (paths, level) in [
        (&["voice/de/game/vvvvv1"][..], -LEVEL),
        (&["voice/de/game/vvvvv1", "voice/en/game/vvvvv1"][..], LEVEL),
    ] {
        let mut kit = Kit::new(VOICED, &clips);
        kit.vo.set_language(voice_of(&same, "en", paths).as_deref());
        kit.talk("Speak");
        kit.until_next(30);
        let mut out = Vec::new();
        for _ in 0..30 {
            out.extend(kit.frame(DT));
        }
        assert!(plays(&out, level), "the clip of level {level} plays");
    }
}

// req: ENG-LOC-019
#[test]
fn with_the_german_voice_package_missing_a_line_shows_its_subtitle_without_a_clip_or_a_report() {
    logs::start();
    // Only the English package is installed, and the player chose German voices.
    let mut kit = Kit::new(VOICED, &[("vvvvv1", wav(2.0, LEVEL))]);
    let german = VoiceChoice::Language("de".into());
    kit.vo
        .set_language(voice_of(&german, "de", &["voice/en/game/vvvvv1"]).as_deref());
    kit.talk("Speak");
    kit.until_next(30);
    assert_eq!(line(&kit), "A voiced line.");
    let (frames, out) = kit.until_next(400);
    // The line lasts its reading time: 1 s plus 14 times 0.05 s, 102 frames ± one tick.
    assert!((101..=103).contains(&frames), "{frames} frames");
    assert!(out.iter().all(|&s| !audible(s)), "no clip plays");
    assert!(logs::at(log::Level::Warn).is_empty());
    assert!(logs::at(log::Level::Error).is_empty());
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

/// The level in dB of stereo output summed to mono, from its mean square.
fn level_db(out: &[f32]) -> f64 {
    let sum: f64 = out.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    10.0 * (sum / out.len() as f64).log10()
}

/// Output samples in 0.1 s, 20 cycles of the music's 200 Hz.
const WINDOW: usize = 4_800;

/// The level in dB of the 200 Hz component of the output's last 0.1 s. A clip's constant
/// samples add nothing to it, since the window holds whole cycles.
fn music_db(out: &[f32]) -> f64 {
    let window = &out[out.len() - WINDOW..];
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &s) in window.iter().enumerate() {
        let w = TAU * 200.0 * i as f64 / f64::from(RATE);
        re += f64::from(s) * w.cos();
        im += f64::from(s) * w.sin();
    }
    20.0 * ((re * re + im * im).sqrt() / WINDOW as f64).log10()
}

/// Frames of 1/60 s for `seconds`, with their output.
fn run(kit: &mut Kit, seconds: f64) -> Vec<f32> {
    let mut out = Vec::new();
    for _ in 0..(seconds / DT).round() as usize {
        out.extend(kit.frame(DT));
    }
    out
}

/// Frozen frames of 1/60 s for `seconds`, with their output.
fn frozen(kit: &mut Kit, seconds: f64) -> Vec<f32> {
    let mut out = Vec::new();
    for _ in 0..(seconds / DT).round() as usize {
        out.extend(kit.frozen_frame(DT));
    }
    out
}

/// Opens or closes a pause menu: the audio crate holds world sounds, which a line's clip
/// isn't, while the menu is open.
fn pause_menu(kit: &mut Kit, open: bool) {
    kit.audio.set_mode(AudioMode {
        hold_world: open,
        ..AudioMode::default()
    });
}

/// Where the smith speaks from: 1.6 m above its origin, since its body has no skeleton.
const SMITH_SPEAKS: Vec3 = Vec3::new(1.0, HEAD_HEIGHT, 0.0);

// req: ENG-AUD-029
#[test]
fn a_voiced_line_measures_within_0_5_db_with_and_without_a_wall_between_the_camera_and_the_speaker()
{
    // A camera 4 m behind the speaker, and a scenery-like wall on the World layer 0.3 m thick
    // halfway between them.
    let camera = Listener {
        position: Vec3::new(-3.0, 1.6, 0.0),
        rotation: Quat::IDENTITY,
    };
    let level = |wall: bool| {
        let mut kit = Kit::new(VOICED, &[("vvvvv1", wav(4.0, LEVEL))]);
        let mut physics = Physics::new(PhysicsWorld::new(Layers::new(), DT as f32));
        if wall {
            let slab = Shape::Box {
                half_extents: Vec3::new(0.15, 2.0, 2.0),
            };
            let at = Pose::at(Vec3::new(-1.0, 2.0, 0.0));
            let desc = BodyDesc::new(BodyKind::Static, at, slab, Layer::WORLD, Owner::Entity(0));
            physics.world.add_body(desc).unwrap();
        }
        assert_eq!(
            blocked(&physics.world, camera.position, SMITH_SPEAKS, None),
            wall
        );
        kit.s.f.world.insert_resource(physics);
        kit.listener = camera;
        kit.listening = Some(Listening::new());
        kit.talk("Speak");
        kit.until_next(30);
        assert_eq!(line(&kit), "A voiced line.");
        let out = run(&mut kit, 1.0);
        // The clip plays from its speaker.
        let lines: Vec<&Playing> = kit.vo.playing.iter().filter(|p| !p.bark).collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].at.distance(SMITH_SPEAKS) < 1e-4, "{}", lines[0].at);
        level_db(&out[out.len() - WINDOW..])
    };
    let clear = level(false);
    let walled = level(true);
    assert!(clear > -40.0, "the line is heard: {clear} dB");
    assert!(
        (clear - walled).abs() <= 0.5,
        "{clear} dB without the wall, {walled} dB with it"
    );
}

// req: ENG-AUD-021
#[test]
fn a_pause_menu_2_s_into_a_4_s_voiced_line_freezes_it_and_its_clip_until_it_closes() {
    let mut kit = Kit::new(VOICED, &[("vvvvv1", wav(4.0, LEVEL))]);
    kit.talk("Speak");
    let (_, out) = kit.until_next(30);
    assert_eq!(line(&kit), "A voiced line.");
    let mut heard = out.iter().filter(|&&s| audible(s)).count();
    // 2 s of the line.
    let out = run(&mut kit, 2.0);
    assert!(out.iter().all(|&s| audible(s)), "the clip plays");
    heard += out.len();

    // A pause menu for 10 s: no tick runs, the line holds, and its clip pauses, fading out
    // within the first frame.
    pause_menu(&mut kit, true);
    let first = kit.frozen_frame(DT);
    heard += first.iter().filter(|&&s| audible(s)).count();
    assert!(!audible(*first.last().unwrap()));
    let out = frozen(&mut kit, 10.0 - DT);
    assert!(out.iter().all(|&s| !audible(s)), "the clip is paused");
    assert_eq!(line(&kit), "A voiced line.");
    assert_eq!(kit.vo.playing().len(), 1, "the clip waits, paused");
    // The clip stopped 2 s in, give or take the frame it started in before its line's time
    // counts.
    let at = kit.audio.position(kit.vo.playing()[0]).unwrap();
    assert!((at - 2.0).abs() <= DT + 0.005, "the clip paused {at} s in");

    // Closing it: the line advances 2 s ± one tick later, and its clip plays its rest.
    pause_menu(&mut kit, false);
    let (frames, out) = kit.until_next(400);
    assert_eq!(line(&kit), "After it.");
    assert!(
        (119..=121).contains(&frames),
        "{frames} frames after closing"
    );
    let rest = out.iter().filter(|&&s| audible(s)).count();
    let rest_s = rest as f64 / f64::from(RATE);
    assert!(
        (rest_s - (4.0 - at)).abs() <= 0.005,
        "{rest_s} s after closing, from {at} s in"
    );
    heard += rest;
    let total = heard as f64 / f64::from(RATE);
    assert!((total - 4.0).abs() <= 0.01, "{total} s of the clip in all");
}

/// A voiced line, and a node a bark plays with a voiced line.
const VOICED_BARK: &str = r#"dialogue v
topic speak for smith
  menu "Speak"
  speaker: A voiced line. #line:vvvvv1
  speaker: After it. #line:vvvvv2
node shout
  speaker: Over here! #line:bark01
"#;

fn say(kit: &mut Kit, npc: u64) {
    kit.s.effect(
        "say",
        vec![
            RunValue::Entity(npc),
            RunValue::SubEntry("dialogue".into(), "v".into(), "shout".into()),
        ],
    );
}

/// A looping 200 Hz music voice at a quarter of full scale.
fn play_music(kit: &mut Kit) {
    let samples = (0..RATE)
        .map(|i| {
            let s = 0.25 * (TAU * 200.0 * f64::from(i) / f64::from(RATE)).sin();
            (s * 32_767.0).round() as i16
        })
        .collect();
    let music = Arc::new(SoundData::new(RATE, 1, samples).unwrap());
    kit.audio.play(
        music,
        Play {
            class: VoiceClass::Music,
            bus: Bus::Music,
            looping: true,
            ..Play::default()
        },
    );
}

// req: ENG-AUD-017
#[test]
fn a_voiced_line_ducks_music_by_6_db_until_it_ends_and_not_while_paused_or_from_a_far_bark() {
    let mut kit = Kit::new(VOICED_BARK, &[("vvvvv1", wav(4.0, LEVEL))]);
    play_music(&mut kit);
    let before = music_db(&run(&mut kit, 0.5));

    // During the line, 0.5 s in.
    kit.talk("Speak");
    kit.until_next(30);
    assert_eq!(line(&kit), "A voiced line.");
    let ducked = music_db(&run(&mut kit, 0.5));
    let depth = before - ducked;
    assert!((depth - 6.0).abs() <= 0.5, "ducked by {depth} dB");

    // Paused with its line, the clip doesn't duck.
    pause_menu(&mut kit, true);
    let paused = music_db(&frozen(&mut kit, 1.1));
    assert!(
        (paused - before).abs() <= 0.5,
        "{paused} dB paused, {before} dB before"
    );
    pause_menu(&mut kit, false);
    let ducked = music_db(&run(&mut kit, 0.5));
    assert!(before - ducked > 5.5, "ducked again: {ducked} dB");

    // Within 1.1 s of the line's end, the music is back.
    kit.until_next(400);
    assert_eq!(line(&kit), "After it.");
    let after = music_db(&run(&mut kit, 1.1));
    assert!(
        (after - before).abs() <= 0.5,
        "{after} dB 1.1 s after the line, {before} dB before"
    );

    // A bark 36 m away, beyond its 30 m maximum distance, keeps its time but doesn't duck.
    let mut kit = Kit::new(VOICED_BARK, &[("bark01", wav(3.0, LEVEL))]);
    play_music(&mut kit);
    kit.audio.set_listener(Listener {
        position: SMITH_SPEAKS + Vec3::new(0.0, 0.0, 36.0),
        rotation: Quat::IDENTITY,
    });
    let before = music_db(&run(&mut kit, 0.5));
    say(&mut kit, smith());
    let mut barked = 0;
    let mut out = Vec::new();
    for _ in 0..240 {
        out.extend(kit.frame(DT));
        if kit.vo.playing.iter().any(|p| p.bark) {
            barked += 1;
            // Each 0.1 s window of the bark: six frames.
            if barked % 6 == 0 {
                let db = music_db(&out);
                assert!((db - before).abs() <= 0.5, "{db} dB during the far bark");
            }
        }
    }
    assert!(
        (179..=181).contains(&barked),
        "the bark played {barked} frames"
    );
}

/// The guards' distances from the listener, in meters, which their IDs name.
const GUARDS: [u32; 6] = [5, 10, 15, 20, 8, 25];

fn guard(metres: u32) -> u64 {
    placed_id("home", &format!("g{metres}"))
}

/// The guards whose bark clips have a real voice.
fn real_barks(kit: &Kit) -> BTreeSet<u64> {
    kit.vo
        .playing
        .iter()
        .filter(|p| p.bark && kit.audio.is_real(p.voice))
        .filter_map(|p| p.by)
        .collect()
}

fn guards(metres: &[u32]) -> BTreeSet<u64> {
    metres.iter().map(|&m| guard(m)).collect()
}

// req: ENG-AUD-050
#[test]
fn a_line_cuts_off_the_farthest_of_four_barks_and_cut_off_or_dropped_barks_keep_their_subtitles() {
    let more: String = GUARDS
        .iter()
        .map(|m| format!(", {{ id = \"g{m}\", position = [0, 0, -{m}], defines = \"guard\" }}"))
        .collect();
    let mut kit = Kit::with_people(
        VOICED_BARK,
        &[("vvvvv1", wav(4.0, LEVEL)), ("bark01", wav(6.0, LEVEL))],
        &more,
    );
    // The listener at the guards' head height, so each bark is as far as its guard.
    kit.audio.set_listener(Listener {
        position: Vec3::new(0.0, HEAD_HEIGHT, 0.0),
        rotation: Quat::IDENTITY,
    });
    for m in [5, 10, 15, 20] {
        say(&mut kit, guard(m));
    }
    run(&mut kit, 0.25);
    assert_eq!(real_barks(&kit), guards(&[5, 10, 15, 20]));

    // The line takes the 20 m bark's slot and plays from the next frame.
    kit.talk("Speak");
    kit.until_next(30);
    assert_eq!(line(&kit), "A voiced line.");
    kit.frame(DT);
    let line_voice = kit.vo.playing.iter().find(|p| !p.bark).unwrap().voice;
    assert!(kit.audio.is_real(line_voice));
    assert_eq!(real_barks(&kit), guards(&[5, 10, 15]));

    // A bark at 8 m replaces the 15 m one; one at 25 m, farther than all, is dropped.
    say(&mut kit, guard(8));
    run(&mut kit, 0.1);
    assert_eq!(real_barks(&kit), guards(&[5, 8, 10]));
    say(&mut kit, guard(25));
    run(&mut kit, 0.1);
    assert_eq!(real_barks(&kit), guards(&[5, 8, 10]));
    assert!(kit.audio.is_real(line_voice));

    // Every bark's subtitle shows for its clip's 6 s ± one tick, cut off, dropped, or not.
    run(&mut kit, 7.0);
    assert!(barks(&kit.s.f.world).is_empty());
    for m in GUARDS {
        let frames = kit.bark_frames.get(&guard(m)).copied().unwrap_or(0);
        assert!(
            (359..=361).contains(&frames),
            "the {m} m bark showed {frames} frames"
        );
    }
}

/// A step sound heard within 30 m, and the `footstep` entry playing it on any surface.
const STEPS: &str = r#"
[[sound_event]]
id = "step"
sounds = [{ sound = "audio/step.wav" }]
spatial = { min = 1, max = 30 }

[[surface_sound]]
id = "footstep"
surfaces = { wood = "step" }
default = "step"

"#;

/// Two voiced lines the player can hear again and again.
const REPEATED: &str = r#"dialogue v
topic speak for smith
  repeatable
  menu "Speak"
  speaker: A voiced line. #line:vvvvv1
  speaker: After it. #line:vvvvv2
"#;

/// What the output does in a run of [`talk_and_walk`].
#[derive(Clone, Copy, Debug)]
enum Output {
    /// A device mixes every frame.
    Device,
    /// No device: nothing mixes, so no voice reports its position or its end.
    NoDevice,
    /// A device mixes at a master volume of 0.
    Muted,
}

/// 3600 ticks of a voiced conversation with the smith, started again whenever it ends, while
/// the smith and the player step on the ground every 20 ticks; returns the serialized world
/// state, the footsteps played, and the clips played.
fn talk_and_walk(output: Output) -> (Vec<u8>, usize, usize) {
    let mut kit = Kit::with_content(
        REPEATED,
        &[("vvvvv1", wav(1.5, LEVEL)), ("vvvvv2", wav(0.7, -LEVEL))],
        "",
        STEPS,
    );
    kit.device = !matches!(output, Output::NoDevice);
    if matches!(output, Output::Muted) {
        kit.audio.set_master_volume(0.0);
    }
    let step = SoundSource::from(Arc::new(
        SoundData::new(RATE, 1, vec![4_000; 4_800]).unwrap(),
    ));
    define_sound_events(&mut kit.audio, kit.s.f.all.values(), &mut |_| {
        Some(step.clone())
    });
    let mut world_audio = WorldAudio::new();
    world_audio
        .sounds
        .define_surface_sounds(kit.s.f.all.values());
    kit.world_audio = Some(world_audio);
    // The ground both stand on.
    let mut physics = Physics::new(PhysicsWorld::new(Layers::new(), DT as f32));
    let ground = Shape::Box {
        half_extents: Vec3::new(10.0, 0.1, 10.0),
    };
    let at = Pose::at(Vec3::new(0.0, -0.1, 0.0));
    let desc = BodyDesc::new(BodyKind::Static, at, ground, Layer::WORLD, Owner::Entity(0));
    physics.world.add_body(desc).unwrap();
    kit.s.f.world.insert_resource(physics);
    kit.s.f.world.insert_resource(SoundQueue::default());
    let walkers = [kit.s.live(smith()), kit.s.live(1)];

    let mut clips = BTreeSet::new();
    for tick in 0..3_600 {
        match shown(&kit.s.f.world) {
            Shown::Menu(items, _) => {
                match items.iter().position(|(t, _)| t == "Speak") {
                    Some(speak) => pick_choice(&kit.s.f.world, speak),
                    // Told, the topic leaves the menu: the player ends the conversation.
                    None => request_end(&kit.s.f.world),
                }
            }
            Shown::Nothing => kit
                .s
                .effect("start_conversation", vec![RunValue::Entity(smith())]),
            _ => {}
        }
        if tick % 20 == 0 {
            let mut queue = kit.s.f.world.resource_mut::<SoundQueue>();
            for &entity in &walkers {
                queue.push_step(Footstep {
                    entity,
                    socket: None,
                    entry: Arc::from(FOOTSTEP_ENTRY),
                });
            }
        }
        kit.frame(DT);
        clips.extend(kit.vo.playing());
    }
    let state = capture(&kit.s.f.world, &kit.s.f.streaming, "vale", 0);
    let bytes = encode_body(&state, &schema_of(&kit.s.f.world)).unwrap();
    (bytes, kit.steps_played, clips.len())
}

// req: ENG-AUD-001
#[test]
fn a_voiced_conversation_and_footsteps_leave_the_same_world_state_with_and_without_output() {
    let (heard, steps, clips) = talk_and_walk(Output::Device);
    assert_eq!(steps, 2 * 3_600 / 20, "every footstep played");
    assert!(clips >= 40, "the lines played their clips: {clips}");
    for output in [Output::NoDevice, Output::Muted] {
        let (state, steps, _) = talk_and_walk(output);
        assert_eq!(steps, 2 * 3_600 / 20);
        assert!(state == heard, "the world state differs with {output:?}");
    }
}

mod budget;
