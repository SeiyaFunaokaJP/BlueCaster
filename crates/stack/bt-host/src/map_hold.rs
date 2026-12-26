//! Holding the AFH channel map of a stream that takes most of the radio time
//! ([`MapHold`])

use crate::afh::{count, in_force};

/// Channels a map may lack of those the host left usable and still count as
/// whole for [`MapHold`]
const HOLD_SLACK: usize = 4;

/// Keeps the whole channel map the host left usable while a stream at its
/// full rate runs, by turning the controller's own channel assessment off
/// (HCI Write AFH Channel Assessment Mode). How far that assessment cuts the
/// map down depends on the firmware: a UB500 Plus (RTL8761BU) used 47 of 56
/// channels (median) with TP-Link's 5.4 for it (LMP subversion 0xC761), but
/// the 20 the specification allows at least with the UB600's 6.0 (0x4BE5),
/// within 10 to 45 s of LHDC V5 at 1000 kbps. The host's exclusions stay in
/// force: the controller must honor them with its assessment off too (Core
/// 6.2, Vol 4 Part E 7.3.54 and Vol 2 Part B 8.6.8).
///
/// The order matters. With the assessment off before the link hops over the
/// classification's map, AFH never came on (79 channels, 15 % of the audio
/// lost), so it only goes off on a map that was read back whole, and comes on
/// again before a new classification, on a new link and when the stream ends.
#[derive(Debug, Default)]
pub(crate) struct MapHold {
    /// The controller's assessment is off
    off: bool,
    /// Refused, or the held map went wrong: not tried again on this link
    given_up: bool,
    /// The link's map as last read (None: not read yet, or AFH is off)
    map: Option<[u8; 10]>,
}

impl MapHold {
    /// A new stack: its HCI reset turned the assessment on again
    pub(crate) fn reset(&mut self) {
        *self = MapHold::default();
    }

    pub(crate) fn is_off(&self) -> bool {
        self.off
    }

    /// A map read from the link; None when AFH is off on it
    pub(crate) fn read(&mut self, map: Option<[u8; 10]>) {
        self.map = map;
    }

    /// Whether to turn the assessment on (`Some(true)`) or off
    /// (`Some(false)`) now. `wanted`: a busy stream has the link or is about
    /// to start on it; `requested`: the host classification in force.
    /// Without one there is nothing to hold: the controller's own
    /// assessment is then all that keeps the link off a busy channel.
    /// A map that was cut down before the assessment went off is given back:
    /// frozen, it could neither grow nor move.
    pub(crate) fn step(&mut self, wanted: bool, requested: Option<&[u8; 10]>) -> Option<bool> {
        if !wanted {
            self.given_up = false;
            return self.off.then_some(true);
        }
        let whole = self
            .map
            .zip(requested)
            .is_some_and(|(map, allowed)| in_force(&map, requested) && count(&map) + HOLD_SLACK >= count(allowed));
        if self.off {
            if whole {
                return None;
            }
            self.given_up = true;
            return Some(true);
        }
        (whole && !self.given_up).then_some(false)
    }

    /// Channels of the map last read
    pub(crate) fn channels(&self) -> Option<usize> {
        self.map.as_ref().map(count)
    }

    /// The command went out. A map read before the assessment came on again
    /// says nothing about the next one
    pub(crate) fn sent(&mut self, on: bool) {
        self.off = !on;
        if on {
            self.map = None;
        }
    }

    /// The controller did not take it
    pub(crate) fn refused(&mut self) {
        self.off = false;
        self.given_up = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::afh::{Classification, MIN_CHANNELS, avoid_wifi};

    fn without_11() -> [u8; 10] {
        avoid_wifi(&[11]).map
    }

    fn holding() -> MapHold {
        let mut h = MapHold::default();
        h.read(Some(without_11()));
        assert_eq!(h.step(true, Some(&without_11())), Some(false));
        h.sent(false);
        h
    }

    /// 20 channels of the ones left usable, as the controller cuts it down
    fn cut_down() -> [u8; 10] {
        let mut m = [0; 10];
        m[..2].fill(0xFF);
        m[2] = 0x0F;
        m
    }

    #[test]
    fn holds_only_a_whole_map_read_back() {
        let allowed = without_11();
        let mut h = MapHold::default();
        // Not read yet, then AFH still off
        assert_eq!(h.step(true, Some(&allowed)), None);
        h.read(None);
        assert_eq!(h.step(true, Some(&allowed)), None);
        // AFH on, the exclusions not in it yet
        h.read(Some(Classification::all_usable().map));
        assert_eq!(h.step(true, Some(&allowed)), None);
        // Already cut down by the controller
        assert_eq!(count(&cut_down()), MIN_CHANNELS);
        h.read(Some(cut_down()));
        assert_eq!(h.step(true, Some(&allowed)), None);
        // Whole, but for no busy stream
        h.read(Some(allowed));
        assert_eq!(h.step(false, Some(&allowed)), None);
        // Whole: at once, the stream need not play yet
        assert_eq!(h.step(true, Some(&allowed)), Some(false));
        h.sent(false);
        assert_eq!(h.step(true, Some(&allowed)), None);
    }

    #[test]
    fn nothing_to_hold_without_exclusions() {
        let mut h = MapHold::default();
        h.read(Some(Classification::all_usable().map));
        assert_eq!(h.step(true, None), None);
    }

    #[test]
    fn on_again_when_the_stream_ends() {
        let allowed = without_11();
        let mut h = holding();
        assert_eq!(h.step(false, Some(&allowed)), Some(true));
        h.sent(true);
        assert_eq!(h.step(false, Some(&allowed)), None);
        // The next link's map has to be read first
        assert_eq!(h.step(true, Some(&allowed)), None);
    }

    #[test]
    fn a_held_map_that_goes_wrong_is_given_back_for_good() {
        let allowed = without_11();
        // AFH off, the exclusions gone, or cut down before the assessment
        // went off
        for bad in [None, Some(Classification::all_usable().map), Some(cut_down())] {
            let mut h = holding();
            h.read(bad);
            assert_eq!(h.step(true, Some(&allowed)), Some(true));
            h.sent(true);
            h.read(Some(allowed));
            assert_eq!(h.step(true, Some(&allowed)), None);
            // The next stream may try again
            assert_eq!(h.step(false, Some(&allowed)), None);
            assert_eq!(h.step(true, Some(&allowed)), Some(false));
        }
    }

    #[test]
    fn a_refusal_is_not_repeated() {
        let mut h = holding();
        h.refused();
        assert!(!h.is_off());
        assert_eq!(h.step(true, Some(&without_11())), None);
    }
}
