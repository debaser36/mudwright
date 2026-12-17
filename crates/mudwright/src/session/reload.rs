//! The world's side of hot reload (ENG-DATA, Hot reload): what a session loads from, derived
//! from the active data content, and a batch's result applied to the running world as one
//! unit.

use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_content::{ContentStore, ReloadReport};
use mudwright_core::math::Vec3;
use mudwright_world::area::area_tables_sim;
use mudwright_world::dialogue::{DIALOGUE_KIND, DialogueTable, reload_dialogues};
use mudwright_world::quest::{QUEST_KIND, QuestTable, reload_quests};
use mudwright_world::{
    BoundsSource, ClockSettings, EntityKinds, NamedConditions, PLACE_KIND, RouteSource, SimCook,
};

use super::{Session, WorldSource};

/// What turns the active data content into what a world session loads from, the same way at
/// boot and after every reload.
pub struct WorldContent {
    /// The defining kinds, which build the entity definitions.
    pub entity_kinds: EntityKinds,
    /// What is known of the assets place entries name, for the areas' bounds.
    pub bounds: Arc<dyn BoundsSource>,
    /// The clock settings the routines are timed by.
    pub clock: ClockSettings,
    /// Where the routines' routes come from.
    pub routes: Arc<dyn RouteSource>,
}

impl WorldContent {
    /// The source of a world over the store's entries, whose new game starts at `start`.
    pub fn source(&self, store: &ContentStore, start: (String, Vec3)) -> WorldSource {
        let cook = SimCook {
            clock: self.clock,
            routes: &*self.routes,
        };
        let (tables, warnings) = area_tables_sim(store.entries(), &*self.bounds, &cook);
        for w in warnings {
            log::warn!("{w}");
        }
        let places: BTreeMap<_, _> = store
            .entries()
            .filter(|c| c.entry.kind == PLACE_KIND)
            .map(|c| (c.entry.id.clone(), c.clone()))
            .collect();
        WorldSource {
            tables,
            places: Arc::new(places),
            start,
            definitions: Arc::new(self.entity_kinds.definitions(store.entries())),
            conditions: NamedConditions::of(store.entries()),
        }
    }
}

impl Session {
    /// Applies a reload batch's result as one unit, between frames: `store` holds the content
    /// the batch left active and `report` what it changed. A loaded world takes the new
    /// definitions, named conditions, area tables, routines, place entries, dialogues, and quests, and areas,
    /// new games, and loads read the new content from here on. Returns the warnings, which
    /// `reports` also holds.
    pub fn reload(
        &mut self,
        content: &WorldContent,
        store: &ContentStore,
        report: &ReloadReport,
    ) -> Vec<String> {
        let changed: Vec<_> = report.applied.iter().chain(&report.removed).collect();
        if changed.is_empty() {
            return Vec::new();
        }
        self.source = content.source(store, self.source.start.clone());
        // First, since the areas' conditions are evaluated below.
        self.world.insert_resource(self.source.conditions.clone());
        let mut warnings = Vec::new();
        if let Some(regions) = self.regions.as_mut() {
            // Definitions first: the place entries are read against them, and a changed
            // routine is found by comparing with the routines from before.
            warnings.extend(
                regions
                    .streaming_mut()
                    .reload_definitions(&mut self.world, self.source.definitions.clone()),
            );
            let region = regions.region().to_owned();
            let table = self.source.tables.get(&region);
            let active = table
                .map(|t| Self::active_areas(&self.world, t))
                .unwrap_or_default();
            warnings.extend(regions.reload_tables(
                &mut self.world,
                self.source.tables.clone(),
                &active,
            ));
            let streaming = regions.streaming_mut();
            streaming.reread(&mut self.pool, &self.source.places);
            for (kind, id) in &report.applied {
                if kind == PLACE_KIND
                    && let Some(entry) = store.get(kind, id)
                    && let Some(info) = table.and_then(|t| t.areas.get(id))
                {
                    warnings.extend(streaming.reload_place(&mut self.world, entry, info.clone()));
                }
            }
        }
        // The world's own functions log what they return; dialogue's and quests' don't.
        let mut unlogged = Vec::new();
        let touched = |kind: &str| changed.iter().any(|(k, _)| k == kind);
        if touched(DIALOGUE_KIND) {
            let table = Arc::new(DialogueTable::of(store.entries()));
            unlogged.extend(self.with_world(|w| reload_dialogues(w, table)));
        }
        if touched(QUEST_KIND) {
            let table = Arc::new(QuestTable::of(store.entries()));
            unlogged.extend(self.with_world(|w| reload_quests(w, table)));
        }
        for w in &unlogged {
            log::warn!("{w}");
        }
        warnings.extend(unlogged);
        self.reports.extend(warnings.iter().cloned());
        warnings
    }
}
