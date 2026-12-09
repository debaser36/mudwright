//! Player overrides of default bindings (ENG-PLAT, Default bindings and overrides). They
//! name actions by set and action name, since registration order may change between
//! versions, and apply on top of the active default bindings without changing them.

use std::fmt;

use crate::action::{ActionId, ActionRegistry};
use crate::binding::{Binding, Bindings, Input, KeyMatch, Slot, Source, check_one};
use crate::device::{DeviceType, Keycode, Scancode};
use crate::mapper::Tuning;

/// What an override puts in its slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OverrideValue {
    /// A binding.
    Bound(Binding),
    /// Unbound, which differs from having no override.
    Unbound,
}

/// One override: one slot of one action.
#[derive(Debug, Clone, PartialEq)]
pub struct Override {
    /// The action set's registered name.
    pub set: String,
    /// The action's registered name.
    pub action: String,
    /// The device type of the slot.
    pub device: DeviceType,
    /// The slot.
    pub slot: Slot,
    /// The slot's new content.
    pub value: OverrideValue,
}

/// The player's tuning of one action, stored with the overrides.
#[derive(Debug, Clone, PartialEq)]
pub struct TuningOverride {
    /// The action set's registered name.
    pub set: String,
    /// The action's registered name.
    pub action: String,
    /// The tuning.
    pub tuning: Tuning,
}

/// A warning from applying overrides on load.
#[derive(Debug, Clone, PartialEq)]
pub enum OverrideWarning {
    /// The override names an action that is no longer registered; it was dropped.
    UnknownAction { set: String, action: String },
    /// The override doesn't fit its action or slot; it was dropped.
    Invalid { set: String, action: String },
    /// The player's binding conflicts within its set with a default binding of `unbound`,
    /// added later; the player's binding was kept and the default unbound.
    DefaultUnbound {
        set: String,
        action: String,
        unbound: String,
    },
    /// The override conflicts with another override; it was dropped.
    Conflict {
        set: String,
        action: String,
        with: String,
    },
}

impl fmt::Display for OverrideWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAction { set, action } => write!(
                f,
                "binding override for `{set}.{action}` dropped: no such action"
            ),
            Self::Invalid { set, action } => write!(
                f,
                "binding override for `{set}.{action}` dropped: it doesn't fit the action"
            ),
            Self::DefaultUnbound {
                set,
                action,
                unbound,
            } => write!(
                f,
                "binding override for `{set}.{action}` kept; the conflicting default binding of `{set}.{unbound}` is unbound"
            ),
            Self::Conflict { set, action, with } => write!(
                f,
                "binding override for `{set}.{action}` dropped: it conflicts with the override of `{set}.{with}`"
            ),
        }
    }
}

/// The player's overrides and tuning.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overrides {
    /// The binding overrides, applied in order.
    pub bindings: Vec<Override>,
    /// The tuning of axis and delta actions.
    pub tuning: Vec<TuningOverride>,
}

impl Overrides {
    /// No overrides.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets one slot of an action, replacing an earlier override of that slot.
    pub fn set(
        &mut self,
        registry: &ActionRegistry,
        action: ActionId,
        device: DeviceType,
        slot: Slot,
        value: OverrideValue,
    ) {
        let set = registry.set_name(registry.set_of(action)).to_owned();
        let name = registry.action_name(action).to_owned();
        self.bindings.retain(|o| {
            !(o.set == set && o.action == name && o.device == device && o.slot == slot)
        });
        self.bindings.push(Override {
            set,
            action: name,
            device,
            slot,
            value,
        });
    }

    /// Applies the overrides on top of `defaults`, which stay unchanged (ENG-PLAT-019,
    /// ENG-PLAT-054). Returns the bindings to use and a warning for each override dropped or
    /// default unbound.
    pub fn apply(
        &self,
        registry: &ActionRegistry,
        defaults: &Bindings,
    ) -> (Bindings, Vec<OverrideWarning>) {
        let mut out = defaults.clone();
        let mut warnings = Vec::new();
        // The slots overrides have set, so later conflicts tell player from default.
        let mut overridden: Vec<(ActionId, DeviceType, Slot)> = Vec::new();
        let slots: Vec<_> = self
            .bindings
            .iter()
            .map(|o| {
                let set = registry.set(&o.set)?;
                Some((registry.action(set, &o.action)?, o.device, o.slot))
            })
            .collect();
        for (i, o) in self.bindings.iter().enumerate() {
            let Some((action, ..)) = slots[i] else {
                warnings.push(OverrideWarning::UnknownAction {
                    set: o.set.clone(),
                    action: o.action.clone(),
                });
                continue;
            };
            let binding = match o.value {
                OverrideValue::Unbound => None,
                OverrideValue::Bound(b) => {
                    if check_one(&b, o.device, registry.value_type(action), &o.action).is_some() {
                        warnings.push(OverrideWarning::Invalid {
                            set: o.set.clone(),
                            action: o.action.clone(),
                        });
                        continue;
                    }
                    Some(b)
                }
            };
            let previous = out.of(action).get(o.device, o.slot).copied();
            out.set_in(action, o.device, o.slot, binding);
            if let Some(b) = binding {
                let ids = b.source.identities();
                let mut clashing = Vec::new();
                for &other in registry.actions_of(registry.set_of(action)) {
                    for device in DeviceType::ALL {
                        for slot in [Slot::Primary, Slot::Secondary] {
                            if (other, device, slot) == (action, o.device, o.slot) {
                                continue;
                            }
                            let shares = out.of(other).get(device, slot).is_some_and(|x| {
                                x.source.identities().iter().any(|i| ids.contains(i))
                            });
                            if shares {
                                clashing.push((other, device, slot));
                            }
                        }
                    }
                }
                if let Some(&(with, ..)) = clashing.iter().find(|c| overridden.contains(c)) {
                    out.set_in(action, o.device, o.slot, previous);
                    warnings.push(OverrideWarning::Conflict {
                        set: o.set.clone(),
                        action: o.action.clone(),
                        with: registry.action_name(with).to_owned(),
                    });
                    continue;
                }
                for (other, device, slot) in clashing {
                    out.set_in(other, device, slot, None);
                    // A slot the player overrides later is replaced anyway, as a swap on the
                    // rebinding screen stores it, so its default needs no warning.
                    if slots[i + 1..].contains(&Some((other, device, slot))) {
                        continue;
                    }
                    warnings.push(OverrideWarning::DefaultUnbound {
                        set: o.set.clone(),
                        action: o.action.clone(),
                        unbound: registry.action_name(other).to_owned(),
                    });
                }
            }
            overridden.push((action, o.device, o.slot));
        }
        (out, warnings)
    }

    /// The tuning overrides that name registered actions, resolved.
    pub fn tunings(&self, registry: &ActionRegistry) -> Vec<(ActionId, Tuning)> {
        self.tuning
            .iter()
            .filter_map(|t| {
                let set = registry.set(&t.set)?;
                Some((registry.action(set, &t.action)?, t.tuning))
            })
            .collect()
    }
}

/// The binding for a key the player pressed on the rebinding screen: it keeps the match kind
/// and the tuning of the binding it replaces, and a label binding takes the pressed key's
/// position as its fallback.
pub fn rebound_key(replaced: Option<&Binding>, scancode: Scancode, label: Keycode) -> Binding {
    let label_match = matches!(
        replaced.map(|b| b.source),
        Some(Source::Input(Input::Key(KeyMatch::Label { .. })))
    );
    let key = if label_match {
        KeyMatch::Label {
            keycode: label,
            fallback: scancode,
        }
    } else {
        KeyMatch::Position(scancode)
    };
    let source = Source::Input(Input::Key(key));
    match replaced {
        Some(b) => Binding { source, ..*b },
        None => Binding::new(source),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::ValueType;

    struct Game {
        registry: ActionRegistry,
        jump: ActionId,
        interact: ActionId,
        inventory: ActionId,
    }

    fn game() -> Game {
        let mut registry = ActionRegistry::new();
        let on_foot = registry.add_set("on_foot");
        let jump = registry.add_action(on_foot, "jump", ValueType::Button, false);
        let interact = registry.add_action(on_foot, "interact", ValueType::Button, false);
        let inventory = registry.add_action(on_foot, "inventory", ValueType::Button, false);
        Game {
            registry,
            jump,
            interact,
            inventory,
        }
    }

    // req: ENG-PLAT-019
    #[test]
    fn overrides_apply_on_top_and_leave_the_defaults_unchanged() {
        let g = game();
        let mut defaults = Bindings::new(&g.registry);
        defaults.set(g.jump, Slot::Primary, Some(Binding::key(Scancode::SPACE)));
        let before = defaults.clone();
        let mut overrides = Overrides::new();
        overrides.set(
            &g.registry,
            g.jump,
            DeviceType::KeyboardMouse,
            Slot::Primary,
            OverrideValue::Bound(Binding::key(Scancode::J)),
        );
        // Unbound differs from no override: the secondary slot is explicitly empty.
        overrides.set(
            &g.registry,
            g.interact,
            DeviceType::KeyboardMouse,
            Slot::Primary,
            OverrideValue::Unbound,
        );
        let (bindings, warnings) = overrides.apply(&g.registry, &defaults);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(defaults, before);
        let jump = bindings
            .of(g.jump)
            .get(DeviceType::KeyboardMouse, Slot::Primary)
            .unwrap();
        assert_eq!(jump.source, Binding::key(Scancode::J).source);
        assert!(bindings.check(&g.registry).is_ok());
        // Rebinding the same slot again replaces the earlier override.
        overrides.set(
            &g.registry,
            g.jump,
            DeviceType::KeyboardMouse,
            Slot::Primary,
            OverrideValue::Bound(Binding::key(Scancode::Q)),
        );
        assert_eq!(overrides.bindings.len(), 2);
    }

    // req: ENG-PLAT-054
    #[test]
    fn a_removed_action_and_a_later_conflicting_default_are_resolved_with_warnings() {
        let g = game();
        let overrides = Overrides {
            bindings: vec![
                Override {
                    set: "on_foot".to_owned(),
                    action: "removed_action".to_owned(),
                    device: DeviceType::KeyboardMouse,
                    slot: Slot::Primary,
                    value: OverrideValue::Bound(Binding::key(Scancode::Z)),
                },
                Override {
                    set: "on_foot".to_owned(),
                    action: "jump".to_owned(),
                    device: DeviceType::KeyboardMouse,
                    slot: Slot::Primary,
                    value: OverrideValue::Bound(Binding::key(Scancode::I)),
                },
            ],
            tuning: Vec::new(),
        };
        // A later default bindings file binds I to inventory in the same set.
        let mut defaults = Bindings::new(&g.registry);
        defaults.set(g.jump, Slot::Primary, Some(Binding::key(Scancode::SPACE)));
        defaults.set(g.inventory, Slot::Primary, Some(Binding::key(Scancode::I)));
        let (bindings, warnings) = overrides.apply(&g.registry, &defaults);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            matches!(&warnings[0], OverrideWarning::UnknownAction { action, .. } if action == "removed_action")
        );
        assert!(
            matches!(&warnings[1], OverrideWarning::DefaultUnbound { action, unbound, .. } if action == "jump" && unbound == "inventory")
        );
        let km = DeviceType::KeyboardMouse;
        assert_eq!(
            bindings.of(g.jump).get(km, Slot::Primary).map(|b| b.source),
            Some(Binding::key(Scancode::I).source)
        );
        assert_eq!(bindings.of(g.inventory).get(km, Slot::Primary), None);
        assert!(bindings.check(&g.registry).is_ok());
    }

    #[test]
    fn two_overrides_that_swap_keys_apply_without_warnings() {
        let g = game();
        let km = DeviceType::KeyboardMouse;
        let mut defaults = Bindings::new(&g.registry);
        defaults.set(g.jump, Slot::Primary, Some(Binding::key(Scancode::SPACE)));
        defaults.set(g.interact, Slot::Primary, Some(Binding::key(Scancode::E)));
        let mut overrides = Overrides::new();
        let space = OverrideValue::Bound(Binding::key(Scancode::SPACE));
        let e = OverrideValue::Bound(Binding::key(Scancode::E));
        overrides.set(&g.registry, g.jump, km, Slot::Primary, e);
        overrides.set(&g.registry, g.interact, km, Slot::Primary, space);
        let (bindings, warnings) = overrides.apply(&g.registry, &defaults);
        assert!(warnings.is_empty(), "{warnings:?}");
        let key = |action| bindings.of(action).get(km, Slot::Primary).map(|b| b.source);
        assert_eq!(key(g.jump), Some(Binding::key(Scancode::E).source));
        assert_eq!(key(g.interact), Some(Binding::key(Scancode::SPACE).source));
        assert!(bindings.check(&g.registry).is_ok());
    }

    #[test]
    fn a_rebound_key_keeps_its_match_kind() {
        let label = Binding::input(Input::Key(KeyMatch::Label {
            keycode: Keycode::from_char('i'),
            fallback: Scancode::I,
        }));
        let b = rebound_key(Some(&label), Scancode::B, Keycode::from_char('b'));
        assert_eq!(
            b.source,
            Source::Input(Input::Key(KeyMatch::Label {
                keycode: Keycode::from_char('b'),
                fallback: Scancode::B
            }))
        );
        let position = Binding::key(Scancode::W);
        let b = rebound_key(Some(&position), Scancode::Z, Keycode::from_char('w'));
        assert_eq!(b.source, Binding::key(Scancode::Z).source);
    }
}
