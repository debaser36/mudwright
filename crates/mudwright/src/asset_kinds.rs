//! Every asset kind the engine defines, from the crates that own them (ENG-ASSET, Asset
//! kinds): render's textures, meshes, and materials, audio's sounds, physics's collision, the
//! world's terrain and animation clips, and the UI's fonts. A game registers these, then its
//! own kinds.

use mudwright_assets::{AssetKind, KindRegistry};

/// The engine's asset kinds, each built fresh.
pub fn engine_asset_kinds() -> Vec<AssetKind> {
    vec![
        mudwright_render::texture_kind(),
        mudwright_render::mesh_kind(),
        mudwright_render::material_kind(),
        mudwright_audio::sound_kind(),
        mudwright_physics::collision_kind(),
        mudwright_world::terrain_kind(),
        mudwright_world::animation::clip_kind(),
        mudwright_ui::font_kind(),
    ]
}

/// Registers the engine's asset kinds with `kinds`.
pub fn register_engine_asset_kinds(kinds: &mut KindRegistry) {
    for kind in engine_asset_kinds() {
        kinds.register(kind);
    }
}
