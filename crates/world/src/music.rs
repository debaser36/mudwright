//! Music and ambience bed selection (ENG-AUD, Music; Ambience): the `music_track` and
//! `ambience_bed` kinds, and the [`Selector`] that plays the highest-ranked entry whose
//! condition holds, with linger and crossfades.

use std::cmp::Reverse;
use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use mudwright_audio::{Audio, Bus, Placement, Play, SoundSource, VoiceClass, VoiceHandle};
use mudwright_content::{
    Checked, CompiledCondition, ContentKind, Entry, Field, FieldType as T, Schema, Value, ValueKind,
};

/// The music track kind's name.
pub const MUSIC_TRACK_KIND: &str = "music_track";
/// The ambience bed kind's name.
pub const AMBIENCE_BED_KIND: &str = "ambience_bed";
/// A track's fade time if its entry sets none, in seconds.
pub const DEFAULT_FADE: f32 = 2.0;
/// A track's linger time if its entry sets none, in seconds.
pub const DEFAULT_LINGER: f32 = 5.0;
/// How often the conditions are evaluated, in seconds of real time: 4 Hz.
pub const CHECK_INTERVAL: f64 = 0.25;

/// The `music_track` kind.
pub fn music_track_kind() -> ContentKind {
    selectable_kind(MUSIC_TRACK_KIND)
}

/// The `ambience_bed` kind.
pub fn ambience_bed_kind() -> ContentKind {
    selectable_kind(AMBIENCE_BED_KIND)
}

fn selectable_kind(name: &str) -> ContentKind {
    ContentKind {
        name: name.to_owned(),
        schema: Schema::new(vec![
            Field::required("sound", T::AssetPath),
            Field::optional("condition", T::Condition),
            Field::optional("priority", T::Int),
            Field::optional("fade", T::Float),
            Field::optional("linger", T::Float),
        ]),
        cook_version: 1,
        check: Some(Arc::new(check_selectable)),
    }
}

fn seconds(v: &Value) -> Option<f32> {
    match v.kind {
        ValueKind::Float(f) => Some(f as f32),
        ValueKind::Int(i) => Some(i as f32),
        _ => None,
    }
}

/// The check of a music track or ambience bed: fade and linger times not negative.
fn check_selectable(entry: &Entry) -> Vec<(usize, String)> {
    ["fade", "linger"]
        .into_iter()
        .filter_map(|field| {
            let v = entry.fields.get(field)?;
            seconds(v)
                .is_none_or(|s| !(s >= 0.0 && s.is_finite()))
                .then(|| (v.span.start, format!("`{field}` must be at least 0")))
        })
        .collect()
}

/// A music track or ambience bed, as its validated entry gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// The entry ID.
    pub id: Arc<str>,
    /// The sound asset's logical path.
    pub sound: Arc<str>,
    /// When it may play; without one, always.
    pub condition: Option<CompiledCondition>,
    /// Higher ranks first; ties go to the lower entry ID.
    pub priority: i64,
    /// Seconds it takes to fade in or out.
    pub fade: f32,
    /// Seconds its condition must have been false before a lower-ranked track takes over.
    pub linger: f32,
}

/// The tracks of one kind among validated entries, `music_track` or `ambience_bed`.
pub fn tracks<'a>(entries: impl IntoIterator<Item = &'a Checked>, kind: &str) -> Vec<Track> {
    entries
        .into_iter()
        .filter(|c| c.entry.kind == kind)
        .filter_map(|c| {
            let fields = &c.entry.fields;
            let time = |field, default| fields.get(field).and_then(seconds).unwrap_or(default);
            Some(Track {
                id: Arc::from(c.entry.id.as_str()),
                sound: Arc::from(fields.get("sound")?.as_str()?),
                condition: c
                    .conditions
                    .iter()
                    .find(|(path, _)| path == "condition")
                    .map(|(_, c)| c.clone()),
                priority: match fields.get("priority").map(|v| &v.kind) {
                    Some(ValueKind::Int(p)) => *p,
                    _ => 0,
                },
                fade: time("fade", DEFAULT_FADE),
                linger: time("linger", DEFAULT_LINGER),
            })
        })
        .collect()
}

/// A track that has a voice, or plays silence because its sound is missing.
#[derive(Debug)]
struct Playing {
    id: Arc<str>,
    voice: Option<VoiceHandle>,
    /// Whether its voice is still to start, once a reserved voice is free.
    waiting: bool,
    /// Fade progress from 0, silent, to 1, full; the gain follows an equal-power curve.
    level: f32,
    fade: f32,
}

impl Playing {
    fn gain(&self) -> f32 {
        (self.level.clamp(0.0, 1.0) * FRAC_PI_2).sin()
    }

    /// Moves the level `elapsed` seconds toward full, or toward silence.
    fn advance(&mut self, elapsed: f32, up: bool) {
        let step = if self.fade > 0.0 {
            elapsed / self.fade
        } else {
            1.0
        };
        self.level = if up {
            (self.level + step).min(1.0)
        } else {
            (self.level - step).max(0.0)
        };
    }
}

/// Chooses and plays one channel's tracks: music on the music bus, or ambience beds on the
/// ambience bus (ENG-AUD, Music; Ambience).
///
/// It evaluates the conditions at 4 Hz of real time. A track ranked above the playing one
/// takes over as soon as its condition holds; a lower-ranked one, or silence, only after the
/// playing track's condition has been false for its linger time. On a change, the old track
/// fades out over its fade time while the new one fades in over its own.
#[derive(Debug)]
pub struct Selector {
    class: VoiceClass,
    bus: Bus,
    /// The tracks in rank order: priority, high first, then entry ID.
    tracks: Vec<Track>,
    current: Option<Playing>,
    leaving: Option<Playing>,
    /// Voices stopped at once, which keep their reserved voice until they end.
    ending: Vec<VoiceHandle>,
    /// The highest-ranked track whose condition held at the last evaluation.
    want: Option<Arc<str>>,
    /// Since when the current track's condition has been false: taken as halfway between
    /// the last evaluation where it held and the first where it didn't.
    false_since: Option<f64>,
    now: f64,
    next_check: f64,
}

impl Selector {
    /// The music selector.
    pub fn music() -> Self {
        Self::new(VoiceClass::Music, Bus::Music)
    }

    /// The ambience bed selector.
    pub fn beds() -> Self {
        Self::new(VoiceClass::Bed, Bus::Ambience)
    }

    fn new(class: VoiceClass, bus: Bus) -> Self {
        Self {
            class,
            bus,
            tracks: Vec::new(),
            current: None,
            leaving: None,
            ending: Vec::new(),
            want: None,
            false_since: None,
            now: 0.0,
            next_check: 0.0,
        }
    }

    /// Replaces the tracks, as after a load or a hot reload, and evaluates them at the next
    /// update. Their order doesn't matter: ranks come from priority and entry ID alone, so
    /// mod load order never changes the winner.
    pub fn set_tracks(&mut self, mut tracks: Vec<Track>) {
        tracks.sort_by(|a, b| {
            Reverse(a.priority)
                .cmp(&Reverse(b.priority))
                .then_with(|| a.id.cmp(&b.id))
        });
        self.tracks = tracks;
        self.next_check = self.now;
    }

    /// Starts over after loading a save or restoring a snapshot, which stops every voice
    /// (ENG-AUD, Saves and edit mode): the tracks are evaluated at the next update, and the
    /// winner fades in from silence over its fade time. Its own voices are stopped here too;
    /// each keeps its reserved voice until it has faded out.
    pub fn restart(&mut self, audio: &mut Audio) {
        for playing in [self.current.take(), self.leaving.take()]
            .into_iter()
            .flatten()
        {
            if let Some(voice) = playing.voice {
                audio.stop(voice);
                self.ending.push(voice);
            }
        }
        self.want = None;
        self.false_since = None;
        self.next_check = self.now;
    }

    /// The entry ID of the track playing or fading in, if any.
    pub fn current(&self) -> Option<&str> {
        self.current.as_ref().map(|p| &*p.id)
    }

    /// Advances `elapsed` seconds of real time: evaluates the conditions when due with
    /// `holds`, switches tracks, and moves the fades. `sound` gives a sound asset by logical
    /// path, resident or streamed; a track whose sound it doesn't give plays silence.
    pub fn update(
        &mut self,
        holds: &dyn Fn(&CompiledCondition) -> bool,
        sound: &mut dyn FnMut(&str) -> Option<SoundSource>,
        audio: &mut Audio,
        elapsed: f64,
    ) {
        self.now += elapsed.max(0.0);
        if self.now >= self.next_check {
            while self.next_check <= self.now {
                self.next_check += CHECK_INTERVAL;
            }
            self.evaluate(holds);
        }
        if let Change::To(target) = self.target() {
            self.switch(target, audio);
        }
        self.ending.retain(|&v| audio.is_live(v));
        self.start_waiting(sound, audio);
        self.fade(elapsed as f32, audio);
    }

    fn rank(&self, id: &str) -> Option<usize> {
        self.tracks.iter().position(|t| &*t.id == id)
    }

    fn evaluate(&mut self, holds: &dyn Fn(&CompiledCondition) -> bool) {
        let mut held = self
            .tracks
            .iter()
            .map(|t| t.condition.as_ref().is_none_or(holds));
        let first = held.position(|h| h);
        self.want = first.map(|i| self.tracks[i].id.clone());
        let Some(current) = self.current.as_ref() else {
            self.false_since = None;
            return;
        };
        // Tracks ranked above the first holding one were seen false; one below it is
        // evaluated on its own.
        let current_holds = match (self.rank(&current.id), first) {
            (Some(i), Some(f)) if i == f => true,
            (Some(i), Some(f)) if i > f => self.tracks[i].condition.as_ref().is_none_or(holds),
            _ => false,
        };
        if current_holds {
            self.false_since = None;
        } else {
            self.false_since
                .get_or_insert(self.now - CHECK_INTERVAL / 2.0);
        }
    }

    /// What to play from now on, or [`Change::Keep`].
    fn target(&self) -> Change {
        let Some(current) = self.current.as_ref() else {
            return self
                .want
                .clone()
                .map_or(Change::Keep, |w| Change::To(Some(w)));
        };
        if self.want.as_deref() == Some(&*current.id) {
            return Change::Keep;
        }
        let current_rank = self.rank(&current.id);
        let want_rank = self.want.as_deref().and_then(|w| self.rank(w));
        let above = match (want_rank, current_rank) {
            (Some(w), Some(c)) => w < c,
            (Some(_), None) => true,
            (None, _) => false,
        };
        let linger = current_rank.map_or(0.0, |i| f64::from(self.tracks[i].linger));
        let lingered = self
            .false_since
            .is_some_and(|since| self.now - since + 1e-9 >= linger);
        if above || lingered {
            Change::To(self.want.clone())
        } else {
            Change::Keep
        }
    }

    fn switch(&mut self, target: Option<Arc<str>>, audio: &mut Audio) {
        self.false_since = None;
        let returning = self
            .leaving
            .as_ref()
            .is_some_and(|l| Some(&l.id) == target.as_ref());
        if returning {
            std::mem::swap(&mut self.current, &mut self.leaving);
            return;
        }
        if let Some(old) = self.leaving.take()
            && let Some(voice) = old.voice
        {
            audio.stop(voice);
            self.ending.push(voice);
        }
        self.leaving = self.current.take();
        if let Some(l) = self.leaving.as_mut()
            && l.waiting
        {
            // It never started: nothing to fade out.
            self.leaving = None;
        }
        self.current = target.map(|id| {
            let fade = self.rank(&id).map_or(DEFAULT_FADE, |i| self.tracks[i].fade);
            Playing {
                id,
                voice: None,
                waiting: true,
                level: 0.0,
                fade,
            }
        });
    }

    /// Starts the current track's voice once one of the class's reserved voices is free.
    fn start_waiting(
        &mut self,
        sound: &mut dyn FnMut(&str) -> Option<SoundSource>,
        audio: &mut Audio,
    ) {
        let busy = self.ending.len()
            + self
                .leaving
                .as_ref()
                .and_then(|l| l.voice)
                .map_or(0, |v| usize::from(audio.is_live(v)));
        let Some(current) = self.current.as_mut().filter(|c| c.waiting) else {
            return;
        };
        if busy >= RESERVED_VOICES {
            return;
        }
        current.waiting = false;
        let path = self
            .tracks
            .iter()
            .find(|t| t.id == current.id)
            .map(|t| t.sound.clone());
        current.voice = path.and_then(|p| sound(&p)).map(|s| {
            audio.play(
                s,
                Play {
                    class: self.class,
                    bus: self.bus,
                    volume: 0.0,
                    looping: true,
                    placement: Placement::Flat,
                    ..Play::default()
                },
            )
        });
    }

    fn fade(&mut self, elapsed: f32, audio: &mut Audio) {
        if let Some(c) = self.current.as_mut().filter(|c| !c.waiting) {
            c.advance(elapsed, true);
            if let Some(voice) = c.voice {
                audio.set_volume(voice, c.gain());
            }
        }
        if let Some(l) = self.leaving.as_mut() {
            l.advance(elapsed, false);
            if let Some(voice) = l.voice {
                audio.set_volume(voice, l.gain());
            }
            if l.level <= 0.0 {
                if let Some(voice) = l.voice {
                    audio.stop(voice);
                    self.ending.push(voice);
                }
                self.leaving = None;
            }
        }
    }
}

/// A selector's decision in one update.
enum Change {
    /// Keep the current track, or silence.
    Keep,
    /// Switch to this track, or to silence.
    To(Option<Arc<str>>),
}

/// The reserved real voices of music, and of ambience beds: two each, for a crossfade.
const RESERVED_VOICES: usize = 2;

#[cfg(test)]
mod tests;
