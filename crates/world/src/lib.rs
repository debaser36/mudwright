//! The world layer (ENG-WORLD): regions and areas, the place and region content kinds,
//! persistent entity IDs, and streaming.
#![forbid(clippy::unwrap_used, clippy::expect_used)]

pub mod access;
pub mod animation;
pub mod area;
pub mod bound;
pub mod bounds;
pub mod check;
pub mod clock;
mod collision_use;
pub mod combat;
pub mod define;
pub mod dialogue;
pub mod door;
pub mod effects;
pub mod emitter;
pub mod entity_logic;
pub mod equipment;
pub mod extract;
pub mod footsteps;
pub mod holder;
pub mod ids;
pub mod inventory;
pub mod item_use;
pub mod items;
pub mod listening;
pub mod message_global;
pub mod models;
pub mod music;
pub mod nav_link;
pub mod notification;
pub mod npc;
pub mod physics;
pub mod place;
pub mod quest;
pub mod random;
pub mod regions;
pub mod reload_defs;
pub mod reload_sim;
pub mod route_graph;
pub mod routine;
pub mod savefile;
pub mod sim;
pub mod slots;
pub mod sound_event;
pub mod sounds;
pub mod state;
pub mod stream;
pub mod surface_sound;
pub mod terrain;
#[cfg(test)]
mod testkit;
pub mod timeskip;
pub mod tracked;
pub mod trigger;
pub mod ui_commands;
pub mod voice_over;
mod volume;
pub mod water;
pub mod world_audio;
pub use door::{
    AnimatedDoors, DOOR_CLOSED_POSE, DOOR_COMPONENT, DOORWAY_MARGIN, Door, DoorClosedPose,
    DoorLocked, DoorRequest, DoorState, DoorSwing, DoorSwingDone, MAX_SWING_TIME, swing_target,
};
pub use timeskip::{
    TimeSkipped, TimeSkips, place_live_npcs, register_time_skip, register_time_skip_event,
    register_time_skip_logic, skip_time,
};
pub use tracked::{Chunked, SharedChunks, Tracked};
pub use trigger::{
    DISABLE_TRIGGER, ENABLE_TRIGGER, EntityLogic, OTHER, PlacedLogic, QuietArrival,
    TRIGGER_COMPONENT, TRIGGER_DISABLED, Trigger, TriggerDisabled, register_trigger_logic,
    trigger_logic,
};
pub use voice_over::{GAME_ROOT, HEAD_HEIGHT, HEAD_SOCKET, VoiceOver, VoiceSettings, clip_path};
pub use volume::Reverb;
pub use water::{WATER_COMPONENT, Water};
pub use world_audio::WorldAudio;
pub mod writer;

pub use access::{entity_of, exists, id_of, lend, read, read_as, register_access_logic, write};
pub use area::{
    AreaInfo, AreaTable, LEAD, MARGIN, NamedEntity, REPORT_GRID, RegionReport, Relation,
    area_tables, loaded_set_at, region_report,
};
pub use bound::{BoundCheck, OutOfBoundsHook};
pub use bounds::{Aabb, BOUND};
pub use check::{
    CheckedSave, Current, Declared, Migrating, Migration, ModChanges, check_save, resolve,
};
pub use clock::{
    Clock, ClockSettings, MS_PER_HOUR, MS_PER_MINUTE, register_clock, register_clock_logic,
    reset_clock, set_clock_rate_hook,
};
pub use combat::{
    AimCamera, AttackActions, CombatSettings, HitEvent, HitTarget, register_combat,
    register_player_attack,
};
pub use define::{
    BOUND_NAMES, CHARACTER_KIND, ComponentTypes, Definition, Definitions, EntityKinds, ITEM_KIND,
    PLAYER_NAME, SLOT_KIND, character_kind, item_kind, slot_kind,
};
pub use effects::{
    DEFERRED_LIMIT, DEFERRED_WARNING, Effect, EffectCx, EffectFn, EffectQueue, LogicFns,
    NamedConditions, QueryFn, WorldEnv, WorldVars, apply_ui, content_effects, install_effects,
    queue_effect,
};
pub use effects::{
    EffectTypes, REFRESH_EFFECT, RefreshRequested, SavedEffect, condition_holds,
    register_world_effects,
};
pub use emitter::{
    Emitter, EmitterMode, Emitters, SOUND_EMITTER_COMPONENT, SoundEmitter, emitter_logic,
};
pub use entity_logic::{register_entity_logic, with_streaming};
pub use equipment::{EquipChanged, Equipped, register_equipment};
pub use extract::{
    EXTRACT_MODELS, Extracted, Model, PropModels, add_extract_systems, interpolate,
    register_extract,
};
pub use footsteps::{FOOTSTEP_ENTRY, Footstep, LANDING_ENTRY};
pub use holder::Holder;
pub use ids::{PLACED_BIT, derived_id, placed_id};
pub use inventory::{DROP_DISTANCE, Dest};
pub use item_use::{ItemUsed, use_available, use_item};
pub use items::{
    Carrier, ItemIndex, MAX_STACKS, Row, Stack, StartingStack, register_item_components,
};
pub use listening::{Listening, OCCLUSION_PERIOD, blocked, reverb_at};
pub use message_global::{
    GlobalValue, GlobalValues, MessageGlobalFn, message_globals, register_message_global,
};
pub use models::{MODEL_PRIORITY, ModelAsset, Models, USER_CHECKS};
pub use mudwright_physics::{MovementIntent, MovementMode};
pub use nav_link::{
    CrossingLink, JUMP_LINK, LinkCrossed, LinkKinds, MAX_CROSSING_TIME, NAV_LINK_COMPONENT,
    NavLink, WALK_LINK, register_link_kind,
};
pub use notification::{
    NOTIFICATION_LIMIT, Notice, Notifications, Passed, TEXT_KIND, install_notifications, notify,
    take_notifications,
};
pub use npc::{
    Candidate, Engaged, FullySimulated, Inert, Npc, RoutineState, SimSettings, SimState, Suspended,
    derived_now, disengage, engage, register_npc_components, register_npc_logic,
    register_simulation, select, select_engaged,
};
pub use physics::{
    BodyCollision, COLLIDER_SLICE, CharacterDefaults, CharacterMotion, DynamicBody, Landed,
    LooseObject, MIN_COLLIDERS_PER_FRAME, Mass, Movement, MovementCamera, MovingPlatform,
    NAVIGATION, NAVIGATION_RADIUS_BEYOND_FULL, NavTarget, Physics, PhysicsTimes, PlatformCrushed,
    Player, PlayerActions, PlayerStuck, StaticBody, TRIGGERS, TickInput, Velocity,
    load_body_collision, register_physics, register_player_movement, step_navigation,
};
pub use place::{
    BoundsSource, DEFAULT_LOAD_DISTANCE, DEFAULT_VIEW_DISTANCE, IdFn, NoBounds, PLACE_KIND,
    REGION_KIND, area_bounds, place_kind, region_kind, register_world_kinds,
    register_world_kinds_with, view_distance,
};
pub use random::{DEFAULT_SEED, SimRandom};
pub use regions::Regions;
pub use route_graph::{cook_route_graphs, cook_route_graphs_cached};
pub use routine::{ACTIVITY_KIND, DEFAULT_PACE, Period, Plan, Routine, activity_kind};
pub use savefile::{
    BuildInfo, CONTAINER_VERSION, Header, Listing, MAGIC, SaveError, SaveFile, SaveKind,
    SaveProblem, SavedMod, SchemaCategory, SchemaEntry, Thumbnail, decode_save, encode_save,
    read_listing,
};
pub use sim::{
    Derived, Marker, Route, RouteGraphs, RouteSource, RoutineEntry, SimCook, SimTable,
    StraightRoutes, derive, derive_on_plan,
};
pub use slots::{DEFAULT_AUTOSAVES, Playthrough, SaveEntry, SaveStore, Slot, new_playthrough};
pub use sound_event::{SOUND_EVENT_KIND, define_sound_events, sound_event, sound_event_kind};
pub use sounds::{QUEUED_PLAYS, SoundPlace, SoundPlay, SoundQueue, Sounds, queue_sound};
pub use state::{
    COMPONENT_DECODES, Captured, EntityRecord, Held, RawRecord, SectionKey, WorldState, capture,
    capture_shared, decode_body, decode_body_with, encode_body, install, match_to_build, schema_of,
};
pub use stream::{
    AreaStage, EntityState, Persistent, PlaceReader, Places, Resolved, Slice, StoredExtra,
    Streaming, register_components,
};
pub use surface_sound::{
    SURFACE_SOUND_KIND, SurfaceSound, WATER_SURFACE, surface_sound_kind, surface_tag,
};
pub use terrain::{
    COLOR_MAP_NAME, TERRAIN_EXTENSION, TERRAIN_KIND, TerrainJob, TerrainJobKind, TerrainStage,
    terrain_kind,
};
pub use ui_commands::{
    EquipCheck, TransferCheck, TransferRequest, UiCommand, UiCommands, apply_ui_commands,
    clear_queues, drop_stack, equip_stack, install_ui_commands, move_stack, pickup,
    queue_ui_commands, take_refusal, ui_commands_queued, unequip_stack, use_stack,
};
pub use writer::{
    Capture, DEFAULT_WARNING_SIZE, MAX_WAITING_MANUAL, SaveWriter, WriteHooks, WriteReport,
};
