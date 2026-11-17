use std::ffi::OsString;

use super::*;

fn parse(args: &[&str]) -> Result<(Options, Vec<OsString>), OptionError> {
    Options::parse(args.iter().map(OsString::from))
}

// req: ENG-REN-038
#[test]
fn the_default_is_high_with_the_table_values_and_vsync_on() {
    let s = GraphicsSettings::default();
    assert_eq!(s.preset(), Some(Preset::High));
    assert_eq!(s.render_scale, 100);
    assert_eq!(s.anti_aliasing, AntiAliasing::Taa);
    assert_eq!(s.shadow_cascades, 4);
    assert_eq!(s.shadowed_local_lights, 4);
    assert!(s.ssao);
    assert!(s.bloom);
    assert_eq!(s.texture_quality, TextureQuality::Full);
    assert_eq!(s.draw_distance, 100);
    assert!(s.vsync);
}

// req: ENG-REN-038
#[test]
fn presets_hold_the_table_values() {
    let low = GraphicsSettings::preset_values(Preset::Low, true);
    let medium = GraphicsSettings::preset_values(Preset::Medium, true);
    let rows = [
        (
            low,
            67,
            AntiAliasing::Smaa,
            2,
            0,
            false,
            Some(1536 * MIB),
            0.6,
        ),
        (
            medium,
            83,
            AntiAliasing::Taa,
            3,
            2,
            true,
            Some(2560 * MIB),
            0.8,
        ),
    ];
    for (s, scale, aa, cascades, lights, ssao, cap, draw) in rows {
        assert_eq!(s.render_scale, scale);
        assert_eq!(s.anti_aliasing, aa);
        assert_eq!(s.shadow_cascades, cascades);
        assert_eq!(s.shadowed_local_lights, lights);
        assert_eq!(s.ssao, ssao);
        assert!(s.bloom);
        assert_eq!(s.texture_quality.cap(), cap);
        assert!((s.draw_distance_scale() - draw).abs() < 1e-6);
    }
}

// req: ENG-REN-038
#[test]
fn choosing_low_applies_it_and_changing_one_setting_makes_custom() {
    let mut s = GraphicsSettings {
        vsync: false,
        ..GraphicsSettings::default()
    };
    s.apply(Preset::Low);
    assert_eq!(s, GraphicsSettings::preset_values(Preset::Low, false));
    assert_eq!(
        s.preset(),
        Some(Preset::Low),
        "vsync isn't part of a preset"
    );
    s.bloom = false;
    assert_eq!(s.preset(), None);
    s.apply(Preset::Medium);
    assert_eq!(s.preset(), Some(Preset::Medium));
    s.render_scale = 90;
    assert_eq!(s.preset(), None);
}

// Untagged until render reports the 3D image's size in its statistics and upscales it:
// ENG-REN-023, ENG-REN-026.
#[test]
fn the_3d_image_size_is_the_output_times_the_render_scale_rounded_down() {
    let at = |render_scale, output| {
        GraphicsSettings {
            render_scale,
            ..GraphicsSettings::default()
        }
        .render_size(output)
    };
    assert_eq!(at(50, (1920, 1080)), (960, 540));
    assert_eq!(at(67, (1920, 1080)), (1286, 723));
    assert_eq!(at(100, (2880, 1620)), (2880, 1620));
    assert_eq!(
        at(30, (1920, 1080)),
        (960, 540),
        "below the range counts as 50 %"
    );
    assert_eq!(at(50, (1, 0)), (1, 0));
}

#[test]
fn clamping_brings_file_values_into_range() {
    let s = GraphicsSettings {
        render_scale: 200,
        shadow_cascades: 9,
        draw_distance: 0,
        ..GraphicsSettings::default()
    }
    .clamped();
    assert_eq!(
        (s.render_scale, s.shadow_cascades, s.draw_distance),
        (100, 4, 1)
    );
}

// req: ENG-REN-083
#[test]
fn the_vsync_option_overrides_the_setting_for_one_run_without_changing_it() {
    let settings = GraphicsSettings::default();
    let (o, rest) = parse(&["--vsync", "off", "--frame-cap", "0"]).unwrap();
    assert_eq!(o.vsync, Some(false));
    assert_eq!(rest, ["--frame-cap", "0"]);
    assert!(!o.vsync(&settings));
    assert!(settings.vsync, "the setting still holds vsync on");
    let off = GraphicsSettings {
        vsync: false,
        ..settings
    };
    let (o, _) = parse(&["--vsync=on"]).unwrap();
    assert!(o.vsync(&off));
    let (o, rest) = parse(&["x"]).unwrap();
    assert_eq!((o.vsync(&settings), o.vsync(&off)), (true, false));
    assert_eq!(rest, ["x"]);
}

// req: ENG-REN-083
#[test]
fn a_missing_or_unknown_vsync_value_names_the_option() {
    for args in [
        &["--vsync"][..],
        &["--vsync", "--frame-cap", "0"][..],
        &["--vsync="][..],
        &["--vsync", "maybe"][..],
    ] {
        let error = parse(args).unwrap_err();
        assert_eq!(error.option, VSYNC, "{args:?}");
        assert!(error.to_string().starts_with("option `--vsync`"), "{error}");
    }
}
