//! The sound kind's memory (ENG-AUD, Budget) in a scene that stands in for the benchmark
//! scene until it exists: the resident sounds of its sound events and voice clips loaded at
//! once, two music tracks and two ambience beds streaming, and every real voice busy.

use std::sync::Arc;

use mudwright_assets::{
    AssetId, AssetRef, Assets, CookedAsset, KindId, KindRegistry, OwningHandle, Package,
    PackageStack, Priority, step2, write_package,
};
use mudwright_core::WorkerPool;
use mudwright_core::math::vec3;

use crate::asset::{SOUND_KIND, SoundForm, cook_sound, sound_kind};
use crate::testing::{Dir, Rig, level_db, pcm, wav};
use crate::{Bus, ChannelLayout, Distances, Placement, Play, SoundSource, VoiceClass};

const MB: u64 = 1_000_000;
/// The sound events' sounds: one second of 48 kHz stereo each.
const EFFECTS: usize = 200;
/// The voice clips: four seconds of 48 kHz mono each.
const LINES: usize = 50;
/// The streamed sounds: two music tracks and two ambience beds, 30 s of 48 kHz stereo each.
const STREAMS: [&str; 4] = ["music/a", "music/b", "ambience/a", "ambience/b"];
/// The seconds the scene plays.
const SECONDS: usize = 20;

/// A sound's parts, cooked `form` from `seconds` of a sine at 48 kHz.
fn cooked(channels: u16, seconds: f32, form: SoundForm) -> Vec<Vec<u8>> {
    let source = wav(48_000, channels, &pcm(48_000, channels, 330.0, seconds));
    cook_sound(&source, Some("wav"), Some(form)).unwrap()
}

/// The decoded bytes of `seconds` of 16-bit 48 kHz sound in `channels`.
fn pcm_bytes(channels: u16, seconds: u32) -> u64 {
    u64::from(48_000 * seconds * u32::from(channels) * 2)
}

/// The scene's sounds in one package, all requested, and both audio halves; the output runs
/// at 12 kHz only to mix the scene quickly.
struct Scene {
    _dir: Dir,
    pool: WorkerPool<Assets>,
    assets: Assets,
    _held: Vec<OwningHandle>,
    rig: Rig,
}

impl Scene {
    fn new() -> Self {
        let effect = cooked(2, 1.0, SoundForm::Resident);
        let line = cooked(1, 4.0, SoundForm::Resident);
        let stream = cooked(2, 30.0, SoundForm::Streamed);
        let asset = |name: String, parts: &Vec<Vec<u8>>| CookedAsset {
            id: AssetId::of(&name),
            name,
            kind: KindId::of(SOUND_KIND),
            parts: parts.clone(),
            dependencies: Vec::new(),
            sub_assets: Vec::new(),
            file_level: true,
        };
        let mut packaged: Vec<CookedAsset> = (0..EFFECTS)
            .map(|i| asset(format!("sounds/fx{i}"), &effect))
            .collect();
        packaged.extend((0..LINES).map(|i| asset(format!("voice/line{i}"), &line)));
        packaged.extend(STREAMS.iter().map(|&n| asset(n.to_owned(), &stream)));
        let dir = Dir::new();
        let path = dir.0.join("sounds.pak");
        write_package(&path, &packaged).unwrap();
        let mut stack = PackageStack::new();
        stack.push(Package::open(&path).unwrap());
        let mut kinds = KindRegistry::new();
        kinds.register(sound_kind());
        let assets = Assets::new(Arc::new(kinds), Arc::new(stack));
        Self {
            _dir: dir,
            pool: WorkerPool::with_logical_cores(4),
            assets,
            _held: Vec::new(),
            rig: Rig::at_rate(ChannelLayout::Stereo, 12_000),
        }
    }

    /// Requests every sound and runs the assets crate until all have loaded.
    fn load(&mut self) {
        let names = (0..EFFECTS)
            .map(|i| format!("sounds/fx{i}"))
            .chain((0..LINES).map(|i| format!("voice/line{i}")))
            .chain(STREAMS.iter().map(|&n| n.to_owned()));
        for name in names {
            let handle = self
                .assets
                .request(&AssetRef::parse(&name).unwrap(), Priority::Urgent);
            self._held.push(handle);
        }
        self.settle();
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

    fn source(&self, name: &str) -> SoundSource {
        SoundSource::of_asset(&self.assets, AssetId::of(name)).unwrap()
    }

    /// One frame of 1/60 s: the assets crate's step, streaming, the flush, and the mix.
    fn frame(&mut self) -> Vec<f32> {
        self.settle();
        self.rig.audio.stream(&mut self.assets);
        self.rig.run(1.0 / 60.0)
    }
}

// req: ENG-AUD-041
#[test]
fn a_scene_of_250_resident_sounds_and_four_streams_holds_its_sound_data_within_256_mb() {
    let mut scene = Scene::new();
    let meter = scene.assets.memory(KindId::of(SOUND_KIND)).unwrap().clone();
    meter.reset_peak();
    scene.load();
    // The meter counts every resident sound's decoded samples, and little else: the streamed
    // sounds hold only their part tables until they play.
    let resident = EFFECTS as u64 * pcm_bytes(2, 1) + LINES as u64 * pcm_bytes(1, 4);
    let loaded = meter.current();
    assert!(
        (resident..resident + MB).contains(&loaded),
        "the sound kind counts {loaded} bytes of {resident} decoded"
    );

    let range = Distances {
        min: 1.0,
        max: 30.0,
    };
    for (i, &name) in STREAMS.iter().enumerate() {
        let (class, bus) = if i < 2 {
            (VoiceClass::Music, Bus::Music)
        } else {
            (VoiceClass::Bed, Bus::Ambience)
        };
        let play = Play {
            class,
            bus,
            looping: true,
            ..Play::default()
        };
        let source = scene.source(name);
        scene.rig.audio.play(source, play);
    }
    let mut quiet = 0;
    let mut most_playing = 0;
    for frame in 0..SECONDS * 60 {
        // Three sound events a frame, spread over every effect, and a new line every second.
        for k in 0..3 {
            let fx = (frame * 3 + k) % EFFECTS;
            let at = vec3((fx % 20) as f32 - 10.0, 0.0, (fx / 20) as f32 - 5.0);
            let play = Play {
                placement: Placement::At(at, range),
                ..Play::default()
            };
            let source = scene.source(&format!("sounds/fx{fx}"));
            scene.rig.audio.play(source, play);
        }
        if frame % 60 == 0 {
            let play = Play {
                class: VoiceClass::Line,
                bus: Bus::Voice,
                ..Play::default()
            };
            let source = scene.source(&format!("voice/line{}", frame / 60));
            scene.rig.audio.play(source, play);
        }
        let out = scene.frame();
        most_playing = most_playing.max(scene.rig.mixer.playing());
        if frame > 30 && level_db(&out, 2) < -30.0 {
            quiet += 1;
        }
    }
    assert_eq!(quiet, 0, "every frame played");
    assert_eq!(most_playing, 64, "every real voice was in use");
    // The streams' decoded blocks count too, at least one 2 s part each.
    let peak = meter.peak();
    assert!(
        peak >= resident + STREAMS.len() as u64 * pcm_bytes(2, 2),
        "the streams' blocks aren't counted: {peak} bytes at the peak"
    );
    eprintln!("the sound kind peaked at {} MB", peak / MB);
    assert!(
        peak <= 256 * MB,
        "the sound kind peaked at {} MB",
        peak / MB
    );
}
