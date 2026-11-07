//! The rumble rules (ENG-PLAT, Input devices): which rumble calls reach SDL. The SDL back
//! end applies the calls; tests read them as the test double's record (ENG-PLAT, Testing).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::device::DeviceId;

/// One call that reaches SDL: strengths 0 to 1 on the low- and high-frequency motors for a
/// duration. A call at strength 0 on both motors stops the pad's rumble.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RumbleCall {
    /// The gamepad.
    pub pad: DeviceId,
    /// The low-frequency motor's strength.
    pub low: f32,
    /// The high-frequency motor's strength.
    pub high: f32,
    /// How long it lasts.
    pub duration: Duration,
}

impl RumbleCall {
    /// Whether the call stops the rumble.
    pub fn is_stop(&self) -> bool {
        self.low == 0.0 && self.high == 0.0
    }

    fn stop(pad: DeviceId) -> Self {
        Self {
            pad,
            low: 0.0,
            high: 0.0,
            duration: Duration::ZERO,
        }
    }
}

/// Decides the rumble calls. A new request replaces the pad's active rumble; rumble stops
/// on focus loss, on disconnect, and when Exit is entered; a request while the window is
/// unfocused or hidden is ignored.
#[derive(Debug, Default)]
pub struct Rumble {
    /// When each pad's active rumble ends.
    active: HashMap<DeviceId, Instant>,
    pending: Vec<RumbleCall>,
}

impl Rumble {
    /// No rumble active.
    pub fn new() -> Self {
        Self::default()
    }

    /// A rumble request; `allowed` is false while the window is unfocused or hidden.
    pub fn request(
        &mut self,
        pad: DeviceId,
        low: f32,
        high: f32,
        duration: Duration,
        allowed: bool,
        now: Instant,
    ) {
        if !allowed {
            return;
        }
        let call = RumbleCall {
            pad,
            low: low.clamp(0.0, 1.0),
            high: high.clamp(0.0, 1.0),
            duration,
        };
        if call.is_stop() {
            self.active.remove(&pad);
            self.pending.push(RumbleCall::stop(pad));
        } else {
            self.active.insert(pad, now + duration);
            self.pending.push(call);
        }
    }

    /// Stops every active rumble: on focus loss, and when Exit is entered.
    pub fn stop_all(&mut self, now: Instant) {
        let mut pads: Vec<DeviceId> = self
            .active
            .drain()
            .filter(|&(_, end)| end > now)
            .map(|(pad, _)| pad)
            .collect();
        pads.sort();
        self.pending.extend(pads.into_iter().map(RumbleCall::stop));
    }

    /// A pad disconnected: its active rumble stops.
    pub fn disconnected(&mut self, pad: DeviceId, now: Instant) {
        if self.active.remove(&pad).is_some_and(|end| end > now) {
            self.pending.push(RumbleCall::stop(pad));
        }
    }

    /// The calls decided since the previous take, in order.
    pub fn take_calls(&mut self) -> Vec<RumbleCall> {
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAD: DeviceId = DeviceId(3);

    // req: ENG-PLAT-011
    #[test]
    fn a_request_reaches_sdl_and_a_second_replaces_it() {
        let mut r = Rumble::new();
        let now = Instant::now();
        r.request(PAD, 1.0, 0.0, Duration::from_millis(500), true, now);
        assert_eq!(
            r.take_calls(),
            [RumbleCall {
                pad: PAD,
                low: 1.0,
                high: 0.0,
                duration: Duration::from_millis(500)
            }]
        );
        r.request(PAD, 0.3, 0.6, Duration::from_secs(1), true, now);
        let calls = r.take_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!((calls[0].low, calls[0].high), (0.3, 0.6));
        r.request(PAD, 0.0, 0.0, Duration::from_secs(1), true, now);
        assert!(r.take_calls()[0].is_stop());
        // Nothing is active any more, so focus loss stops nothing.
        r.stop_all(now);
        assert!(r.take_calls().is_empty());
    }

    // req: ENG-PLAT-050
    #[test]
    fn rumble_stops_on_focus_loss_disconnect_and_exit() {
        let now = Instant::now();
        let ten = Duration::from_secs(10);
        // Focus loss and entering Exit both stop every active rumble.
        for _ in ["focus loss", "exit"] {
            let mut r = Rumble::new();
            r.request(PAD, 1.0, 1.0, ten, true, now);
            r.take_calls();
            r.stop_all(now + Duration::from_secs(1));
            assert_eq!(r.take_calls(), [RumbleCall::stop(PAD)]);
        }
        let mut r = Rumble::new();
        r.request(PAD, 1.0, 1.0, ten, true, now);
        r.take_calls();
        r.disconnected(PAD, now + Duration::from_secs(1));
        assert_eq!(r.take_calls(), [RumbleCall::stop(PAD)]);
        // A request while unfocused records no call.
        r.request(PAD, 1.0, 1.0, ten, false, now);
        assert!(r.take_calls().is_empty());
    }
}
