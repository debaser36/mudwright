//! Playback (ENG-ANIM, Requests; Clip events): resolves each layer's requests once per tick,
//! advances cue times and crossfade weights by the tick length, and sends clip events and
//! cue-finished events.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::clip::{ClipSet, DEFAULT_CROSSFADE, Layer};

mod saved;

/// The most cues with a weight above zero that one layer holds.
pub const MAX_CUES: usize = 4;

/// A cue time within this many seconds of an event, or of its clip's end, has reached it, so
/// rounding in the time sums doesn't move a pass's end by a tick.
const EPS: f32 = 1e-4;

/// A request's priority: the highest wins a layer for the tick (ENG-ANIM, Requests).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Priority(pub i32);

impl Priority {
    /// The engine's default for locomotion.
    pub const LOW: Self = Self(0);
    /// The engine's default for activities.
    pub const MEDIUM: Self = Self(100);
    /// The engine's default for game and combat systems.
    pub const HIGH: Self = Self(200);
}

/// A request for cues on one layer, for one tick.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    /// The cues and their weights, 0–1; none fades the layer out.
    pub cues: Vec<(Arc<str>, f32)>,
    /// The priority.
    pub priority: Priority,
    /// The crossfade in seconds; without one, the first cue's clip set setting, or
    /// [`DEFAULT_CROSSFADE`].
    pub crossfade: Option<f32>,
    /// The playback rate of the requested cues.
    pub rate: f32,
    /// Whether the cues start again from their beginning if they are playing.
    pub restart: bool,
}

impl Request {
    /// One cue at full weight.
    pub fn cue(cue: &str, priority: Priority) -> Self {
        Self::blend(&[(cue, 1.0)], priority)
    }

    /// Several cues blended by weight; looping ones stay synced by normalized time.
    pub fn blend(cues: &[(&str, f32)], priority: Priority) -> Self {
        Self {
            cues: cues.iter().map(|&(c, w)| (c.into(), w)).collect(),
            priority,
            crossfade: None,
            rate: 1.0,
            restart: false,
        }
    }

    /// Sets the crossfade, in seconds.
    pub fn with_crossfade(mut self, seconds: f32) -> Self {
        self.crossfade = Some(seconds);
        self
    }

    /// Sets the playback rate.
    pub fn with_rate(mut self, rate: f32) -> Self {
        self.rate = rate;
        self
    }

    /// Starts the cues again from their beginning.
    pub fn restarting(mut self) -> Self {
        self.restart = true;
        self
    }
}

/// An event that playback sends.
#[derive(Clone, Debug, PartialEq)]
pub enum PlaybackEvent {
    /// Playback passed a clip event's time (ENG-ANIM, Clip events).
    Clip {
        /// The layer.
        layer: Layer,
        /// The cue.
        cue: Arc<str>,
        /// The clip event's name.
        event: Arc<str>,
    },
    /// A requested cue that doesn't loop reached its end, where it holds its last frame.
    CueFinished {
        /// The layer.
        layer: Layer,
        /// The cue.
        cue: Arc<str>,
    },
}

/// The clip set and cue pairs warned about as missing, so each is warned about once.
#[derive(Debug, Default)]
pub struct MissingCues {
    requested: BTreeSet<(Arc<str>, Arc<str>)>,
    dropped: BTreeSet<(Arc<str>, Arc<str>)>,
}

impl MissingCues {
    /// Logs one warning per clip set and requested cue, in development builds.
    fn warn(&mut self, set: &ClipSet, cue: &Arc<str>) {
        let key = (Arc::clone(&set.name), Arc::clone(cue));
        if cfg!(debug_assertions) && self.requested.insert(key) {
            log::warn!(
                "clip set {} has no cue {cue:?}; the layer keeps playing its current cue",
                set.name
            );
        }
    }

    /// Logs one warning per clip set and playing cue that it no longer has.
    fn dropped(&mut self, set: &ClipSet, cue: &Arc<str>) {
        if self
            .dropped
            .insert((Arc::clone(&set.name), Arc::clone(cue)))
        {
            log::warn!(
                "clip set {} no longer has the cue {cue:?}; its layer drops it and waits for the next request",
                set.name
            );
        }
    }
}

/// A cue playing on a layer.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayingCue {
    /// The cue.
    pub cue: Arc<str>,
    /// Seconds into its clip.
    pub time: f32,
    /// Its weight on the layer.
    pub weight: f32,
    /// Its weight when the running crossfade started.
    from: f32,
    /// Its weight when the running crossfade ends.
    to: f32,
    /// Its playback rate.
    rate: f32,
    /// Whether the layer's current request asked for it.
    requested: bool,
    /// Whether it started in this tick, so its first pass begins.
    fresh: bool,
    /// Whether it doesn't loop and has sent its cue-finished event.
    finished: bool,
    /// Its identity on the layer.
    id: u32,
}

/// Where a cue's time moved in one tick: the end of the pass before, if it wrapped, and the
/// span in its current pass, which starts from the pass's beginning if it began this tick.
struct Moved {
    wrapped_from: Option<f32>,
    from: Option<f32>,
    to: f32,
}

/// One layer's playback state.
#[derive(Clone, Debug, Default, PartialEq)]
struct LayerState {
    cues: Vec<PlayingCue>,
    /// The cues and weights of the request that set the layer's targets.
    target: Vec<(Arc<str>, f32)>,
    /// The running crossfade: seconds elapsed and its length.
    fade: Option<(f32, f32)>,
    /// The normalized time that the requested looping cues share.
    phase: f32,
    /// The cue that sends clip events, by identity.
    source: Option<u32>,
    next_id: u32,
    /// This tick's winning request.
    pending: Option<Request>,
}

/// A requested root-motion cue of the base layer, and the spans of clip time it moved in the
/// last tick: two if it wrapped.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RootCue {
    pub(crate) cue: Arc<str>,
    /// Its weight in the request.
    pub(crate) weight: f32,
    pub(crate) spans: Vec<(f32, f32)>,
}

/// The playback state of a skinned entity that animates (ENG-ANIM, Animation logic).
#[derive(Clone, Debug, PartialEq)]
pub struct Animator {
    /// The clip set.
    pub clip_set: Arc<str>,
    layers: [LayerState; 3],
    /// The base layer's root-motion cues in the last tick.
    root: Vec<RootCue>,
    /// Whether its cues are yet to be checked against its clip set, as after a load or a
    /// change to the set.
    unchecked: bool,
}

impl Animator {
    /// An animator for `clip_set` with nothing playing.
    pub fn new(clip_set: &str) -> Self {
        Self {
            clip_set: clip_set.into(),
            layers: Default::default(),
            root: Vec::new(),
            unchecked: false,
        }
    }

    /// Requests cues on a layer for this tick. The highest priority wins; on a tie, the later
    /// request.
    pub fn request(&mut self, layer: Layer, request: Request) {
        let Some(state) = self.layers.get_mut(layer.index()) else {
            return;
        };
        if state
            .pending
            .as_ref()
            .is_none_or(|p| request.priority >= p.priority)
        {
            state.pending = Some(request);
        }
    }

    /// The cues playing on a layer.
    pub fn cues(&self, layer: Layer) -> &[PlayingCue] {
        self.layers.get(layer.index()).map_or(&[], |s| &s.cues)
    }

    /// The cues and weights of the request a layer plays.
    pub fn requested(&self, layer: Layer) -> &[(Arc<str>, f32)] {
        self.layers.get(layer.index()).map_or(&[], |s| &s.target)
    }

    /// Whether a layer's request plays `cue` and it has finished: it doesn't loop and reached
    /// its end, where it holds its last frame.
    pub fn finished(&self, layer: Layer, cue: &str) -> bool {
        self.cues(layer)
            .iter()
            .rev()
            .find(|c| c.requested && &*c.cue == cue)
            .is_some_and(|c| c.finished)
    }

    /// One tick of playback: resolves each layer's request, advances its cues by `dt` seconds
    /// times their rates, and appends the clip and cue-finished events it sends.
    pub fn playback(
        &mut self,
        set: &ClipSet,
        dt: f32,
        missing: &mut MissingCues,
        events: &mut Vec<PlaybackEvent>,
    ) {
        self.root.clear();
        if std::mem::take(&mut self.unchecked) {
            for state in &mut self.layers {
                state.fit(set, missing);
            }
        }
        for (layer, state) in Layer::ALL.into_iter().zip(&mut self.layers) {
            if let Some(request) = state.pending.take() {
                state.resolve(request, set, missing);
            }
            let before: Vec<(u32, f32)> = state.cues.iter().map(|c| (c.id, c.time)).collect();
            state.advance(layer, set, dt, events);
            if layer == Layer::Base {
                self.root = state.root_cues(set, &before);
            }
        }
    }

    /// The base layer's requested root-motion cues in the last tick, which move the character
    /// (ENG-ANIM, Root motion).
    pub(crate) fn root_cues(&self) -> &[RootCue] {
        &self.root
    }

    /// Fits its cues to its clip set in its next playback, as after a load: its set changed.
    pub(crate) fn refit(&mut self) {
        self.unchecked = true;
    }
}

impl LayerState {
    /// Fits the layer to its clip set: a cue the set doesn't have is dropped, with one warning,
    /// and a cue's time is clamped to its clip's length. A layer left with none of its
    /// requested cues waits for the next request.
    fn fit(&mut self, set: &ClipSet, missing: &mut MissingCues) {
        for c in &mut self.cues {
            match set.cue(&c.cue) {
                Some(s) => c.time = c.time.min(s.clip.play_length()),
                None => missing.dropped(set, &c.cue),
            }
        }
        self.cues.retain(|c| set.cue(&c.cue).is_some());
        // The requested looping cues take their times from the normalized time they share,
        // which follows the heaviest one's time where its clip's length changed.
        let synced = self
            .cues
            .iter()
            .filter(|c| c.requested)
            .filter_map(|c| {
                let s = set.cue(&c.cue).filter(|s| s.looping)?;
                Some((c.to, c.time, s.clip.play_length()))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, time, length)) = synced
            && (self.phase * length - time).abs() > EPS
        {
            self.phase = (time / length).min(1.0);
        }
        self.target.retain(|(c, _)| set.cue(c).is_some());
        if !self.cues.iter().any(|c| c.requested) {
            self.target.clear();
        }
        if self.cues.is_empty() {
            self.fade = None;
        }
        if !self.cues.iter().any(|c| Some(c.id) == self.source) {
            self.source = self.heaviest();
        }
    }

    /// The requested root-motion cues and the clip time each moved through since `before`, its
    /// cues' times before the tick's advance.
    fn root_cues(&self, set: &ClipSet, before: &[(u32, f32)]) -> Vec<RootCue> {
        let mut out = Vec::new();
        for c in self.cues.iter().filter(|c| c.requested) {
            let Some(s) = set.cue(&c.cue).filter(|s| s.root_motion) else {
                continue;
            };
            let from = before
                .iter()
                .find(|(id, _)| *id == c.id)
                .map_or(0.0, |(_, t)| *t);
            let spans = if c.time >= from {
                vec![(from, c.time)]
            } else {
                vec![(from, s.clip.play_length()), (0.0, c.time)]
            };
            out.push(RootCue {
                cue: Arc::clone(&c.cue),
                weight: c.to,
                spans,
            });
        }
        out
    }

    /// Applies the tick's winning request.
    fn resolve(&mut self, request: Request, set: &ClipSet, missing: &mut MissingCues) {
        let asked = !request.cues.is_empty();
        let mut cues: Vec<(Arc<str>, f32)> = Vec::new();
        for (cue, w) in request.cues {
            if set.cue(&cue).is_some() {
                cues.push((cue, w.clamp(0.0, 1.0)));
            } else {
                missing.warn(set, &cue);
            }
        }
        if asked && cues.is_empty() {
            return;
        }
        cues.sort_by(|a, b| b.1.total_cmp(&a.1));
        cues.truncate(MAX_CUES);
        let same = !request.restart
            && cues.len() == self.target.len()
            && cues
                .iter()
                .all(|(c, _)| self.target.iter().any(|(t, _)| t == c));
        if same {
            self.retarget(&cues, request.rate);
            return;
        }
        let first = cues.first().and_then(|(c, _)| set.cue(c));
        let length = request
            .crossfade
            .or_else(|| first.and_then(|c| c.crossfade))
            .unwrap_or(DEFAULT_CROSSFADE)
            .max(0.0);
        for c in &mut self.cues {
            c.from = c.weight;
            c.to = 0.0;
            c.requested = false;
        }
        let mut new = Vec::new();
        for (cue, w) in &cues {
            let playing = (!request.restart)
                .then(|| self.cues.iter_mut().rev().find(|c| &c.cue == cue))
                .flatten();
            if let Some(c) = playing {
                c.to = *w;
                c.rate = request.rate;
                c.requested = true;
            } else {
                new.push(self.next_id);
                self.cues.push(PlayingCue {
                    cue: Arc::clone(cue),
                    time: 0.0,
                    weight: 0.0,
                    from: 0.0,
                    to: *w,
                    rate: request.rate,
                    requested: true,
                    fresh: true,
                    finished: false,
                    id: self.next_id,
                });
                self.next_id = self.next_id.wrapping_add(1);
            }
        }
        self.sync(set, &new);
        self.cues.retain(|c| c.requested || c.weight > 0.0);
        while self.cues.len() > MAX_CUES {
            let lightest = self
                .cues
                .iter()
                .enumerate()
                .filter(|(_, c)| !c.requested)
                .min_by(|a, b| a.1.weight.total_cmp(&b.1.weight))
                .map(|(i, _)| i);
            match lightest {
                Some(i) => drop(self.cues.remove(i)),
                None => break,
            }
        }
        self.target = cues;
        self.fade = Some((0.0, length));
        self.source = self.heaviest();
    }

    /// The same cues requested again: their weights and rate change, and neither they nor the
    /// running crossfade restart.
    fn retarget(&mut self, cues: &[(Arc<str>, f32)], rate: f32) {
        for (cue, w) in cues {
            if let Some(c) = self
                .cues
                .iter_mut()
                .rev()
                .find(|c| c.requested && &c.cue == cue)
            {
                c.to = *w;
                c.rate = rate;
                if self.fade.is_none() {
                    c.from = *w;
                    c.weight = *w;
                }
            }
        }
        self.target = cues.to_vec();
    }

    /// Puts the requested looping cues just added at the normalized time of the heaviest one
    /// already playing, which they share from now on.
    fn sync(&mut self, set: &ClipSet, new: &[u32]) {
        let looping = |c: &PlayingCue| set.cue(&c.cue).filter(|s| s.looping && c.requested);
        let phase = self
            .cues
            .iter()
            .filter(|c| !new.contains(&c.id))
            .filter_map(|c| looping(c).map(|s| (c.weight, c.time / s.clip.play_length())))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(0.0, |(_, p)| p);
        for c in &mut self.cues {
            if let Some(s) = looping(c) {
                c.time = phase * s.clip.play_length();
            }
        }
        self.phase = phase;
    }

    /// The requested cue with the highest weight, then target weight, first in request order.
    fn heaviest(&self) -> Option<u32> {
        let mut best: Option<&PlayingCue> = None;
        for (cue, _) in &self.target {
            let Some(c) = self
                .cues
                .iter()
                .rev()
                .find(|c| c.requested && &c.cue == cue)
            else {
                continue;
            };
            if best.is_none_or(|b| (c.weight, c.to) > (b.weight, b.to)) {
                best = Some(c);
            }
        }
        best.map(|c| c.id)
    }

    /// Advances the crossfade and the cue times by one tick, and sends the tick's events.
    fn advance(&mut self, layer: Layer, set: &ClipSet, dt: f32, events: &mut Vec<PlaybackEvent>) {
        if let Some((elapsed, length)) = self.fade {
            let elapsed = elapsed + dt;
            let f = if length > 0.0 { elapsed / length } else { 1.0 };
            let done = f + EPS >= 1.0;
            for c in &mut self.cues {
                c.weight = if done {
                    c.to
                } else {
                    c.from + (c.to - c.from) * f
                };
            }
            self.fade = (!done).then_some((elapsed, length));
            self.cues.retain(|c| c.requested || c.weight > 0.0);
        }
        let moved = self.advance_times(set, dt);
        self.send_clip_events(layer, set, &moved, events);
        for c in &mut self.cues {
            let end = set
                .cue(&c.cue)
                .filter(|s| !s.looping)
                .map(|s| s.clip.play_length());
            if !c.finished && end.is_some_and(|end| c.time + EPS >= end) {
                c.finished = true;
                if c.requested {
                    events.push(PlaybackEvent::CueFinished {
                        layer,
                        cue: Arc::clone(&c.cue),
                    });
                }
            }
            c.fresh = false;
        }
    }

    /// Advances every cue's time: the requested looping cues by their shared normalized time,
    /// over the weight-blended length of their clips; the others on their own.
    fn advance_times(&mut self, set: &ClipSet, dt: f32) -> Vec<Moved> {
        let synced = |c: &PlayingCue| {
            set.cue(&c.cue)
                .filter(|s| s.looping && c.requested)
                .map(|s| s.clip.play_length())
        };
        let (mut weighted, mut weights, mut plain, mut count, mut rate) =
            (0.0, 0.0, 0.0, 0.0f32, 1.0);
        for c in &self.cues {
            if let Some(len) = synced(c) {
                weighted += c.to * len;
                weights += c.to;
                plain += len;
                count += 1.0;
                rate = c.rate;
            }
        }
        let cycle = if weights > 0.0 {
            weighted / weights
        } else {
            plain / count.max(1.0)
        };
        let mut wrapped = false;
        if count > 0.0 && cycle > 0.0 {
            self.phase += dt * rate / cycle;
            if self.phase + EPS / cycle >= 1.0 {
                self.phase = (self.phase - 1.0).max(0.0);
                wrapped = true;
            }
        }
        let mut moved = Vec::with_capacity(self.cues.len());
        for c in &mut self.cues {
            let before = c.time;
            let mut turned = false;
            if let Some(len) = synced(c) {
                c.time = self.phase * len;
                turned = wrapped;
            } else if let Some(s) = set.cue(&c.cue) {
                let len = s.clip.play_length();
                c.time += dt * c.rate;
                if c.time + EPS >= len {
                    if s.looping {
                        c.time = (c.time - len).max(0.0);
                        turned = true;
                    } else {
                        c.time = len;
                    }
                }
            }
            moved.push(Moved {
                wrapped_from: (turned && !c.fresh).then_some(before),
                from: (!c.fresh && !turned).then_some(before),
                to: c.time,
            });
        }
        moved
    }

    /// Sends the clip events of the cue that sends them, choosing it again when a pass of it
    /// begins (ENG-ANIM, Clip events).
    fn send_clip_events(
        &mut self,
        layer: Layer,
        set: &ClipSet,
        moved: &[Moved],
        events: &mut Vec<PlaybackEvent>,
    ) {
        let index = |s: &Self, id: Option<u32>| s.cues.iter().position(|c| Some(c.id) == id);
        let mut send = |c: &PlayingCue, from: Option<f32>, to: f32| {
            let Some(settings) = set.cue(&c.cue) else {
                return;
            };
            for e in &settings.events {
                if from.is_none_or(|f| e.time > f + EPS) && e.time <= to + EPS {
                    events.push(PlaybackEvent::Clip {
                        layer,
                        cue: Arc::clone(&c.cue),
                        event: Arc::clone(&e.name),
                    });
                }
            }
        };
        let old = index(self, self.source);
        let begins = old
            .and_then(|i| moved.get(i))
            .is_none_or(|m| m.from.is_none());
        if let Some((c, m)) = old.and_then(|i| Some((self.cues.get(i)?, moved.get(i)?))) {
            if let Some(before) = m.wrapped_from {
                let length = set.cue(&c.cue).map_or(0.0, |s| s.clip.play_length());
                send(c, Some(before), length);
            }
            if !begins {
                send(c, m.from, m.to);
                return;
            }
        }
        self.source = self.heaviest();
        let new = index(self, self.source);
        if let Some((c, m)) = new.and_then(|i| Some((self.cues.get(i)?, moved.get(i)?))) {
            send(c, if new == old { None } else { m.from }, m.to);
        }
    }
}
