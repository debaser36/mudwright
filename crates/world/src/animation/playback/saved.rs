//! The animator's saved form (ENG-ANIM, Poses and the tick update): its clip set and, for each
//! layer, the cues it holds with their times and weights, the crossfade they are in, and the
//! layer's requested cues, so a load resumes every layer where it was. The cues are checked
//! against the clip set in the first playback after the load.

use std::sync::Arc;

use mudwright_core::serial::{FieldType, Serial, Value};
use mudwright_core::serial_struct;

use super::{Animator, LayerState, PlayingCue};

serial_struct! {
    /// A cue a layer holds.
    #[derive(Clone, Debug, PartialEq)]
    struct SavedCue {
        cue: String,
        time: f32,
        weight: f32,
        /// The weights its crossfade runs between.
        from: f32,
        to: f32,
        rate: f32,
        requested: bool,
        finished: bool,
    }
}

serial_struct! {
    /// A cue of the layer's request and its weight.
    #[derive(Clone, Debug, PartialEq)]
    struct SavedTarget {
        cue: String,
        weight: f32,
    }
}

serial_struct! {
    /// One layer.
    #[derive(Clone, Debug, PartialEq)]
    struct SavedLayer {
        cues: Vec<SavedCue>,
        target: Vec<SavedTarget>,
        /// The running crossfade's elapsed seconds and length; empty when none runs.
        fade: Vec<f32>,
        phase: f32,
        /// The index of the cue that sends clip events; empty when none does.
        source: Vec<u32>,
    }
}

serial_struct! {
    /// The animator.
    #[derive(Clone, Debug, PartialEq)]
    struct SavedAnimator {
        clip_set: String,
        layers: Vec<SavedLayer>,
    }
}

impl SavedLayer {
    fn of(layer: &LayerState) -> Self {
        Self {
            cues: layer
                .cues
                .iter()
                .map(|c| SavedCue {
                    cue: c.cue.to_string(),
                    time: c.time,
                    weight: c.weight,
                    from: c.from,
                    to: c.to,
                    rate: c.rate,
                    requested: c.requested,
                    finished: c.finished,
                })
                .collect(),
            target: layer
                .target
                .iter()
                .map(|(c, w)| SavedTarget {
                    cue: c.to_string(),
                    weight: *w,
                })
                .collect(),
            fade: layer.fade.map(|(e, l)| vec![e, l]).unwrap_or_default(),
            phase: layer.phase,
            source: layer
                .cues
                .iter()
                .position(|c| Some(c.id) == layer.source)
                .and_then(|i| u32::try_from(i).ok())
                .into_iter()
                .collect(),
        }
    }

    /// The layer, its cues numbered in order.
    fn layer(&self) -> LayerState {
        let cues: Vec<PlayingCue> = self
            .cues
            .iter()
            .zip(0u32..)
            .map(|(c, id)| PlayingCue {
                cue: Arc::from(c.cue.as_str()),
                time: c.time,
                weight: c.weight,
                from: c.from,
                to: c.to,
                rate: c.rate,
                requested: c.requested,
                fresh: false,
                finished: c.finished,
                id,
            })
            .collect();
        let next_id = u32::try_from(cues.len()).unwrap_or(u32::MAX);
        LayerState {
            source: self.source.first().copied().filter(|&i| i < next_id),
            cues,
            target: self
                .target
                .iter()
                .map(|t| (Arc::from(t.cue.as_str()), t.weight))
                .collect(),
            fade: match self.fade[..] {
                [elapsed, length] => Some((elapsed, length)),
                _ => None,
            },
            phase: self.phase,
            next_id,
            pending: None,
        }
    }
}

impl Serial for Animator {
    fn field_type() -> FieldType {
        SavedAnimator::field_type()
    }

    fn to_value(&self) -> Value {
        SavedAnimator {
            clip_set: self.clip_set.to_string(),
            layers: self.layers.iter().map(SavedLayer::of).collect(),
        }
        .to_value()
    }

    fn from_value(value: &Value) -> Option<Self> {
        let saved = SavedAnimator::from_value(value)?;
        let mut out = Animator::new(&saved.clip_set);
        for (state, layer) in out.layers.iter_mut().zip(&saved.layers) {
            *state = layer.layer();
        }
        out.unchecked = true;
        Some(out)
    }

    fn default_value() -> Value {
        Animator::new("").to_value()
    }
}
