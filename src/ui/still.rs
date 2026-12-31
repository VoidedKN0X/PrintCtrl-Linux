// SPDX-License-Identifier: GPL-3.0-only
//! A jump in a film whose picture never comes (the same file in every app that plays films on the phone's video chip).
//!
//! Seen on the Fairphone 6 (iris) with GStreamer 1.28.9: the decoder takes the jump, gives no error, and the player is
//! "on its way" for good. hand.rs doesn't notice: no call hangs. The films this was seen with don't get to the chip any
//! more (hwseek.rs); this is for the ones nobody has met yet.
//!
//! Use: [Still::jump] at every jump, and [Still::never] from the timer that shows the place anyway.

use std::cell::Cell;
use std::time::{Duration, SystemTime};

use gst::prelude::*;

/// For how long a picture may take after a jump in a film that is on the phone. (4.7 s were measured in a 4K film with
/// few whole pictures, where nothing was wrong: twice that.)
const WAIT: Duration = Duration::from_secs(10);
/// A timer that comes this late: the phone was asleep.
const SLEPT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
struct Wait {
    /// Where it was sent, in ms.
    to: u64,
    waited: Duration,
    last: Option<SystemTime>,
    /// How many times in a row the player was through with it. (The first time it may not have been told yet.)
    there: u8,
}

#[derive(Default)]
pub struct Still(Cell<Option<Wait>>);

impl Still {
    /// It's sent to [ms].
    pub fn jump(&self, ms: u64) {
        self.0.set(Some(Wait { to: ms, waited: Duration::ZERO, last: None, there: 0 }));
    }

    /// Nothing is waited for any more: it's opened anew.
    #[allow(dead_code)]
    pub fn none(&self) {
        self.0.set(None);
    }

    /// Where it was sent when no picture came from there in all this time. [front]: the window is in front; only then
    /// the time counts, and it begins anew after that and after the phone was asleep. Said once for a jump.
    pub fn never(&self, pb: &gst::Element, front: bool) -> Option<u64> {
        self.0.get()?;
        let busy = matches!(pb.state(gst::ClockTime::ZERO).0, Ok(gst::StateChangeSuccess::Async));
        let to = self.look(busy, front, SystemTime::now())?;
        in_hardware(pb).then_some(to)
    }

    fn look(&self, busy: bool, front: bool, now: SystemTime) -> Option<u64> {
        let mut w = self.0.get()?;
        w.there = if busy { 0 } else { w.there + 1 };
        if w.there >= 3 {
            self.0.set(None);
            return None;
        }
        w.waited = match w.last.map(|l| now.duration_since(l)) {
            Some(Ok(d)) if front && d < SLEPT => w.waited + d,
            _ => Duration::ZERO,
        };
        w.last = Some(now);
        let never = busy && w.waited >= WAIT;
        self.0.set((!never).then_some(w));
        never.then_some(w.to)
    }
}

/// Whether the phone's video chip decodes in `el`.
fn in_hardware(el: &gst::Element) -> bool {
    let Some(bin) = el.downcast_ref::<gst::Bin>() else { return false };
    bin.iterate_recurse().into_iter().filter_map(Result::ok).any(|e| {
        e.factory().is_some_and(|f| f.name().starts_with("v4l2") && f.has_type(gst::ElementFactoryType::DECODER))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Looks every 200 ms for [secs]: when it says so, in ms, and where the film was sent.
    fn looks(s: &Still, from: u64, secs: u64, busy: impl Fn(u64) -> bool, front: impl Fn(u64) -> bool) -> Option<(u64, u64)> {
        (from * 5..(from + secs) * 5).map(|n| n * 200).find_map(|ms| Some((ms, s.look(busy(ms), front(ms), SystemTime::UNIX_EPOCH + Duration::from_millis(ms))?)))
    }

    #[test]
    fn a_picture_that_never_comes_is_told_once() {
        let s = Still::default();
        s.jump(36_000);
        assert_eq!(looks(&s, 0, 60, |_| true, |_| true), Some((10_000, 36_000)));
        assert_eq!(looks(&s, 11, 60, |_| true, |_| true), None);
        // (Also when the player is only told a moment later.)
        s.jump(5000);
        assert_eq!(looks(&s, 100, 60, |ms| ms > 100_200, |_| true), Some((110_000, 5000)));
    }

    #[test]
    fn a_picture_that_comes_late_is_fine() {
        let s = Still::default();
        s.jump(36_000);
        assert_eq!(looks(&s, 0, 60, |ms| ms < 5000, |_| true), None);
        assert!(s.0.get().is_none(), "nothing is waited for any more");
        // On its way again without a jump: it opens, or waits for a server.
        assert_eq!(looks(&s, 60, 60, |_| true, |_| true), None);
    }

    #[test]
    fn every_jump_begins_anew() {
        let s = Still::default();
        s.jump(1000);
        assert_eq!(looks(&s, 0, 9, |_| true, |_| true), None);
        s.jump(2000);
        assert_eq!(looks(&s, 9, 60, |_| true, |_| true), Some((19_000, 2000)));
    }

    #[test]
    fn the_time_only_counts_in_front_and_awake() {
        let s = Still::default();
        s.jump(1000);
        assert_eq!(looks(&s, 0, 60, |_| true, |ms| !(8000..20_000).contains(&ms)), Some((29_800, 1000)));
        s.jump(1000);
        assert_eq!(looks(&s, 100, 9, |_| true, |_| true), None);
        // Nine seconds, an hour of sleep, and it takes ten again.
        assert_eq!(looks(&s, 3700, 60, |_| true, |_| true), Some((3_710_000, 1000)));
        // The clock was set back.
        s.jump(1000);
        assert_eq!(looks(&s, 100, 9, |_| true, |_| true), None);
        assert_eq!(looks(&s, 50, 60, |_| true, |_| true), Some((60_000, 1000)));
    }

    /// A film whose decoder holds everything back after a jump: the player says it's on its way for as long as that takes.
    #[test]
    fn the_player_says_it_is_on_its_way() {
        gst::init().unwrap();
        let p = gst::parse::launch("videotestsrc ! identity name=dec ! fakesink sync=true").unwrap();
        p.set_state(gst::State::Paused).unwrap();
        assert!(p.state(gst::ClockTime::from_seconds(20)).0.is_ok());
        let on_its_way = || matches!(p.state(gst::ClockTime::ZERO).0, Ok(gst::StateChangeSuccess::Async));
        assert!(!on_its_way(), "paused without a jump");
        let dec = p.downcast_ref::<gst::Bin>().unwrap().by_name("dec").unwrap().static_pad("src").unwrap();
        let hold = dec.add_probe(gst::PadProbeType::BUFFER, |_, _| gst::PadProbeReturn::Drop).unwrap();
        p.seek_simple(gst::SeekFlags::FLUSH, gst::ClockTime::from_seconds(3)).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(on_its_way());
        // (Not on the chip: never told, however long it takes.)
        let s = Still::default();
        s.jump(3000);
        s.0.set(s.0.get().map(|w| Wait { waited: WAIT, last: Some(SystemTime::now()), ..w }));
        assert_eq!(s.never(&p, true), None);
        dec.remove_probe(hold);
        assert!(p.state(gst::ClockTime::from_seconds(20)).0.is_ok() && !on_its_way());
        p.set_state(gst::State::Null).unwrap();
    }
}
