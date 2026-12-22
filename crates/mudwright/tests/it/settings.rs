//! The engine's player settings changed on the settings screen and carried out by the main
//! loop's steps: the music volume heard on the music bus (ENG-UI-026).

use std::sync::Arc;
use std::time::Duration;

use mudwright::{
    FrameSteps, Game, PlayerSettings, Request, Runner, StateId, TickCx, volume_setting,
};
use mudwright_audio::{Audio, Bus, MixConfig, Mixer, Placement, Play, SoundData, VoiceClass};
use mudwright_core::math::Vec2;
use mudwright_platform::InputMapper;
use mudwright_screens::{
    SETTINGS_FILE, SETTINGS_SCREEN, ScreenInput, SettingValue, Views, settings_control,
};
use mudwright_ui::Viewport;

const FRAME: Duration = Duration::from_nanos(16_666_667);
/// Output frames per 60 fps frame at the mixer's 48 kHz.
const SAMPLES: usize = 800;

/// Step 1's screen input: navigation inputs for the focus holder.
struct Steps {
    navigate: Vec<Vec2>,
}

impl FrameSteps for Steps {
    fn input(&mut self, _: &mut InputMapper) {}

    fn screens(&mut self, _: &mut InputMapper, input: &mut ScreenInput<'_>) {
        for v in self.navigate.drain(..) {
            input.navigate(v);
        }
    }

    fn tick(&mut self, _: &mut TickCx<'_>) {}
}

/// A new game's runner and player settings with both halves of the audio, run frame by frame
/// as the main loop runs steps 1, 4, and 6.
struct Harness {
    runner: Runner,
    player: PlayerSettings,
    audio: Audio,
    mixer: Mixer,
    dir: std::path::PathBuf,
}

impl Harness {
    fn new() -> Self {
        let mut game = Game::new("mudwright-settings-test", "Settings test");
        let mut runner = Runner::new(
            std::mem::take(&mut game.states),
            game.registry.clone(),
            game.tick,
        );
        runner.set_screens(std::mem::take(&mut game.screens));
        let dir = std::env::temp_dir().join(format!("mudwright-volume-{}", std::process::id()));
        let mut player =
            PlayerSettings::new(std::mem::take(&mut game.settings), dir.join(SETTINGS_FILE));
        player.load();
        let (audio, mixer) = Audio::open(MixConfig::default());
        let mut h = Self {
            runner,
            player,
            audio,
            mixer,
            dir,
        };
        h.runner.request(Request::to(StateId::MAIN_MENU, "test").0);
        h.frame(Vec::new());
        h
    }

    /// One frame: step 1 with `navigate`, steps 2 and 3, step 4 with its setting changes, and
    /// step 6's volumes; the frame's output, interleaved stereo.
    fn frame(&mut self, navigate: Vec<Vec2>) -> Vec<f32> {
        let report = self.runner.frame(FRAME, &mut Steps { navigate });
        let views = Views::new(&self.player.settings);
        self.runner.ui_update(Viewport::new(1920, 1080), views);
        let transitioned = !report.applied.is_empty();
        self.player
            .update(&mut self.runner.screens, FRAME, transitioned);
        self.player.carry_out_audio(&mut self.audio);
        self.audio.flush(FRAME.as_secs_f64());
        let mut out = vec![0.0; SAMPLES * 2];
        self.mixer.mix(&mut out);
        out
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

// req: ENG-UI-026
#[test]
fn lowering_the_music_volume_by_half_on_the_settings_screen_lowers_the_music_bus_by_6_db() {
    let mut h = Harness::new();
    // A steady signal on the music bus.
    let sound = Arc::new(SoundData::new(48_000, 1, vec![8192; 48_000]).unwrap());
    h.audio.play(
        sound,
        Play {
            class: VoiceClass::Music,
            bus: Bus::Music,
            volume: 1.0,
            pitch: 1.0,
            looping: true,
            placement: Placement::Flat,
            priority: 128,
        },
    );
    h.runner.screens.open(SETTINGS_SCREEN);
    for _ in 0..10 {
        h.frame(Vec::new());
    }
    let before = rms(&h.frame(Vec::new())[..SAMPLES]);
    assert!(before > 0.01, "the music plays: {before}");

    // Ten steps left on the music volume's slider: 100 % to 50 %.
    let music = volume_setting(Bus::Music);
    assert!(
        h.runner
            .ui
            .set_focus(SETTINGS_SCREEN, settings_control(&music))
    );
    let mut out = h.frame(vec![Vec2::NEG_X; 10]);
    let value = h.player.settings.get(&music).cloned();
    assert!(matches!(value, Some(SettingValue::Decimal(v)) if (v - 0.5).abs() < 1e-9));
    // Within 100 ms of the change: six frames' output, the last 10 ms measured.
    for _ in 0..5 {
        out.extend(h.frame(Vec::new()));
    }
    let after = rms(&out[out.len() - 960..]);
    let db = 20.0 * (after / before).log10();
    assert!((db + 6.0).abs() <= 0.5, "the music bus changed by {db} dB");
    assert!(h.runner.screens.is_open(SETTINGS_SCREEN));
}
