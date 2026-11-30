//! Asset kinds: what each registers for the cooker (ENG-ASSET, Asset kinds). The load,
//! placeholder, and swap functions join with background loading.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

use crate::identity::AssetRef;
use crate::memory::KindMemory;
use crate::package::KindId;

/// An import setting's value: the TOML value the rules file gives.
pub type Setting = toml::Value;

/// What a cook function receives.
#[derive(Debug, Clone)]
pub struct CookInput<'a> {
    /// The source file's bytes.
    pub bytes: &'a [u8],
    /// The source file, relative to the content root.
    pub file: &'a std::path::Path,
    /// The resolved import settings: the kind's defaults with the rules applied.
    pub settings: &'a BTreeMap<String, Setting>,
}

/// One cooked asset of a cook: the file-level asset (no sub-asset name) or a sub-asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookedPart {
    /// The sub-asset's name before normalization, or `None` for the file-level asset.
    pub sub_asset: Option<String>,
    /// Its parts: base first.
    pub parts: Vec<Vec<u8>>,
    /// The assets it references, which are its dependencies.
    pub references: Vec<AssetRef>,
    /// For a sub-asset of another registered kind, such as a glTF file's materials, that
    /// kind's name; `None` for the file's own kind. The file's kind's cook version covers it.
    pub kind: Option<String>,
}

/// What a cook function returns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CookOutput {
    /// The cooked assets: the file-level one first.
    pub assets: Vec<CookedPart>,
    /// Other files it read, relative to the content root, such as a glTF's `.bin` buffers.
    pub other_files: Vec<PathBuf>,
    /// Warnings about the source that don't fail the cook; the cooker prefixes the file.
    pub warnings: Vec<String>,
}

/// A cook function: deterministic, the same inputs give the same bytes.
pub type CookFn = Box<
    dyn Fn(
            &CookInput<'_>,
            &dyn Fn(&std::path::Path) -> Option<Vec<u8>>,
        ) -> Result<CookOutput, String>
        + Send
        + Sync,
>;

/// A load function: turns a part's cooked bytes into the kind's runtime value. Part 0 is
/// the base part; detail parts follow.
pub type LoadFn = std::sync::Arc<
    dyn Fn(usize, Blocks) -> Result<std::sync::Arc<dyn std::any::Any + Send + Sync>, String>
        + Send
        + Sync,
>;

/// A part's cooked bytes as the blocks they were stored in, each decompressed on its own
/// (ENG-ASSET, Background loading). Iterating takes the blocks in order, so a load function
/// that builds large buffers drops each block once read and adds no full-size copy; one that
/// wants the bytes whole calls [`Blocks::into_vec`].
#[derive(Debug, Default)]
pub struct Blocks {
    blocks: VecDeque<Vec<u8>>,
    /// The meter of the kind that loads them, which counts a whole copy while it is made.
    memory: Option<KindMemory>,
}

impl Blocks {
    /// Blocks counted against `memory` while [`Self::into_vec`] copies them.
    pub(crate) fn counted(blocks: Vec<Vec<u8>>, memory: KindMemory) -> Self {
        Self {
            blocks: blocks.into(),
            memory: Some(memory),
        }
    }

    /// The bytes of the blocks left.
    pub fn len(&self) -> usize {
        self.blocks.iter().map(Vec::len).sum()
    }

    /// Whether no bytes are left.
    pub fn is_empty(&self) -> bool {
        self.blocks.iter().all(Vec::is_empty)
    }

    /// The bytes whole: one block as it is, several copied into one buffer, which the kind's
    /// meter counts until the blocks are gone.
    pub fn into_vec(mut self) -> Vec<u8> {
        if self.blocks.len() <= 1 {
            return self.blocks.pop_front().unwrap_or_default();
        }
        let total = self.len();
        let _copy = self.memory.as_ref().map(|m| m.charge(total));
        let mut whole = Vec::with_capacity(total);
        for block in self.blocks.drain(..) {
            whole.extend_from_slice(&block);
        }
        whole
    }
}

impl From<Vec<u8>> for Blocks {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            blocks: VecDeque::from([bytes]),
            memory: None,
        }
    }
}

impl Iterator for Blocks {
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Vec<u8>> {
        self.blocks.pop_front()
    }
}

/// A registered asset kind.
pub struct AssetKind {
    /// The unique name.
    pub name: String,
    /// The source file extensions it cooks from, without the dot.
    pub extensions: Vec<String>,
    /// The cook version, bumped by hand when the cooked format or cook function changes.
    pub cook_version: u32,
    /// The import settings that exist, with their defaults.
    pub settings: BTreeMap<String, Setting>,
    /// The cook function; it may read other files through the reader it is given.
    pub cook: CookFn,
    /// The load function; without one, the runtime value is the part's bytes.
    pub load: Option<LoadFn>,
    /// Whether the kind has a placeholder, which its owning subsystem uses for a failed
    /// asset (ENG-ASSET, Failure handling).
    pub placeholder: bool,
    /// For a kind that also cooks from files of other kinds: which, and the sub-assets it adds
    /// to each. Its cook function gets those files and returns that sub-asset as its one
    /// file-level asset, or the sub-assets it names.
    pub adds_to: Option<AddsTo>,
}

/// The files a kind adds sub-assets to, such as a glTF file's collision (ENG-PHYS, Collision
/// shapes) or its animation clips (ENG-ANIM, Skeletons and clips), and the sub-asset's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddsTo {
    /// The files' extensions, without the dot; other kinds cook them.
    pub extensions: Vec<String>,
    /// The one sub-asset's name, normalized (ENG-ASSET, Asset identity); `None` for a kind
    /// whose cook names the sub-assets it adds, any number of them, such as one per animation.
    pub sub_asset: Option<String>,
}

impl std::fmt::Debug for AssetKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssetKind")
            .field("name", &self.name)
            .field("extensions", &self.extensions)
            .field("cook_version", &self.cook_version)
            .finish_non_exhaustive()
    }
}

impl AssetKind {
    /// The kind's ID in packages.
    pub fn id(&self) -> KindId {
        KindId::of(&self.name)
    }
}

/// The kind registry: complete after startup, read from any thread afterward.
#[derive(Debug, Default)]
pub struct KindRegistry {
    kinds: Vec<AssetKind>,
}

impl KindRegistry {
    /// No kinds.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a kind. A duplicate name or extension is a bug and panics.
    pub fn register(&mut self, kind: AssetKind) {
        assert!(
            !self.kinds.iter().any(|k| k.name == kind.name),
            "asset kind `{}` registered twice",
            kind.name
        );
        for ext in &kind.extensions {
            assert!(
                self.for_extension(ext).is_none(),
                "extension `{ext}` registered by two asset kinds"
            );
        }
        if let Some(adds) = &kind.adds_to {
            for ext in &adds.extensions {
                assert!(
                    adds.sub_asset.is_none()
                        || self.adding_to(ext).all(|k| k
                            .adds_to
                            .as_ref()
                            .is_none_or(|a| a.sub_asset != adds.sub_asset)),
                    "two asset kinds add `{:?}` to `{ext}` files",
                    adds.sub_asset
                );
            }
        }
        self.kinds.push(kind);
    }

    /// Every registered kind, in registration order.
    pub(crate) fn all(&self) -> impl Iterator<Item = &AssetKind> {
        self.kinds.iter()
    }

    /// The kinds that add a sub-asset to files with this extension, in registration order.
    pub fn adding_to<'s, 'e>(
        &'s self,
        ext: &'e str,
    ) -> impl Iterator<Item = &'s AssetKind> + use<'s, 'e> {
        self.kinds.iter().filter(move |k| {
            k.adds_to
                .as_ref()
                .is_some_and(|a| a.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)))
        })
    }

    /// The kind of an asset from its file's extension and its sub-asset name, before any
    /// cook: a kind that adds that sub-asset, else the file's kind. A sub-asset that a kind
    /// names in its cook is known only after it.
    pub fn of_asset(&self, ext: &str, sub_asset: Option<&str>) -> Option<&AssetKind> {
        sub_asset
            .and_then(|name| {
                self.adding_to(ext).find(|k| {
                    k.adds_to
                        .as_ref()
                        .is_some_and(|a| a.sub_asset.as_deref() == Some(name))
                })
            })
            .or_else(|| self.for_extension(ext))
    }

    /// The kind with this ID.
    pub fn by_id(&self, id: KindId) -> Option<&AssetKind> {
        self.kinds.iter().find(|k| k.id() == id)
    }

    /// The kind with this name.
    pub fn by_name(&self, name: &str) -> Option<&AssetKind> {
        self.kinds.iter().find(|k| k.name == name)
    }

    /// The kind that cooks files with this extension.
    pub fn for_extension(&self, ext: &str) -> Option<&AssetKind> {
        self.kinds
            .iter()
            .find(|k| k.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)))
    }

    /// Whether any kind has a setting of this name.
    pub fn knows_setting(&self, name: &str) -> bool {
        self.kinds.iter().any(|k| k.settings.contains_key(name))
    }
}
