//! Mods' content and assets in effect after a release build's Boot: entries added, replaced,
//! and patched, assets replaced, and an area laid over one of the game's (ENG-MOD, Patches
//! and conflicts; ENG-WORLD, Areas).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright::boot_mods::take_in;
use mudwright_assets::{
    AssetRef, Assets, Cooker, Package, PackageStack, Priority, Value as Loaded, step2,
};
use mudwright_audio::SoundAsset;
use mudwright_content::{Checked, MOD_PACKAGES_DIR, Type, ValueKind, cook_content_mode};
use mudwright_core::WorkerPool;
use mudwright_core::math::Vec3;
use mudwright_ecs::World as EcsWorld;
use mudwright_render::TextureData;
use mudwright_screens::{THEME_KIND, ThemeSource, Themes};
use mudwright_ui::{Background, Ui, WidgetKind, WidgetState};
use mudwright_world::stream::{Places, Slice, Streaming};
use mudwright_world::{NoBounds, area_tables, placed_id, register_components};

use super::content::{Registries, boot, entries, ids};
use super::*;

/// A theme's font and images, none of which load.
struct NoThemeAssets;

impl ThemeSource for NoThemeAssets {
    fn font(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn image_size(&self, _: &str) -> Option<[u32; 2]> {
        None
    }
}

/// A theme whose buttons' focus color is the shared color `accent`.
fn theme(id: &str, accent: &str) -> String {
    let mut text = format!(
        "[[theme]]\nid = \"{id}\"\ncolors = {{ accent = \"{accent}\", ink = \"#e8e0d0\" }}\n\n\
         [theme.text_styles.body]\nfonts = [\"fonts/body.ttf\"]\nsize = 24\ncolor = \"ink\"\n\n\
         [theme.styles.button.default]\nnormal = {{ background = \"#3a3a3a\", text = \"body\" }}\n\
         focused = {{ background = \"accent\" }}\n"
    );
    for kind in WidgetKind::ALL.iter().filter(|k| **k != WidgetKind::Button) {
        text += &format!(
            "\n[theme.styles.{}.default]\nnormal = {{ text = \"body\" }}\n",
            kind.name()
        );
    }
    text
}

/// The background of a focused button once the theme is the screens' active one.
fn focused_button(content: &[Checked], id: &str) -> Background {
    let mut ui = Ui::new();
    let mut entries = content.iter().map(|c| &c.entry);
    let entry = entries.find(|e| e.kind == THEME_KIND && e.id == id);
    Themes::new().apply(&mut ui, Some(id), entry, &NoThemeAssets);
    let style = ui.theme().style(WidgetKind::Button, None);
    style.look(WidgetState::Focused).background
}

/// A mono 16-bit WAV file of a tone of `samples` samples at 22,050 Hz.
fn wav(samples: u32) -> Vec<u8> {
    let mut out = b"RIFF".to_vec();
    out.extend((36 + samples * 2).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(22_050u32.to_le_bytes());
    out.extend(44_100u32.to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend((samples * 2).to_le_bytes());
    for i in 0..samples {
        out.extend((((i as f32 * 0.1).sin() * 12_000.0) as i16).to_le_bytes());
    }
    out
}

/// Writes a wall texture of `side` texels and a bell of `samples` samples under `root`.
fn assets(root: &Path, side: u32, samples: u32) {
    let png = rgba8(side, side, |x, y| [x as u8, y as u8, 80, 255]);
    for (file, bytes) in [
        ("textures/wall.png", png),
        ("sounds/bell.wav", wav(samples)),
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

/// Loads assets from a stack of packages.
fn load<const N: usize>(stack: PackageStack, names: [&str; N]) -> [Loaded; N] {
    let kinds = Arc::new(Registries::new(Type::Int).assets);
    let mut pool = WorkerPool::with_logical_cores(4);
    let mut assets = Assets::new(kinds, Arc::new(stack));
    let refs = names.map(|n| AssetRef::parse(n).unwrap());
    let _handles = refs.clone().map(|r| assets.request(&r, Priority::Urgent));
    step2(&mut pool, &mut assets);
    while pool.pending() > 0 {
        pool.wait_for_results(1);
        step2(&mut pool, &mut assets);
    }
    refs.map(|r| assets.value(r.id()).unwrap())
}

// req: ENG-MOD-025
#[test]
fn a_mod_patches_replaces_and_adds_entries_and_replaces_a_texture_and_a_sound() {
    let dir = Fixture::dir("every-kind");
    let sources = dir.join("sources");
    assets(&sources, 16, 2_000);
    let item = |id: &str, replace: &str, value: i64| {
        format!("[[item]]\nid = \"{id}\"\n{replace}value = {value}\nname = \"{id}\"\n\n")
    };
    let content = item("sword", "", 10) + &item("shield", "", 4) + &theme("main", "#c89632");
    std::fs::write(sources.join("content.toml"), content).unwrap();
    let game = Registries::new(Type::Int);
    let (data, packed) = (dir.join("game.mwpk"), dir.join("assets.mwpk"));
    cook_content_mode(&sources, &game.kinds, &game.logic, &data).unwrap();
    let report = Cooker::cook_mode(&game.assets, &sources, &packed).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    std::fs::remove_dir_all(&sources).unwrap();
    let f = Fixture::over(dir);

    let patch = "[[theme]]\nid = \"main\"\npatch = true\ncolors = { accent = \"#3264c8\" }\n\n";
    let changes = item("sword", "replace = true\n", 99) + &item("axe", "", 7);
    f.install("all", &(changes + patch + &theme("dusk", "#641e50")), 0);
    assets(&f.mod_dir("all"), 32, 3_000);
    f.activate(&["all"]);

    let shipped = entries(&f.dir.join("game.mwpk"));
    let mut stack = PackageStack::new();
    assert!(stack.push(Package::open(&packed).unwrap()).is_empty());
    let (list, active) = take_in(boot(&f, Type::Int), &mut stack);
    assert_eq!(list.ready(), ["all"], "{list:?}");

    // The engine's `theme`: the game's patched, and one of the mod's own.
    let color = |r, g, b| Background::Color([r, g, b, 255]);
    assert_eq!(focused_button(&shipped, "main"), color(200, 150, 50));
    assert_eq!(focused_button(&active, "main"), color(50, 100, 200));
    assert_eq!(focused_button(&active, "dusk"), color(100, 30, 80));
    // The test game's `item`: one replaced, one added, one left alone.
    assert_eq!(ids(&active, "item"), ["axe", "shield", "sword"]);
    let value = |id: &str| {
        let item = active.iter().find(|c| c.entry.id == id);
        let value = item.and_then(|c| c.entry.fields.get("value"));
        value.map(|v| v.kind.clone())
    };
    let expected = [99, 7, 4].map(|v| Some(ValueKind::Int(v)));
    assert_eq!(["sword", "axe", "shield"].map(value), expected);

    // The texture and the sound the game loads are the mod's; without the mod, its own.
    let mut game_only = PackageStack::new();
    game_only.push(Package::open(&packed).unwrap());
    for (stack, side, samples) in [(stack, 32, 3_000), (game_only, 16, 2_000)] {
        let [wall, bell] = load(stack, ["textures/wall", "sounds/bell"]);
        assert_eq!(wall.downcast::<TextureData>().unwrap().width, side);
        assert_eq!(bell.downcast::<SoundAsset>().unwrap().frames(), samples);
    }
    assert!(f.cache().join(MOD_PACKAGES_DIR).join("all.mwpk").exists());
}

/// The entities of the areas loaded around the origin of `frontier` in a world of `content`.
fn around_the_start(content: &[Checked]) -> BTreeMap<String, Vec<u64>> {
    let table = area_tables(content.iter(), &NoBounds)["frontier"].clone();
    let names: BTreeSet<String> = table.areas.keys().cloned().collect();
    let places = content.iter().filter(|c| c.entry.kind == "place");
    let places: BTreeMap<String, Checked> =
        places.map(|c| (c.entry.id.clone(), c.clone())).collect();
    let places: Places = Arc::new(places);
    let mut world = EcsWorld::new();
    register_components(&mut world);
    world.end_startup();
    let mut pool = WorkerPool::with_logical_cores(4);
    let mut assets = Assets::new(Arc::default(), Arc::default());
    let mut streaming = Streaming::new(table, names.clone());
    streaming.update(Vec3::ZERO, &mut assets, &mut pool, &places);
    step2(&mut pool, &mut assets);
    while pool.pending() > 0 {
        pool.wait_for_results(1);
        step2(&mut pool, &mut assets);
    }
    streaming.step(&mut world, &assets, Slice::Unlimited);
    let live = names.into_iter().map(|area| {
        let live = streaming.live_in(&area);
        (area, live)
    });
    let live: BTreeMap<String, Vec<u64>> = live.filter(|(_, live)| !live.is_empty()).collect();
    assert_eq!(
        world.entity_count(),
        live.values().map(Vec::len).sum::<usize>()
    );
    live
}

// req: ENG-WORLD-011
#[test]
fn a_mods_area_over_the_games_camp_adds_its_entities_and_disabling_it_removes_only_them() {
    let f = Fixture::new("overlap");
    let market = "[[place]]\nid = \"market\"\nregion = \"frontier\"\nload_distance = 200\n\
                  entities = [{ id = \"stall\", position = [2, 0, 0] }, \
                  { id = \"well\", position = [0, 0, 3] }]\n";
    f.install("market", market, 0);
    f.activate(&["market"]);
    let (list, cook) = boot(&f, Type::Int);
    assert_eq!(list.ready(), ["market"], "{list:?}");
    let camp = ("camp".to_owned(), vec![placed_id("camp", "start")]);
    let stalls = ["stall", "well"].map(|id| placed_id("market", id));
    let market = ("market".to_owned(), stalls.to_vec());
    let expected = BTreeMap::from([camp.clone(), market]);
    assert_eq!(around_the_start(&cook.content), expected);

    f.activate(&[]);
    let (list, cook) = boot(&f, Type::Int);
    assert!(list.ready().is_empty(), "{list:?}");
    assert_eq!(around_the_start(&cook.content), BTreeMap::from([camp]));
}
