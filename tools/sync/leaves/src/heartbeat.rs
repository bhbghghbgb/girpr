//! When a long loop should emit its next progress event.
//!
//! The walk, phase A and phase C each count their own work and each render
//! their own event; the one thing they share is the question "is it time yet?".
//! That question has two clocks: the loop's count and the time since the last
//! event. This leaf owns the second clock and its reset, and asks an injected
//! predicate the question. It owns no message, no field and no log level: the
//! caller that knows what its event says also decides when to write it.

use std::time::{Duration, Instant};

/// The shared clock and reset behind a loop's progress events.
///
/// The trigger is a parameter rather than a rule because the three callers
/// deliberately disagree: the walk counts entries on a fixed period, phase A
/// counts settled files or a five-second gap, and phase C adds a final-count
/// trigger so the last file is reported too. What is identical is the clock
/// they read and the way it rearms after an event; that is what lives here, so
/// the three loops cannot drift on either.
pub struct Heartbeat<F> {
    start: Instant,
    last: Instant,
    trigger: F,
    /// Where "now" comes from. Real time in production; a fake clock in
    /// this crate's tests, so the time-budget verdicts are state assertions
    /// about the gaps the trigger was handed, never wall-clock races
    /// against a scheduler pause.
    clock: fn() -> Instant,
}

impl<F> Heartbeat<F>
where
    F: FnMut(usize, Duration) -> bool,
{
    /// Start a progress clock with the caller's trigger predicate.
    ///
    /// Both clocks start here, at construction, which is where the loop that
    /// owns this heartbeat starts its own work.
    pub fn new(trigger: F) -> Self {
        Self::with_clock(trigger, Instant::now)
    }

    /// [`Heartbeat::new`] with an injected clock. Test-only: the fake clock
    /// lets a test advance "now" by hand, so a budget assertion cannot flake
    /// on a >budget scheduling pause between two ticks.
    #[cfg(test)]
    pub(crate) fn new_with_clock(trigger: F, clock: fn() -> Instant) -> Self {
        Self::with_clock(trigger, clock)
    }

    fn with_clock(trigger: F, clock: fn() -> Instant) -> Self {
        let now = clock();
        Self {
            start: now,
            last: now,
            trigger,
            clock,
        }
    }

    /// Ask the trigger whether `count` warrants a progress event.
    ///
    /// The duration handed to the trigger is the time since the previous
    /// *tick*, not since construction, so a time-budget trigger measures the
    /// gap between events. A tick rearms that clock before returning, so the
    /// next check sees a fresh gap.
    ///
    /// `Some` is the seconds since construction, for the event's `elapsed_s`
    /// field; `None` says this iteration emits nothing. The caller renders the
    /// event — with its own name, fields and level — only on `Some`.
    pub fn tick(&mut self, count: usize) -> Option<f64> {
        let now = (self.clock)();
        let since_last = now.duration_since(self.last);
        if (self.trigger)(count, since_last) {
            self.last = now;
            Some(now.duration_since(self.start).as_secs_f64())
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// The predicate is the whole cadence: a count-only trigger fires at
    /// exactly its multiples and nowhere else.
    #[test]
    fn the_injected_trigger_picks_the_ticks() {
        let mut hb = Heartbeat::new(|count, _| count % 3 == 0);
        let mut fired = Vec::new();
        for count in 1..=7 {
            if hb.tick(count).is_some() {
                fired.push(count);
            }
        }
        assert_eq!(fired, vec![3, 6]);
    }

    /// A final-count trigger is independent of the modulo: it fires at the
    /// target even when the target is not a multiple, and only once there.
    #[test]
    fn a_final_count_trigger_fires_at_the_target() {
        let mut hb = Heartbeat::new(|count, _| count.is_multiple_of(2) || count == 3);
        let mut fired = Vec::new();
        for count in 1..=5 {
            if hb.tick(count).is_some() {
                fired.push(count);
            }
        }
        assert_eq!(fired, vec![2, 3, 4]);
    }

    // The fake clock for the time-budget tests: "now" is a base instant
    // plus an offset the test advances by hand. Thread-local so parallel
    // test threads never share an offset, and reset by `fake_clock_at_zero`
    // at the start of every test that uses it.
    std::thread_local! {
        static FAKE_BASE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
        static FAKE_OFFSET: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
    }

    fn fake_now() -> Instant {
        let base = FAKE_BASE.with(|b| b.get()).expect("the fake clock was set");
        base + FAKE_OFFSET.with(|o| o.get())
    }

    /// Start the fake clock at zero on this thread.
    fn fake_clock_at_zero() {
        FAKE_BASE.with(|b| b.set(Some(Instant::now())));
        FAKE_OFFSET.with(|o| o.set(Duration::ZERO));
    }

    /// Advance the fake clock by `by`.
    fn advance_fake(by: Duration) {
        FAKE_OFFSET.with(|o| o.set(o.get() + by));
    }

    /// The duration the trigger sees is the gap since the last tick, and a
    /// tick rearms it: a budget that just fired does not fire again on the
    /// very next iteration because of the gap that preceded it.
    ///
    /// The gaps are advanced by hand on a fake clock, so the verdicts are
    /// exact: with a real clock this test raced a scheduler pause — a
    /// pause past 30 ms between the first two ticks fired the budget early
    /// and failed a correct heartbeat.
    #[test]
    fn a_time_budget_measures_since_the_last_tick_and_rearms() {
        fake_clock_at_zero();
        let gaps = RefCell::new(Vec::new());
        let mut hb = Heartbeat::new_with_clock(
            |count, since_last| {
                gaps.borrow_mut().push(since_last);
                count == 1 || since_last >= Duration::from_millis(30)
            },
            fake_now,
        );
        assert!(hb.tick(1).is_some(), "the count trigger fires");
        assert!(
            hb.tick(2).is_none(),
            "no budget has elapsed since that tick"
        );
        advance_fake(Duration::from_millis(40));
        assert!(hb.tick(3).is_some(), "the budget fires after the gap");
        assert!(hb.tick(4).is_none(), "the budget rearmed on the last tick");
        let gaps = gaps.borrow();
        assert_eq!(gaps[1], Duration::ZERO, "gap at tick 2: {:?}", gaps[1]);
        assert_eq!(
            gaps[2],
            Duration::from_millis(40),
            "the second gap is measured from the reset: {:?} vs {:?}",
            gaps[1],
            gaps[2]
        );
    }

    /// The value returned with a tick is elapsed since construction, not since
    /// the last tick, so an event's `elapsed_s` means the same thing whichever
    /// trigger fired it.
    #[test]
    fn a_tick_reports_elapsed_since_construction() {
        fake_clock_at_zero();
        let mut hb = Heartbeat::new_with_clock(|count, _| count == 1 || count == 2, fake_now);
        advance_fake(Duration::from_millis(20));
        let first = hb.tick(1).expect("the count trigger fires");
        let second = hb.tick(2).expect("the count trigger fires again");
        assert_eq!(first, 0.02, "elapsed is measured from construction");
        assert!(second >= first, "elapsed grows rather than restarting");
    }
}
