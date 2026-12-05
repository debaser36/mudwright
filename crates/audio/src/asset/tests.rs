use std::path::Path;

use mudwright_assets::{Cooker, KindRegistry};

use super::*;
use crate::testing::{Dir, pcm, wav};

fn load(parts: &[Vec<u8>]) -> (SoundAsset, Vec<SoundData>) {
    let base = SoundAsset::decode(&parts[0]).unwrap();
    let details = parts[1..].iter().map(|p| decode_part(p).unwrap()).collect();
    (base, details)
}

fn cooked_form(kinds: &KindRegistry, dir: &Path, file: &str) -> SoundForm {
    let report = Cooker::new(kinds, dir).cook_all();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let result = report
        .results
        .values()
        .find(|r| r.file == Path::new(file))
        .unwrap();
    let load = sound_kind().load.unwrap();
    let value = load(0, result.assets[0].parts[0].clone().into()).unwrap();
    value.downcast::<SoundAsset>().unwrap().form()
}

// req: ENG-AUD-034
#[test]
fn sources_cook_resident_up_to_ten_seconds_and_streamed_above_unless_a_rule_says_otherwise() {
    let mut kinds = KindRegistry::new();
    kinds.register(sound_kind());
    let src = Dir::new();
    src.write(
        "sfx/short.wav",
        &wav(48_000, 1, &pcm(48_000, 1, 440.0, 5.0)),
    );
    src.write(
        "music/long.wav",
        &wav(48_000, 1, &pcm(48_000, 1, 440.0, 60.0)),
    );
    assert_eq!(
        cooked_form(&kinds, &src.0, "sfx/short.wav"),
        SoundForm::Resident
    );
    assert_eq!(
        cooked_form(&kinds, &src.0, "music/long.wav"),
        SoundForm::Streamed
    );
    src.write(
        "music/import-rules.toml",
        b"[[rule]]\nfiles = \"long.wav\"\nform = \"resident\"\n",
    );
    assert_eq!(
        cooked_form(&kinds, &src.0, "music/long.wav"),
        SoundForm::Resident
    );
    // And the other way round: a rule can stream a short sound.
    src.write(
        "sfx/import-rules.toml",
        b"[[rule]]\nfiles = \"*.wav\"\nform = \"streamed\"\n",
    );
    assert_eq!(
        cooked_form(&kinds, &src.0, "sfx/short.wav"),
        SoundForm::Streamed
    );
}

#[test]
fn the_threshold_is_inclusive() {
    let at = pcm(1_000, 1, 50.0, 10.0);
    let above = pcm(1_000, 1, 50.0, 10.001);
    let parts = cook_sound(&wav(1_000, 1, &at), Some("wav"), None).unwrap();
    assert_eq!(load(&parts).0.form(), SoundForm::Resident);
    let parts = cook_sound(&wav(1_000, 1, &above), Some("wav"), None).unwrap();
    assert_eq!(load(&parts).0.form(), SoundForm::Streamed);
}

#[test]
fn a_resident_sound_keeps_its_samples_rate_and_channels_exactly() {
    let samples = pcm(44_100, 2, 1_000.0, 0.5);
    let parts = cook_sound(&wav(44_100, 2, &samples), Some("wav"), None).unwrap();
    assert_eq!(parts.len(), 1);
    let (asset, _) = load(&parts);
    assert_eq!((asset.rate(), asset.channels()), (44_100, 2));
    assert_eq!(asset.frames(), 22_050);
    assert!((asset.seconds() - 0.5).abs() < 1e-9);
    let data = asset.resident().unwrap();
    assert_eq!(data.frames(), 22_050);
    for (i, pair) in samples.chunks(2).enumerate() {
        let (l, r) = data.frame(i);
        assert_eq!(
            ((l * 32_768.0) as i16, (r * 32_768.0) as i16),
            (pair[0], pair[1])
        );
    }
    assert!(asset.stream_parts().is_empty());
}

#[test]
fn a_streamed_sound_splits_into_parts_of_about_two_seconds_that_decode_on_their_own() {
    let samples = pcm(48_000, 2, 440.0, 11.3);
    let parts = cook_sound(&wav(48_000, 2, &samples), Some("wav"), None).unwrap();
    let (asset, blocks) = load(&parts);
    assert_eq!(asset.form(), SoundForm::Streamed);
    assert_eq!((asset.rate(), asset.channels()), (48_000, 2));
    // The cooked length is the source's, so a line paces the same.
    assert_eq!(asset.frames(), 48_000 * 113 / 10);
    let spans = asset.stream_parts();
    assert_eq!(spans.len(), blocks.len());
    assert_eq!(spans.len(), 6);
    let mut at = 0;
    for (span, block) in spans.iter().zip(&blocks) {
        assert_eq!(span.first, at);
        assert_eq!(block.frames(), span.frames as usize);
        assert_eq!((block.rate(), block.channels()), (48_000, 2));
        at += u64::from(span.frames);
    }
    assert_eq!(at, asset.frames());
    for span in &spans[..5] {
        // Two seconds, give or take the packet that straddles each end.
        assert!(
            (96_000 - 2_048..=96_000 + 2_048).contains(&span.frames),
            "{span:?}"
        );
    }
    assert_eq!(asset.part_at(0), Some(1));
    assert_eq!(asset.part_at(spans[2].first), Some(3));
    assert_eq!(asset.part_at(spans[2].first - 1), Some(2));
    assert_eq!(asset.part_at(asset.frames() - 1), Some(6));
    assert_eq!(asset.part_at(asset.frames()), None);

    // Each part, decoded on its own with its pre-roll, matches the source closely, also
    // across part boundaries: lossy, but no gap or click.
    let decoded: Vec<(f32, f32)> = blocks
        .iter()
        .flat_map(|b| (0..b.frames()).map(|i| b.frame(i)))
        .collect();
    let mut error = 0.0f64;
    for (i, &(l, r)) in decoded.iter().enumerate() {
        let want = f32::from(samples[i * 2]) / 32_768.0;
        error += f64::from((l - want).powi(2) + (r - want).powi(2));
    }
    let rms = (error / (decoded.len() * 2) as f64).sqrt();
    assert!(rms < 0.01, "rms error {rms}");
    for span in &spans[1..] {
        let at = span.first as usize;
        let want = f32::from(samples[at * 2]) / 32_768.0;
        assert!((decoded[at].0 - want).abs() < 0.02, "at {at}");
    }
}

#[test]
fn an_ogg_vorbis_source_cooks_like_any_other() {
    let samples = pcm(22_050, 1, 300.0, 1.0);
    let planar: Vec<f32> = samples.iter().map(|&s| f32::from(s) / 32_768.0).collect();
    let mut encoder = EncoderBuilder::new(
        NonZeroU32::new(22_050).unwrap(),
        NonZeroU8::new(1).unwrap(),
        Vec::new(),
    )
    .stream_serial(1)
    .build()
    .unwrap();
    encoder.encode_audio_block([&planar[..]]).unwrap();
    let ogg = encoder.finish().unwrap();
    let parts = cook_sound(&ogg, Some("ogg"), None).unwrap();
    let (asset, _) = load(&parts);
    assert_eq!(asset.form(), SoundForm::Resident);
    assert_eq!((asset.rate(), asset.channels()), (22_050, 1));
    assert!(
        asset.seconds() >= 1.0 && asset.seconds() < 1.1,
        "{}",
        asset.seconds()
    );
}

#[test]
fn the_same_source_cooks_to_the_same_bytes() {
    let source = wav(16_000, 1, &pcm(16_000, 1, 200.0, 4.5));
    let a = cook_sound(&source, Some("wav"), Some(SoundForm::Streamed)).unwrap();
    let b = cook_sound(&source, Some("wav"), Some(SoundForm::Streamed)).unwrap();
    assert_eq!(a, b);
}

#[test]
fn broken_sources_fail_to_cook_with_a_reason() {
    let whole = wav(48_000, 1, &pcm(48_000, 1, 440.0, 1.0));
    // Truncated (ENG-GOAL-032): its header promises more than the file holds.
    let error = cook_sound(&whole[..whole.len() / 2], Some("wav"), None).unwrap_err();
    assert!(error.contains("ends early"), "{error}");
    let error = cook_sound(b"not audio at all", Some("wav"), None).unwrap_err();
    assert!(error.contains("can't be decoded"), "{error}");
    let surround = wav(48_000, 6, &pcm(48_000, 6, 440.0, 0.1));
    let error = cook_sound(&surround, Some("wav"), None).unwrap_err();
    assert!(error.contains("6 channels"), "{error}");
    let empty = wav(48_000, 1, &[]);
    assert!(cook_sound(&empty, Some("wav"), None).is_err());
    // Cooked bytes cut short fail to load instead of panicking.
    let parts = cook_sound(&whole, Some("wav"), Some(SoundForm::Streamed)).unwrap();
    for cut in [0, 5, parts[0].len() - 1] {
        assert!(SoundAsset::decode(&parts[0][..cut]).is_err());
    }
    for cut in [0, 7, parts[1].len() / 2] {
        assert!(decode_part(&parts[1][..cut]).is_err());
    }
}

#[test]
fn an_unknown_form_setting_is_reported() {
    let mut kinds = KindRegistry::new();
    kinds.register(sound_kind());
    let src = Dir::new();
    src.write("a.wav", &wav(8_000, 1, &pcm(8_000, 1, 100.0, 0.1)));
    src.write(
        "import-rules.toml",
        b"[[rule]]\nfiles = \"*\"\nform = \"zipped\"\n",
    );
    let report = Cooker::new(&kinds, &src.0).cook_all();
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.to_string().contains("`form`")),
        "{:?}",
        report.errors
    );
}

#[test]
fn the_placeholder_is_silence_of_zero_length() {
    let silence = SoundAsset::silence();
    assert_eq!(silence.frames(), 0);
    assert_eq!(silence.seconds(), 0.0);
    assert_eq!(silence.resident().unwrap().frames(), 0);
}
