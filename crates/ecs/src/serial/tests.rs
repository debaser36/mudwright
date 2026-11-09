use mudwright_core::serial::{FieldType, PersistentId, Serial, Value, decode, encode};
use mudwright_core::serial_struct;

use super::*;
use crate::Transform;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Health {
        pub current: f32,
        pub max: f32,
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Glow(u8);

/// The same resource in two builds, its Rust type in different modules.
mod build_a {
    mudwright_core::serial_struct! {
        #[derive(Debug, Clone, PartialEq)]
        pub struct Clock { pub minutes: u64, pub day: u32 }
    }
}
mod build_b {
    pub mod moved {
        mudwright_core::serial_struct! {
            #[derive(Debug, Clone, PartialEq)]
            pub struct Clock { pub minutes: u64, pub day: u32 }
        }
    }
}

// req: ENG-CORE-005
#[test]
fn an_entity_serializes_its_serializable_components_only() {
    let mut w = World::new();
    w.register_serial::<Health>("health");
    w.register_transient::<Glow>("glow");
    w.end_startup();
    let e = w.spawn();
    w.insert(
        e,
        Health {
            current: 3.0,
            max: 10.0,
        },
    );
    w.insert(e, Glow(7));
    let out = w.serialize_entity(e);
    let names: Vec<&str> = out.iter().map(|(n, _)| *n).collect();
    assert_eq!(names, ["health"]);
    let other = w.spawn();
    w.deserialize_component(other, "health", &out[0].1).unwrap();
    assert_eq!(
        w.get::<Health>(other).map(|h| h.clone()),
        Some(Health {
            current: 3.0,
            max: 10.0
        })
    );
    assert!(
        w.deserialize_component(other, "glow", &Value::U8(1))
            .is_err()
    );
    // Transform is serializable, and its world transform follows a deserialized one.
    let t = Transform::from_translation(mudwright_core::math::Vec3::new(1.0, 2.0, 3.0));
    w.deserialize_component(other, "transform", &t.to_value())
        .unwrap();
    assert_eq!(w.get::<Transform>(other).map(|t| *t), Some(t));
    assert!(w.serial_components().iter().any(|(n, _)| *n == "transform"));
}

// req: ENG-CORE-002, ENG-ARCH-006
#[test]
fn a_resource_deserializes_by_name_after_its_type_moved() {
    // Build A writes its clock.
    let mut a = World::new();
    a.register_serial_resource(
        "world.clock",
        build_a::Clock {
            minutes: 12_345,
            day: 9,
        },
    );
    a.register_serial::<Health>("health");
    a.end_startup();
    let resources = a.serialize_resources();
    let (name, value) = &resources[0];
    let ty = a.serial_resources()[0].1.clone();
    let mut bytes = Vec::new();
    encode(value, &ty, &mut bytes).unwrap();
    // Build B registers its types in another order, the clock's type in another module.
    let mut b = World::new();
    b.register_transient::<Glow>("glow");
    b.register_serial::<Health>("health");
    b.register_serial_resource("world.clock", build_b::moved::Clock { minutes: 0, day: 0 });
    b.end_startup();
    b.deserialize_resource(name, &decode(&bytes, &ty).unwrap())
        .unwrap();
    assert_eq!(
        b.resource::<build_b::moved::Clock>().clone(),
        build_b::moved::Clock {
            minutes: 12_345,
            day: 9
        }
    );
    // Components too go by name, whatever the registration order.
    let e = a.spawn();
    a.insert(
        e,
        Health {
            current: 1.0,
            max: 2.0,
        },
    );
    let saved = a.serialize_entity(e);
    let f = b.spawn();
    for (n, v) in &saved {
        b.deserialize_component(f, n, v).unwrap();
    }
    assert_eq!(
        b.get::<Health>(f).map(|h| h.clone()),
        Some(Health {
            current: 1.0,
            max: 2.0
        })
    );
}

#[test]
fn a_persistent_id_is_how_a_saved_value_names_an_entity() {
    serial_struct! {
        #[derive(Debug, Clone, PartialEq)]
        struct Target { who: PersistentId }
    }
    assert_eq!(
        Target::field_type(),
        FieldType::Struct(vec![("who".to_owned(), FieldType::PersistentId)])
    );
}

fn extract_world(
    system: impl FnMut(&mut World, &mut crate::Context<'_>) + 'static,
) -> (World, crate::Schedule) {
    let mut w = World::new();
    w.register_serial::<Health>("health");
    w.register_transient::<Glow>("glow");
    let mut b = crate::ScheduleBuilder::new();
    b.add(crate::Phase::RenderExtract, "draw_health", system);
    w.end_startup();
    let s = b.build(&mut w);
    (w, s)
}

// req: ENG-ARCH-044
#[test]
#[should_panic(expected = "the render-extract system `draw_health` writes the component `health`")]
fn a_render_extract_system_that_writes_a_serializable_component_panics() {
    let (mut w, mut s) = extract_world(|world, _| {
        let e = world.spawn();
        world.insert(
            e,
            Health {
                current: 1.0,
                max: 1.0,
            },
        );
    });
    s.run_phase(&mut w, crate::Phase::RenderExtract);
}

#[test]
fn a_render_extract_system_may_write_a_transient_component() {
    let (mut w, mut s) = extract_world(|world, _| {
        let e = world.spawn();
        world.insert(e, Glow(3));
        let _ = world.get_mut::<Glow>(e);
    });
    s.run_phase(&mut w, crate::Phase::RenderExtract);
    // Outside render-extract, serializable writes are fine.
    let e = w.spawn();
    w.insert(
        e,
        Health {
            current: 1.0,
            max: 1.0,
        },
    );
}

// req: ENG-ARCH-044
#[test]
#[should_panic(expected = "the render-extract system `draw_health` writes the component `health`")]
fn a_render_extract_system_that_mutably_borrows_a_serializable_component_panics() {
    let (mut w, mut s) = extract_world(|world, _| {
        let found: Vec<crate::Entity> = world
            .query::<(crate::Entity, &Health)>()
            .map(|(e, _)| e)
            .collect();
        for e in found {
            if let Some(mut h) = world.get_mut::<Health>(e) {
                h.current = 0.0;
            }
        }
    });
    let e = w.spawn();
    w.insert(
        e,
        Health {
            current: 1.0,
            max: 1.0,
        },
    );
    s.run_phase(&mut w, crate::Phase::RenderExtract);
}
