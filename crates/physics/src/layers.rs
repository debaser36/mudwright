//! Collision layers (ENG-PHYS, Collision layers and queries).

use std::fmt;
use std::ops::BitOr;

/// The most collision layers in all, engine and game together: rapier's 32-bit groups.
pub const MAX_LAYERS: usize = 32;

/// A collision layer. Every collider belongs to exactly one.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Layer(u8);

impl Layer {
    /// Terrain, scenery, and static and kinematic entities.
    pub const WORLD: Layer = Layer(0);
    /// Character capsules.
    pub const CHARACTER: Layer = Layer(1);
    /// Loose objects: dynamic bodies.
    pub const LOOSE_OBJECT: Layer = Layer(2);
    /// Triggers: detect characters and loose objects without colliding.
    pub const TRIGGER: Layer = Layer(3);
    /// Water bodies: detect characters and loose objects without colliding.
    pub const WATER: Layer = Layer(4);

    /// The layer's index, below [`MAX_LAYERS`].
    pub const fn index(self) -> u8 {
        self.0
    }

    /// The mask holding only this layer.
    pub const fn mask(self) -> LayerMask {
        LayerMask(1 << self.0)
    }
}

/// A set of layers, as a query filter or a layer's collision list.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct LayerMask(pub u32);

impl LayerMask {
    /// No layer.
    pub const NONE: LayerMask = LayerMask(0);
    /// Every layer.
    pub const ALL: LayerMask = LayerMask(u32::MAX);

    /// The mask of `layers`.
    pub fn of(layers: &[Layer]) -> LayerMask {
        layers.iter().fold(LayerMask::NONE, |m, l| m | l.mask())
    }

    /// Whether `layer` is in the set.
    pub const fn contains(self, layer: Layer) -> bool {
        self.0 & (1 << layer.0) != 0
    }
}

impl BitOr for LayerMask {
    type Output = LayerMask;
    fn bitor(self, rhs: LayerMask) -> LayerMask {
        LayerMask(self.0 | rhs.0)
    }
}

impl BitOr<Layer> for LayerMask {
    type Output = LayerMask;
    fn bitor(self, rhs: Layer) -> LayerMask {
        self | rhs.mask()
    }
}

/// Why a game layer can't be registered.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LayerError {
    /// All [`MAX_LAYERS`] layers are in use.
    Full,
    /// A layer of this name exists.
    Duplicate(String),
    /// The collision list names a layer that isn't registered.
    Unknown(Layer),
}

impl fmt::Display for LayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LayerError::Full => write!(f, "all {MAX_LAYERS} collision layers are in use"),
            LayerError::Duplicate(name) => write!(f, "collision layer {name} exists already"),
            LayerError::Unknown(l) => write!(f, "collision layer {} isn't registered", l.0),
        }
    }
}

impl std::error::Error for LayerError {}

/// The layer table: the engine's layers and those a game registers at startup.
///
/// Collision between layers is mutual: a layer that lists another collides with it, and the
/// other with it. A sensor layer (trigger, water) collides with nothing and detects the
/// layers it lists.
#[derive(Clone, Debug)]
pub struct Layers {
    names: Vec<String>,
    collides: [u32; MAX_LAYERS],
    detects: [u32; MAX_LAYERS],
}

impl Default for Layers {
    fn default() -> Self {
        Self::new()
    }
}

impl Layers {
    /// The engine's layers, as ENG-PHYS's layer table defines them.
    pub fn new() -> Self {
        let mut layers = Layers {
            names: ["world", "character", "loose_object", "trigger", "water"]
                .map(String::from)
                .to_vec(),
            collides: [0; MAX_LAYERS],
            detects: [0; MAX_LAYERS],
        };
        let solid = [Layer::WORLD, Layer::CHARACTER, Layer::LOOSE_OBJECT];
        layers.link(Layer::CHARACTER, &solid);
        layers.link(Layer::LOOSE_OBJECT, &solid);
        let detected = LayerMask::of(&[Layer::CHARACTER, Layer::LOOSE_OBJECT]).0;
        layers.detects[usize::from(Layer::TRIGGER.0)] = detected;
        layers.detects[usize::from(Layer::WATER.0)] = detected;
        layers
    }

    /// Registers a solid game layer named `name` that collides with `collides_with`; it may
    /// list itself through [`Layers::next`].
    pub fn register(&mut self, name: &str, collides_with: &[Layer]) -> Result<Layer, LayerError> {
        if self.names.iter().any(|n| n == name) {
            return Err(LayerError::Duplicate(name.to_owned()));
        }
        let layer = self.next().ok_or(LayerError::Full)?;
        if let Some(&l) = collides_with
            .iter()
            .find(|l| *l != &layer && usize::from(l.0) >= self.names.len())
        {
            return Err(LayerError::Unknown(l));
        }
        self.names.push(name.to_owned());
        self.link(layer, collides_with);
        Ok(layer)
    }

    /// The layer [`Layers::register`] would create next, if there is room.
    pub fn next(&self) -> Option<Layer> {
        (self.names.len() < MAX_LAYERS).then_some(Layer(self.names.len() as u8))
    }

    /// The layer named `name`.
    pub fn get(&self, name: &str) -> Option<Layer> {
        let i = self.names.iter().position(|n| n == name)?;
        Some(Layer(i as u8))
    }

    /// The name of `layer`, if it is registered.
    pub fn name(&self, layer: Layer) -> Option<&str> {
        self.names.get(usize::from(layer.0)).map(String::as_str)
    }

    /// Every registered layer.
    pub fn all(&self) -> LayerMask {
        LayerMask(((1u64 << self.names.len()) - 1) as u32)
    }

    /// Whether colliders of `a` and `b` collide.
    pub fn collides(&self, a: Layer, b: Layer) -> bool {
        self.collides[usize::from(a.0)] & b.mask().0 != 0
    }

    /// Whether sensor layer `sensor` detects colliders of `other`.
    pub fn detects(&self, sensor: Layer, other: Layer) -> bool {
        self.detects[usize::from(sensor.0)] & other.mask().0 != 0
    }

    /// Whether `layer`'s colliders are sensors: they detect and never collide.
    pub fn is_sensor(&self, layer: Layer) -> bool {
        self.detects[usize::from(layer.0)] != 0
    }

    /// The layers `layer` collides with.
    pub(crate) fn collision_mask(&self, layer: Layer) -> LayerMask {
        LayerMask(self.collides[usize::from(layer.0)])
    }

    /// The layers whose colliders interact with `layer`'s at all, colliding or detecting.
    pub(crate) fn interacts(&self, layer: Layer) -> u32 {
        let i = usize::from(layer.0);
        let detected_by = (0..self.names.len())
            .filter(|&s| self.detects[s] & layer.mask().0 != 0)
            .fold(0, |m, s| m | 1 << s);
        self.collides[i] | self.detects[i] | detected_by
    }

    fn link(&mut self, layer: Layer, with: &[Layer]) {
        for other in with {
            self.collides[usize::from(layer.0)] |= other.mask().0;
            self.collides[usize::from(other.0)] |= layer.mask().0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_layers_follow_the_layer_table() {
        let l = Layers::new();
        let solid = [Layer::WORLD, Layer::CHARACTER, Layer::LOOSE_OBJECT];
        for a in solid {
            for b in solid {
                let expected = !(a == Layer::WORLD && b == Layer::WORLD);
                assert_eq!(l.collides(a, b), expected, "{a:?} with {b:?}");
            }
        }
        for sensor in [Layer::TRIGGER, Layer::WATER] {
            assert!(l.is_sensor(sensor));
            for other in [Layer::WORLD, Layer::CHARACTER, Layer::LOOSE_OBJECT, sensor] {
                assert!(!l.collides(sensor, other));
            }
            assert!(l.detects(sensor, Layer::CHARACTER));
            assert!(l.detects(sensor, Layer::LOOSE_OBJECT));
            assert!(!l.detects(sensor, Layer::WORLD));
        }
    }

    #[test]
    fn registration_stops_at_32_layers_and_rejects_duplicates() {
        let mut l = Layers::new();
        let ghost = l.register("ghost", &[Layer::WORLD]).unwrap();
        assert_eq!(l.get("ghost"), Some(ghost));
        assert!(l.collides(ghost, Layer::WORLD) && l.collides(Layer::WORLD, ghost));
        assert!(!l.collides(ghost, Layer::CHARACTER) && !l.collides(ghost, ghost));
        assert_eq!(
            l.register("ghost", &[]),
            Err(LayerError::Duplicate("ghost".into()))
        );
        assert_eq!(
            l.register("odd", &[Layer(30)]),
            Err(LayerError::Unknown(Layer(30)))
        );
        for i in 6..MAX_LAYERS {
            l.register(&format!("game{i}"), &[]).unwrap();
        }
        assert_eq!(l.all(), LayerMask::ALL);
        assert_eq!(l.register("one_more", &[]), Err(LayerError::Full));
    }
}
