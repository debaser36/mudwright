use std::sync::Arc;

use mudwright_assets::{
    AssetId, AssetRef, Assets, CookedAsset, KindId, KindMemory, KindRegistry, OwningHandle,
    Package, PackageStack, Priority, step2, write_package,
};
use mudwright_core::WorkerPool;

use crate::asset::{SOUND_KIND, SoundForm, StreamPart, cook_sound, join_parts, sound_kind};
use crate::testing::{
    Dir, RATE, Rig, capture_warnings, level_db, pcm, take_logged, take_warnings, tone, wav,
};
use crate::{
    Bus, ChannelLayout, EVENT_VOICES, EventSound, Play, SoundEvent, SoundSource, VoiceClass,
    VoiceHandle,
};

const FRAME: f64 = 1.0 / 60.0;

/// A stereo 48 kHz sine at 440 Hz, `seconds` long, cooked streamed.
fn streamed(seconds: f32) -> Vec<Vec<u8>> {
    let source = wav(48_000, 2, &pcm(48_000, 2, 440.0, seconds));
    cook_sound(&source, Some("wav"), Some(SoundForm::Streamed)).unwrap()
}

/// An asset runtime holding one cooked sound from a package, and both audio halves.
struct Kit {
    _dir: Dir,
    pool: WorkerPool<Assets>,
    assets: Assets,
    _handle: OwningHandle,
    id: AssetId,
    rig: Rig,
}

impl Kit {
    fn new(parts: Vec<Vec<u8>>, rate: u32) -> Self {
        let dir = Dir::new();
        let path = dir.0.join("sounds.pak");
        let id = AssetId::of("sounds/test");
        let asset = CookedAsset {
            id,
            name: "sounds/test".to_owned(),
            kind: KindId::of(SOUND_KIND),
            parts,
            dependencies: Vec::new(),
            sub_assets: Vec::new(),
            file_level: true,
        };
        write_package(&path, &[asset]).unwrap();
        let mut stack = PackageStack::new();
        stack.push(Package::open(&path).unwrap());
        let mut kinds = KindRegistry::new();
        kinds.register(sound_kind());
        let mut assets = Assets::new(Arc::new(kinds), Arc::new(stack));
        let handle = assets.request(&AssetRef::parse("sounds/test").unwrap(), Priority::Urgent);
        let mut kit = Self {
            _dir: dir,
            pool: WorkerPool::with_logical_cores(4),
            assets,
            _handle: handle,
            id,
            rig: Rig::at_rate(ChannelLayout::Stereo, rate),
        };
        kit.settle();
        kit
    }

    /// Runs the assets crate until every read and load has finished.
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

    fn source(&self) -> SoundSource {
        SoundSource::of_asset(&self.assets, self.id).unwrap()
    }

    fn parts(&self) -> Vec<StreamPart> {
        match self.source() {
            SoundSource::Streamed(_, asset) => asset.stream_parts().to_vec(),
            SoundSource::Resident(..) => Vec::new(),
        }
    }

    /// One frame of 1/60 s: the assets crate's step, then streaming, the flush, and the mix.
    fn frame(&mut self) -> Vec<f32> {
        self.settle();
        self.rig.audio.stream(&mut self.assets);
        self.rig.run(FRAME)
    }

    /// Runs frames until `voice` is real, and returns the output of the frame it started in.
    fn start(&mut self, voice: VoiceHandle) -> Vec<f32> {
        for _ in 0..10 {
            let out = self.frame();
            if self.rig.audio.is_real(voice) {
                return out;
            }
        }
        panic!("the streamed voice never started");
    }

    fn meter(&self) -> KindMemory {
        self.assets.memory(KindId::of(SOUND_KIND)).unwrap().clone()
    }
}

fn music(looping: bool) -> Play {
    Play {
        class: VoiceClass::Music,
        bus: Bus::Music,
        looping,
        ..Play::default()
    }
}

// req: ENG-AUD-035
#[test]
fn a_streamed_sound_holds_at_most_3_mb_through_a_10_minute_track() {
    // The track is 48 kHz; the output runs at 12 kHz only to mix ten minutes quickly.
    let mut k = Kit::new(streamed(600.0), 12_000);
    let meter = k.meter();
    meter.reset_peak();
    let voice = k.rig.audio.play(k.source(), music(false));
    k.start(voice);
    let (mut played, mut quiet) = (1, 0);
    while k.rig.audio.is_live(voice) && played < 37_000 {
        let out = k.frame();
        if k.rig.audio.is_live(voice) {
            played += 1;
            if level_db(&out, 2) < -6.0 {
                quiet += 1;
            }
        }
    }
    assert!(
        (35_990..=36_000).contains(&played),
        "it played {played} frames"
    );
    assert_eq!(quiet, 0, "every frame had its detail part in time");
    let peak = meter.peak();
    assert!(
        peak <= 3_000_000,
        "the sound kind held {peak} bytes at its peak"
    );
    assert!(
        peak > 1_000_000,
        "the meter counts the decoded blocks: {peak}"
    );
}

// req: ENG-AUD-030
#[test]
fn each_playing_voice_clips_position_is_reported_every_frame() {
    for form in [SoundForm::Resident, SoundForm::Streamed] {
        let source = wav(RATE, 1, &pcm(RATE, 1, 220.0, 4.0));
        let mut k = Kit::new(cook_sound(&source, Some("wav"), Some(form)).unwrap(), RATE);
        let voice = k.rig.audio.play(
            k.source(),
            Play {
                class: VoiceClass::Line,
                bus: Bus::Voice,
                ..Play::default()
            },
        );
        k.start(voice);
        let mut truth = FRAME;
        let mut checked = 0;
        while let Some(reported) = k.rig.audio.position(voice) {
            assert!(
                (reported - truth).abs() <= 0.025,
                "{form:?}: reported {reported} s at {truth} s"
            );
            checked += 1;
            k.frame();
            truth += FRAME;
        }
        assert!(checked >= 239, "{form:?}: {checked} frames checked");
    }
}

#[test]
fn streamed_playback_matches_the_decoded_sound_across_parts_and_its_loop() {
    let parts = streamed(5.0);
    let whole = join_parts(&parts).unwrap();
    let mut resident = Rig::new(ChannelLayout::Stereo);
    resident.audio.play(whole, music(true));
    let mut k = Kit::new(parts, RATE);
    assert!(k.parts().len() >= 3);
    let voice = k.rig.audio.play(k.source(), music(true));
    let mut out = k.start(voice);
    let mut expected = resident.run(FRAME);
    // Twelve seconds: across every part, and twice around the loop.
    for _ in 0..720 {
        out.extend(k.frame());
        expected.extend(resident.run(FRAME));
    }
    let worst = out
        .iter()
        .zip(&expected)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(worst < 1e-5, "the streamed output strays by {worst}");
    assert!(level_db(&out, 2) > -6.0);
}

#[test]
fn a_streamed_voice_starts_once_the_part_it_starts_in_has_loaded() {
    let mut k = Kit::new(streamed(12.0), RATE);
    let voice = k.rig.audio.play(k.source(), music(false));
    k.rig.audio.flush(0.0);
    assert!(
        !k.rig.audio.is_real(voice),
        "no part is held before streaming runs"
    );
    assert!(k.rig.audio.is_live(voice));
    k.start(voice);
}

#[test]
fn a_failed_detail_part_ends_the_voice_where_its_last_good_block_ends() {
    let mut parts = streamed(12.0);
    parts[3] = b"broken".to_vec();
    let mut k = Kit::new(parts, RATE);
    let end = k.parts()[2].first;
    capture_warnings();
    // Even a looping voice stops there.
    let voice = k.rig.audio.play(k.source(), music(true));
    k.start(voice);
    let mut seconds = FRAME;
    while k.rig.audio.is_live(voice) && seconds < 12.0 {
        let out = k.frame();
        if k.rig.audio.is_live(voice) {
            assert!(
                level_db(&out, 2) > -6.0,
                "audible up to the end, at {seconds} s"
            );
        }
        seconds += FRAME;
    }
    let expected = end as f64 / 48_000.0;
    assert!(
        (seconds - expected).abs() <= 2.0 * FRAME,
        "it ended at {seconds} s, not at {expected} s"
    );
    let warnings = take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

// req: ENG-AUD-051
#[test]
fn a_streamed_sound_event_outranked_by_56_others_stops_and_reports_as_ended() {
    let mut k = Kit::new(streamed(12.0), RATE);
    let meter = k.meter();
    let base = meter.current();
    k.rig.audio.define_event(
        "stream",
        SoundEvent {
            sounds: vec![EventSound::new(k.source())],
            priority: 10,
            looping: true,
            ..SoundEvent::default()
        },
    );
    k.rig.audio.define_event(
        "loud",
        SoundEvent {
            sounds: vec![EventSound::new(tone(330.0, 1.0))],
            priority: 200,
            looping: true,
            ..SoundEvent::default()
        },
    );
    let streamed = k.rig.audio.play_event("stream", None);
    k.start(streamed);
    for _ in 0..30 {
        k.frame();
    }
    assert!(meter.current() > base, "it holds decoded blocks");
    let loud: Vec<_> = (0..EVENT_VOICES)
        .map(|_| k.rig.audio.play_event("loud", None))
        .collect();
    k.frame();
    assert!(
        !k.rig.audio.is_live(streamed),
        "it stopped and ended instead of turning virtual"
    );
    assert!(k.rig.audio.position(streamed).is_none());
    // The last of them takes the voice it gave up.
    k.frame();
    assert!(loud.iter().all(|&v| k.rig.audio.is_real(v)));
    assert_eq!(meter.current(), base, "every block came back and was freed");

    // A new play that ranks below them is dropped, not made virtual.
    let late = k.rig.audio.play_event("stream", None);
    k.frame();
    assert!(!k.rig.audio.is_live(late));
}

// req: ENG-AUD-038
#[test]
fn a_truncated_sound_plays_as_silence_is_reported_once_and_play_goes_on() {
    let dir = Dir::new();
    let mut file = wav(RATE, 1, &pcm(RATE, 1, 440.0, 1.0));
    file.truncate(44 + 2 * 4_800);
    dir.write("sounds/broken.wav", &file);
    let cache = Dir::new();
    let mut kinds = KindRegistry::new();
    kinds.register(sound_kind());
    let mut assets = Assets::with_sources(
        Arc::new(kinds),
        Arc::new(PackageStack::new()),
        &dir.0,
        &cache.0,
        4,
    );
    let mut pool = WorkerPool::with_logical_cores(4);
    capture_warnings();
    let handle = assets.request(&AssetRef::parse("sounds/broken").unwrap(), Priority::Urgent);
    let mut source = None;
    for _ in 0..1_000 {
        step2(&mut pool, &mut assets);
        source = SoundSource::of_asset(&assets, handle.id());
        if source.is_some() {
            break;
        }
        if pool.pending() > 0 {
            pool.wait_for_results(1);
        }
    }
    let source = source.expect("the asset settles");
    assert_eq!(
        source.frames(),
        0,
        "the placeholder: silence of zero length"
    );

    let mut rig = Rig::new(ChannelLayout::Stereo);
    rig.audio.define_event(
        "hit",
        SoundEvent {
            sounds: vec![EventSound::new(source)],
            ..SoundEvent::default()
        },
    );
    for _ in 0..10 {
        rig.audio.play_event("hit", None);
        let out = rig.run(FRAME);
        assert!(out.iter().all(|&s| s == 0.0), "no audible output");
    }
    assert_eq!(rig.audio.live_voices(), 0);
    let errors = take_logged();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].0, log::Level::Error, "{errors:?}");
    assert!(errors[0].1.contains("sounds/broken"), "{errors:?}");
}

#[test]
fn two_voices_of_one_streamed_sound_share_its_decoded_blocks() {
    let mut k = Kit::new(streamed(12.0), RATE);
    let meter = k.meter();
    let a = k.rig.audio.play(k.source(), music(false));
    let b = k.rig.audio.play(k.source(), music(false));
    k.start(a);
    assert!(k.rig.audio.is_real(b), "both start in the same frame");
    // One voice holds at most three blocks of 384 000 bytes; two unshared would hold more.
    for _ in 0..360 {
        k.frame();
        let held = meter.current();
        assert!(held <= 1_300_000, "{held} bytes held");
    }
}
