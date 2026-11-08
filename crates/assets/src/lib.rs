//! Assets and streaming: asset identity, the cooker, packages, the cook cache, and
//! background loading (ENG-ASSET). It parses untrusted input, so `unwrap` and `expect` are
//! denied outside tests (ENG-ARCH-043).
#![forbid(clippy::unwrap_used, clippy::expect_used)]

pub mod identity;

pub use identity::{
    AssetId, AssetRef, CookError, CookedFile, LogicalPath, PathError, check_references,
    check_sources, normalize_name, sub_asset_names,
};
