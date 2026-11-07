//! The rows of ENG-ARCH's frame budget tables, as the per-phase timers count them (ENG-CORE,
//! Per-phase timers).

use std::fmt;

/// One row of ENG-ARCH's frame budget tables. Each names its timing-capture column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BudgetRow {
    /// Per tick: physics.
    Physics,
    /// Per tick: AI.
    Ai,
    /// Per tick: animation.
    Animation,
    /// Per tick: content logic.
    ContentLogic,
    /// Per tick: other gameplay, the row of a tick-phase system that names none.
    OtherGameplay,
    /// Per tick: engine upkeep, such as flushes and transform propagation.
    EngineUpkeep,
    /// Per frame: platform.
    Platform,
    /// Per frame: applying worker results.
    WorkerResults,
    /// Per frame: UI update.
    UiUpdate,
    /// Per frame: audio.
    Audio,
    /// Per frame: visual effects simulation.
    Vfx,
    /// Per frame: render extraction and submission, the row of a render-extract system that
    /// names none.
    Render,
}

impl BudgetRow {
    /// Every row, in the order of the timing capture's columns.
    pub const ALL: [Self; 12] = [
        Self::Physics,
        Self::Ai,
        Self::Animation,
        Self::ContentLogic,
        Self::OtherGameplay,
        Self::EngineUpkeep,
        Self::Platform,
        Self::WorkerResults,
        Self::UiUpdate,
        Self::Audio,
        Self::Vfx,
        Self::Render,
    ];

    /// The rows of the per-tick budget table, which pre-tick, tick, and post-tick systems
    /// count toward.
    pub const PER_TICK: [Self; 6] = [
        Self::Physics,
        Self::Ai,
        Self::Animation,
        Self::ContentLogic,
        Self::OtherGameplay,
        Self::EngineUpkeep,
    ];

    /// The rows a render-extract system can count toward.
    pub const RENDER_EXTRACT: [Self; 2] = [Self::Vfx, Self::Render];

    /// The row's timing-capture column name.
    pub const fn column(self) -> &'static str {
        match self {
            Self::Physics => "physics",
            Self::Ai => "ai",
            Self::Animation => "animation",
            Self::ContentLogic => "content_logic",
            Self::OtherGameplay => "other_gameplay",
            Self::EngineUpkeep => "engine_upkeep",
            Self::Platform => "platform",
            Self::WorkerResults => "worker_results",
            Self::UiUpdate => "ui_update",
            Self::Audio => "audio",
            Self::Vfx => "vfx",
            Self::Render => "render",
        }
    }

    /// Whether the row belongs to the per-tick table.
    pub fn is_per_tick(self) -> bool {
        Self::PER_TICK.contains(&self)
    }
}

impl fmt::Display for BudgetRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.column())
    }
}

impl BudgetRow {
    /// The row's position in [`BudgetRow::ALL`], the capture's column order.
    pub const fn index(self) -> usize {
        self as usize
    }
}
