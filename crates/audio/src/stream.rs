//! Streamed playback on the main thread (ENG-AUD, Sound asset kind): which detail parts each
//! streamed voice needs, the urgent wish list that loads them, and the decoded blocks held
//! for the mixer.
//!
//! A voice holds the parts from its position to [`READ_AHEAD`] seconds past it, wrapping to
//! the start if it loops. Each part taken from the assets crate becomes a [`Block`] whose
//! PCM is counted against the sound kind's meter, and the assets crate releases its copy, so
//! a streamed sound holds a few seconds of PCM whatever its length (ENG-AUD-035). The mixer
//! gets a clone of each block once the voice is real, and gives it back when the main thread
//! takes it away.

use std::collections::BTreeSet;
use std::sync::Arc;

use mudwright_assets::{AssetId, Assets, Charge, KindId, Priority, WishListId};

use crate::asset::{SOUND_KIND, SoundAsset};
use crate::command::{Command, VoiceHandle};
use crate::sound::{Sound, SoundData};
use crate::voices::{State, Voices};

/// How far past a streamed voice's position its detail parts are held, in seconds: the 2 s
/// read ahead the spec asks for, and room for the lag of the position the mixer reports.
pub(crate) const READ_AHEAD: f64 = 2.5;

/// The most blocks the mixer holds for one voice: a window of [`READ_AHEAD`] spans three
/// parts of about 2 s, and a fourth where a short last part wraps to the start.
pub(crate) const RING: usize = 6;

/// A decoded detail part of a streamed sound: the frames it plays and their PCM. Its charge
/// counts the PCM against the sound kind's meter until the main thread drops the last
/// reference; the mixer hands every block it took back through the status queue.
#[derive(Debug)]
pub(crate) struct Block {
    pub(crate) first: u64,
    pub(crate) frames: u64,
    pub(crate) pcm: Sound,
    _charge: Option<Charge>,
}

impl Block {
    /// Whether it plays `frame`.
    pub(crate) fn contains(&self, frame: u64) -> bool {
        frame >= self.first && frame - self.first < self.frames
    }
}

/// A streamed voice as the main thread knows it.
#[derive(Debug)]
struct Streamed {
    voice: VoiceHandle,
    id: AssetId,
    asset: Arc<SoundAsset>,
    /// The detail parts held, by asset part number, with their blocks.
    held: Vec<(usize, Arc<Block>)>,
    /// The parts of `held` the mixer holds too.
    sent: Vec<usize>,
    /// The frame it ends at, the end of the last good block, once a detail part failed;
    /// and whether the mixer knows.
    end: Option<(u64, bool)>,
}

impl Streamed {
    /// Its length in frames: the asset's, or up to the part that failed.
    fn length(&self) -> u64 {
        self.end
            .map_or(self.asset.frames(), |(end, _)| end.min(self.asset.frames()))
    }

    /// The parts that play from `from` to [`READ_AHEAD`] past it, in playing order.
    fn window(&self, from: u64, looping: bool, out: &mut Vec<usize>) {
        out.clear();
        let length = self.length();
        if length == 0 {
            return;
        }
        let mut at = if looping { from % length } else { from };
        let mut left = (READ_AHEAD * f64::from(self.asset.rate())) as u64;
        while at < length && out.len() < RING {
            let Some(part) = self.asset.part_at(at) else {
                break;
            };
            if out.contains(&part) {
                break;
            }
            out.push(part);
            let p = self.asset.stream_parts()[part - 1];
            let next = p.first + u64::from(p.frames);
            let covered = next - at;
            if covered > left {
                break;
            }
            left -= covered;
            at = next;
            if at >= length && looping {
                at = 0;
            }
        }
    }
}

/// The main thread's streaming: every streamed voice, the wish list of their detail parts,
/// and the parts asked for that haven't arrived.
#[derive(Debug, Default)]
pub(crate) struct Streams {
    voices: Vec<Streamed>,
    list: Option<WishListId>,
    /// Parts wished for and not taken; any that lands unwanted is released.
    asked: BTreeSet<(AssetId, usize)>,
    /// Scratch: one voice's window.
    window: Vec<usize>,
}

impl Streams {
    /// Starts tracking a streamed voice; it isn't ready until the part at its start is held.
    pub(crate) fn add(&mut self, voice: VoiceHandle, id: AssetId, asset: Arc<SoundAsset>) {
        self.voices.push(Streamed {
            voice,
            id,
            asset,
            held: Vec::new(),
            sent: Vec::new(),
            end: None,
        });
    }

    /// Takes the detail parts each live voice needs from the assets crate, asks for the
    /// others on an urgent wish list, and lets go of the parts no voice needs. A voice whose
    /// detail part failed ends where its last good block ends. A waiting voice is ready once
    /// the part it starts in is held.
    pub(crate) fn update(&mut self, voices: &mut Voices, assets: &mut Assets) {
        self.voices.retain(|s| voices.is_live(s.voice));
        let meter = assets.memory(KindId::of(SOUND_KIND)).cloned();
        let mut wishes = Vec::new();
        let mut window = std::mem::take(&mut self.window);
        for i in 0..self.voices.len() {
            let Some(entry) = voices.get_mut(self.voices[i].voice) else {
                continue;
            };
            let s = &self.voices[i];
            let at = (entry.time * f64::from(s.asset.rate())).max(0.0) as u64;
            let looping = entry.play.looping;
            s.window(at, looping, &mut window);
            self.voices[i]
                .held
                .retain(|(part, _)| window.contains(part));
            for &part in &window {
                let id = self.voices[i].id;
                if self.voices[i].held.iter().any(|(p, _)| *p == part) {
                    continue;
                }
                // Another voice of the same sound may hold it already.
                let shared = self.voices.iter().filter(|o| o.id == id).find_map(|o| {
                    o.held
                        .iter()
                        .find(|(p, _)| *p == part)
                        .map(|(_, b)| Arc::clone(b))
                });
                let s = &mut self.voices[i];
                if let Some(block) = shared {
                    s.held.push((part, block));
                    continue;
                }
                let Some(p) = s.asset.stream_parts().get(part - 1).copied() else {
                    continue;
                };
                let first = p.first;
                if let Some(value) = assets.detail(s.id, part) {
                    assets.release_detail(s.id, part);
                    self.asked.remove(&(s.id, part));
                    let Ok(pcm) = value.downcast::<SoundData>() else {
                        s.end = Some((first, false));
                        break;
                    };
                    let block = Block {
                        first,
                        frames: u64::from(p.frames),
                        _charge: meter.as_ref().map(|m| m.charge(pcm.bytes())),
                        pcm,
                    };
                    s.held.push((part, Arc::new(block)));
                } else if assets.detail_failed(s.id, part) {
                    // A streamed sound whose detail part fails stops at the last good block
                    // (ENG-AUD, Hot reload and failures).
                    self.asked.remove(&(s.id, part));
                    if s.end.is_none_or(|(end, _)| first < end) {
                        s.end = Some((first, false));
                    }
                    break;
                } else {
                    if !wishes.contains(&(id, part)) {
                        wishes.push((id, part));
                    }
                    self.asked.insert((id, part));
                }
            }
            let s = &self.voices[i];
            let length = s.length();
            entry.ready = at >= length
                || s.asset
                    .part_at(at)
                    .is_some_and(|start| s.held.iter().any(|(p, _)| *p == start));
        }
        self.window = window;
        self.asked.retain(|&(id, part)| {
            if wishes.contains(&(id, part)) {
                return true;
            }
            if assets.detail(id, part).is_some() {
                assets.release_detail(id, part);
                return false;
            }
            assets.is_loaded(id) && !assets.detail_failed(id, part)
        });
        let list = *self
            .list
            .get_or_insert_with(|| assets.wish_list(Priority::Urgent));
        assets.set_wishes(list, wishes);
    }

    /// Writes what the mixer needs to know of each real voice: the blocks it no longer
    /// needs, the new ones, and where it ends after a failed part.
    pub(crate) fn sync(&mut self, voices: &Voices, out: &mut Vec<Command>) {
        for s in &mut self.voices {
            let real = voices
                .get(s.voice)
                .is_some_and(|e| e.state == State::Real && !e.stopping);
            if !real {
                continue;
            }
            let Streamed {
                voice,
                asset,
                held,
                sent,
                end,
                ..
            } = s;
            sent.retain(|part| {
                let keep = held.iter().any(|(p, _)| p == part);
                if !keep {
                    let first = asset.stream_parts().get(part - 1).map_or(0, |p| p.first);
                    out.push(Command::Unblock(*voice, first));
                }
                keep
            });
            for (part, block) in held.iter() {
                if sent.len() < RING && !sent.contains(part) {
                    sent.push(*part);
                    out.push(Command::Block(*voice, Arc::clone(block)));
                }
            }
            if let Some((frame, false)) = *end {
                out.push(Command::End(*voice, frame));
                *end = Some((frame, true));
            }
        }
    }
}

#[cfg(test)]
mod tests;
