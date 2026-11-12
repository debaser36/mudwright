//! Persistent IDs of placed entities (ENG-WORLD, Deriving placed IDs; ENG-ARCH, Entity
//! identity).

use twox_hash::XxHash3_64;

/// The top bit, set on placed IDs and clear on spawned ones.
pub const PLACED_BIT: u64 = 1 << 63;

/// A placed entity's persistent ID: the XXH3-64 of `<entry ID>#<name>` with the default
/// seed, its low 63 bits kept and the top bit set (ENG-WORLD-026).
pub fn placed_id(entry: &str, name: &str) -> u64 {
    derived_id(&format!("{entry}#{name}"))
}

/// A placed ID derived from its string, as placed entities' and starting items' are: the
/// XXH3-64 of the string, its top bit set.
pub fn derived_id(key: &str) -> u64 {
    XxHash3_64::oneshot(key.as_bytes()) | PLACED_BIT
}

#[cfg(test)]
mod tests;
