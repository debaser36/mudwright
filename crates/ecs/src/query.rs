//! Queries: the terms a query is made of, and the query iterator (ENG-CORE, Queries and
//! borrowing).

use std::any::type_name;
use std::marker::PhantomData;

use crate::Entity;
use crate::borrow::{ExclusiveGuard, SharedGuard, conflict};
use crate::storage::{Mut, Ref, Storage};
use crate::world::World;

/// A query term, or a tuple of them. Implemented for `&T`, `&mut T`, `Option<&T>`,
/// `Option<&mut T>`, [`Entity`], [`With`], [`Without`], [`Changed`], and tuples of up to eight
/// terms.
pub trait QueryData {
    /// The borrowed storages, with their borrow guards.
    type State<'w>;
    /// What the query yields for one entity.
    type Item<'w>;

    /// Borrows the storages the term reads.
    ///
    /// # Panics
    ///
    /// On a borrow conflict or an unregistered type.
    fn acquire(world: &World) -> Self::State<'_>;

    /// The entities of the first required component term, in dense order.
    fn driver<'w>(state: &Self::State<'w>) -> Option<&'w [Entity]>;

    /// The entity's item, or nothing if the entity fails the term. Mutable writes stamp
    /// `epoch`; `Changed` terms pass components stamped after `since`.
    fn fetch<'w>(
        state: &Self::State<'w>,
        entity: Entity,
        epoch: u64,
        since: u64,
    ) -> Option<Self::Item<'w>>;

    /// The term as written, with registered names, for panic messages.
    fn describe(world: &World, out: &mut Vec<String>);
}

/// Limits a query to entities that have `T`, without borrowing it.
pub struct With<T>(PhantomData<fn() -> T>);

/// Limits a query to entities that lack `T`, without borrowing it.
pub struct Without<T>(PhantomData<fn() -> T>);

/// Limits a query to entities whose `T` changed after the consumer's last run: stamped
/// later than its last-run epoch (ENG-CORE, Change detection). Doesn't borrow `T`.
pub struct Changed<T>(PhantomData<fn() -> T>);

fn shared<T: 'static>(world: &World) -> (&Storage<T>, SharedGuard<'_>) {
    let storage = world.storage::<T>();
    match storage.flag.shared() {
        Ok(guard) => (storage, guard),
        Err(held) => conflict(&format!("&{}", storage.name), &held.term(storage.name)),
    }
}

fn exclusive<T: 'static>(world: &World) -> (&Storage<T>, ExclusiveGuard<'_>) {
    world.forbid_extract_write::<T>();
    let storage = world.storage::<T>();
    match storage.flag.exclusive() {
        Ok(guard) => (storage, guard),
        Err(held) => conflict(&format!("&mut {}", storage.name), &held.term(storage.name)),
    }
}

impl<T: 'static> QueryData for &T {
    type State<'w> = (&'w Storage<T>, SharedGuard<'w>);
    type Item<'w> = Ref<'w, T>;

    fn acquire(world: &World) -> Self::State<'_> {
        shared(world)
    }

    fn driver<'w>(state: &Self::State<'w>) -> Option<&'w [Entity]> {
        Some(state.0.entities())
    }

    fn fetch<'w>(
        state: &Self::State<'w>,
        entity: Entity,
        _: u64,
        _: u64,
    ) -> Option<Self::Item<'w>> {
        state.0.read(entity, None)
    }

    fn describe(world: &World, out: &mut Vec<String>) {
        out.push(format!("&{}", world.registry().name_of::<T>()));
    }
}

impl<T: 'static> QueryData for &mut T {
    type State<'w> = (&'w Storage<T>, ExclusiveGuard<'w>);
    type Item<'w> = Mut<'w, T>;

    fn acquire(world: &World) -> Self::State<'_> {
        exclusive(world)
    }

    fn driver<'w>(state: &Self::State<'w>) -> Option<&'w [Entity]> {
        Some(state.0.entities())
    }

    fn fetch<'w>(
        state: &Self::State<'w>,
        entity: Entity,
        epoch: u64,
        _: u64,
    ) -> Option<Self::Item<'w>> {
        state.0.write(entity, epoch, None)
    }

    fn describe(world: &World, out: &mut Vec<String>) {
        out.push(format!("&mut {}", world.registry().name_of::<T>()));
    }
}

impl<T: 'static> QueryData for Option<&T> {
    type State<'w> = (&'w Storage<T>, SharedGuard<'w>);
    type Item<'w> = Option<Ref<'w, T>>;

    fn acquire(world: &World) -> Self::State<'_> {
        shared(world)
    }

    fn driver<'w>(_: &Self::State<'w>) -> Option<&'w [Entity]> {
        None
    }

    fn fetch<'w>(
        state: &Self::State<'w>,
        entity: Entity,
        _: u64,
        _: u64,
    ) -> Option<Self::Item<'w>> {
        Some(state.0.read(entity, None))
    }

    fn describe(world: &World, out: &mut Vec<String>) {
        out.push(format!("Option<&{}>", world.registry().name_of::<T>()));
    }
}

impl<T: 'static> QueryData for Option<&mut T> {
    type State<'w> = (&'w Storage<T>, ExclusiveGuard<'w>);
    type Item<'w> = Option<Mut<'w, T>>;

    fn acquire(world: &World) -> Self::State<'_> {
        exclusive(world)
    }

    fn driver<'w>(_: &Self::State<'w>) -> Option<&'w [Entity]> {
        None
    }

    fn fetch<'w>(
        state: &Self::State<'w>,
        entity: Entity,
        epoch: u64,
        _: u64,
    ) -> Option<Self::Item<'w>> {
        Some(state.0.write(entity, epoch, None))
    }

    fn describe(world: &World, out: &mut Vec<String>) {
        out.push(format!("Option<&mut {}>", world.registry().name_of::<T>()));
    }
}

impl QueryData for Entity {
    type State<'w> = ();
    type Item<'w> = Entity;

    fn acquire(_: &World) -> Self::State<'_> {}

    fn driver<'w>(_: &Self::State<'w>) -> Option<&'w [Entity]> {
        None
    }

    fn fetch<'w>(_: &Self::State<'w>, entity: Entity, _: u64, _: u64) -> Option<Self::Item<'w>> {
        Some(entity)
    }

    fn describe(_: &World, out: &mut Vec<String>) {
        out.push("Entity".to_owned());
    }
}

impl<T: 'static> QueryData for With<T> {
    type State<'w> = &'w Storage<T>;
    type Item<'w> = ();

    fn acquire(world: &World) -> Self::State<'_> {
        world.storage::<T>()
    }

    fn driver<'w>(_: &Self::State<'w>) -> Option<&'w [Entity]> {
        None
    }

    fn fetch<'w>(
        state: &Self::State<'w>,
        entity: Entity,
        _: u64,
        _: u64,
    ) -> Option<Self::Item<'w>> {
        state.contains(entity).then_some(())
    }

    fn describe(world: &World, out: &mut Vec<String>) {
        out.push(format!("With<{}>", world.registry().name_of::<T>()));
    }
}

impl<T: 'static> QueryData for Without<T> {
    type State<'w> = &'w Storage<T>;
    type Item<'w> = ();

    fn acquire(world: &World) -> Self::State<'_> {
        world.storage::<T>()
    }

    fn driver<'w>(_: &Self::State<'w>) -> Option<&'w [Entity]> {
        None
    }

    fn fetch<'w>(
        state: &Self::State<'w>,
        entity: Entity,
        _: u64,
        _: u64,
    ) -> Option<Self::Item<'w>> {
        (!state.contains(entity)).then_some(())
    }

    fn describe(world: &World, out: &mut Vec<String>) {
        out.push(format!("Without<{}>", world.registry().name_of::<T>()));
    }
}

impl<T: 'static> QueryData for Changed<T> {
    type State<'w> = &'w Storage<T>;
    type Item<'w> = ();

    fn acquire(world: &World) -> Self::State<'_> {
        world.storage::<T>()
    }

    fn driver<'w>(_: &Self::State<'w>) -> Option<&'w [Entity]> {
        None
    }

    fn fetch<'w>(
        state: &Self::State<'w>,
        entity: Entity,
        _: u64,
        since: u64,
    ) -> Option<Self::Item<'w>> {
        state.stamp(entity).is_some_and(|s| s > since).then_some(())
    }

    fn describe(world: &World, out: &mut Vec<String>) {
        out.push(format!("Changed<{}>", world.registry().name_of::<T>()));
    }
}

macro_rules! tuple_query {
    ($($t:ident $i:tt),+) => {
        impl<$($t: QueryData),+> QueryData for ($($t,)+) {
            type State<'w> = ($($t::State<'w>,)+);
            type Item<'w> = ($($t::Item<'w>,)+);

            fn acquire(world: &World) -> Self::State<'_> {
                ($($t::acquire(world),)+)
            }

            fn driver<'w>(state: &Self::State<'w>) -> Option<&'w [Entity]> {
                None $(.or_else(|| $t::driver(&state.$i)))+
            }

            fn fetch<'w>(
                state: &Self::State<'w>,
                entity: Entity,
                epoch: u64,
                since: u64,
            ) -> Option<Self::Item<'w>> {
                Some(($($t::fetch(&state.$i, entity, epoch, since)?,)+))
            }

            fn describe(world: &World, out: &mut Vec<String>) {
                $($t::describe(world, out);)+
            }
        }
    };
}

tuple_query!(A 0);
tuple_query!(A 0, B 1);
tuple_query!(A 0, B 1, C 2);
tuple_query!(A 0, B 1, C 2, D 3);
tuple_query!(A 0, B 1, C 2, D 3, E 4);
tuple_query!(A 0, B 1, C 2, D 3, E 4, F 5);
tuple_query!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
tuple_query!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);

/// A live query: an iterator over the entities its terms select, in the dense order of its
/// first required component term's storage. Its borrows end when it is dropped.
pub struct Query<'w, Q: QueryData> {
    state: Q::State<'w>,
    entities: &'w [Entity],
    next: usize,
    epoch: u64,
    since: u64,
}

impl<'w, Q: QueryData> Query<'w, Q> {
    pub(crate) fn new(world: &'w World, since: u64) -> Self {
        let state = Q::acquire(world);
        let Some(entities) = Q::driver(&state) else {
            let mut terms = Vec::new();
            Q::describe(world, &mut terms);
            panic!(
                "query `({})` has no required component term ({})",
                terms.join(", "),
                type_name::<Q>()
            );
        };
        Self {
            state,
            entities,
            next: 0,
            epoch: world.epoch(),
            since,
        }
    }
}

impl<'w, Q: QueryData> Iterator for Query<'w, Q> {
    type Item = Q::Item<'w>;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(&entity) = self.entities.get(self.next) {
            self.next += 1;
            if let Some(item) = Q::fetch(&self.state, entity, self.epoch, self.since) {
                return Some(item);
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.entities.len() - self.next))
    }
}
