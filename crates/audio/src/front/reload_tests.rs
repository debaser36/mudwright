use std::sync::Arc;
use std::time::{Duration, SystemTime};

use mudwright_assets::{AssetId, AssetRef, Assets, KindRegistry, PackageStack, Priority, step2};
use mudwright_core::WorkerPool;

use crate::asset::sound_kind;
use crate::testing::{Dir, Rig, wav};
use crate::{ChannelLayout, EventSound, SoundEvent, SoundSource};

/// The constant sample of the test sound's first source; the second has the other sign.
const LEVEL: i16 = 8_000;

/// A mono 48 kHz source of 3 s of the constant sample `level`, so the output shows which
/// version plays.
fn source(level: i16) -> Vec<u8> {
    wav(48_000, 1, &vec![level; 3 * 48_000])
}

/// A development build's asset runtime over a source directory.
struct Dev {
    src: Dir,
    _cache: Dir,
    pool: WorkerPool<Assets>,
    assets: Assets,
}

impl Dev {
    fn new(files: &[(&str, Vec<u8>)]) -> Self {
        let src = Dir::new();
        for (file, bytes) in files {
            src.write(file, bytes);
        }
        let cache = Dir::new();
        let mut kinds = KindRegistry::new();
        kinds.register(sound_kind());
        let pool = WorkerPool::with_logical_cores(4);
        let assets = Assets::with_sources(
            Arc::new(kinds),
            Arc::new(PackageStack::new()),
            &src.0,
            &cache.0,
            pool.workers(),
        );
        Self {
            src,
            _cache: cache,
            pool,
            assets,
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

    /// Changes a source file, with a modification time the file watcher can't miss.
    fn change(&mut self, file: &str, bytes: &[u8]) {
        self.src.write(file, bytes);
        let later = SystemTime::now() + Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(self.src.0.join(file))
            .and_then(|f| f.set_modified(later))
            .unwrap();
        self.assets.check_sources();
        self.settle();
    }
}

/// The left channel of a stereo output, past its first 20 ms, where a voice ramps in.
fn steady(out: &[f32]) -> Vec<f32> {
    out.chunks(2).skip(960).map(|f| f[0]).collect()
}

// req: ENG-AUD-037
#[test]
fn a_voice_finishes_a_hot_reloaded_sound_with_its_old_data_and_the_next_play_uses_the_new() {
    let mut dev = Dev::new(&[("sfx/hum.wav", source(LEVEL))]);
    let id = AssetId::of("sfx/hum");
    let _held = dev
        .assets
        .request(&AssetRef::parse("sfx/hum").unwrap(), Priority::Urgent);
    dev.settle();
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let sound = SoundSource::of_asset(&dev.assets, id).unwrap();
    assert_eq!(sound.asset(), Some(id));
    rig.audio.define_event(
        "hum",
        SoundEvent {
            sounds: vec![EventSound::new(sound)],
            ..SoundEvent::default()
        },
    );

    let voice = rig.audio.play_event("hum", None);
    let first = steady(&rig.frames(1.0));
    let old = first[0];
    assert!(old > 0.05, "the first source plays: {old}");
    assert!(first.iter().all(|s| (s - old).abs() < 1e-4));

    // 1 s into playback, the source changes and the hot reload swaps the asset.
    dev.change("sfx/hum.wav", &source(-LEVEL));
    assert_eq!(rig.audio.reload(&mut dev.assets), [id]);
    assert!(rig.audio.reload(&mut dev.assets).is_empty(), "taken once");

    // The playing voice plays its old data to the end, 3 s after it started.
    let rest = rig.frames(1.95);
    assert!(
        rest.chunks(2).all(|f| (f[0] - old).abs() < 1e-4),
        "the voice keeps its old data"
    );
    let end = rig.frames(0.1);
    assert!(!rig.audio.is_live(voice), "it ended at its old length");
    assert!(end[end.len() - 2].abs() < 1e-6);

    // The next play's output is the new source's.
    let next = rig.audio.play_event("hum", None);
    let out = steady(&rig.frames(1.0));
    assert!(rig.audio.is_live(next));
    assert!(
        out.iter().all(|s| (s + old).abs() < 1e-4),
        "the next play uses the new data: {}",
        out[0]
    );
}
