//! Assets and streaming: asset identity, the cooker, packages, the cook cache, and
//! background loading (ENG-ASSET). It parses untrusted input, so `unwrap` and `expect` are
//! denied outside tests (ENG-ARCH-043).
#![forbid(clippy::unwrap_used, clippy::expect_used)]

pub mod archive;
pub mod cooker;
pub mod identity;
pub mod kinds;
pub mod loader;
pub mod memory;
pub mod package;
pub mod rules;
pub mod source;

pub use archive::{Archive, ArchiveError, ZipEntry, write_zip};
pub use cooker::{CookReport, CookResult, Cooker, check_all};
pub use identity::{
    AssetId, AssetRef, CookError, CookedFile, LogicalPath, PathError, check_references,
    check_sources, normalize_name, sub_asset_names,
};
pub use kinds::{
    AddsTo, AssetKind, Blocks, CookFn, CookInput, CookOutput, CookedPart, KindRegistry, LoadFn,
    Setting,
};
#[cfg(debug_assertions)]
pub use loader::DevRoot;
pub use loader::{
    AssetState, Assets, GROUP_JOBS_PER_WORKER, LIST_READS, LoadGroup, OwningHandle, Priority,
    Value, WishListId, step2, step2_sliced,
};
pub use memory::{Charge, KindMemory};
pub use package::{
    AssetConflict, Block, CookedAsset, Entry, KindId, KindMismatch, Package, PackageError,
    PackageStack, Part, RequiredPackageError, ShippedPackage, asset_conflicts, open_shipped,
    write_package,
};
pub use rules::{RULES_FILE, Rule, RuleError, RuleSet, matches, parse_rules};
pub use source::{MAX_SOURCE_SIZE, SourceRoot};
