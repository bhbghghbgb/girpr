//! The mechanical parts of a retry loop: how to compute the next delay, how to
//! wait for it, and how to cap the total wait across a family of nested loops.
//!
//! Everything that makes a retry loop *someone's own* stays with the caller:
//! which answers are transient, which are final, what work is carried between
//! attempts, and what side effects (a request log, a retained error body) an
//! attempt leaves behind. This crate owns only the part that is the same in
//! every loop.
//!
//! [`Schedule`] builds a delay sequence from four numbers the caller chooses:
//! a base delay, a multiplier, a jitter factor and a cap. Jitter is a parameter
//! and not a policy on purpose. One tool wanting RNG de-synchronisation passes
//! `0.5`; a tool that needs byte-stable artifacts passes `0.0`. [`Sleep`] is the
//! hook the caller injects to wait out a delay: [`RealSleep`] waits (yielding
//! the runtime), while [`ZeroSleep`] and [`RecordingSleep`] keep zero-wait tests
//! honest.
//!
//! [`Driver`] is the policy-free attempt loop over one delay sequence and one
//! injected sleeper: an attempt budget, the first/last-attempt wait rule, an
//! immediate stop on a fatal answer and retention of the last error. Which
//! answers are transient and how errors are worded stay with each caller.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod driver;

pub use driver::{Driver, Failure, Step};

/// Whether an HTTP status is worth another attempt.
///
/// Retried: `408` (request timeout), `429` (too many requests) and any `5xx`
/// (`500..=599`) — a server that is overloaded or briefly broken may answer
/// again on a second try. Everything else is final: a `4xx` means the caller
/// asked for something a retry cannot conjure, and success never reaches this
/// predicate.
///
/// The parameter is a plain `u16` on purpose: callers pass the raw status they
/// received, and the rule is decided here with an exact `500..=599` range rather
/// than a "server error" helper whose acceptance of values outside that range
/// differs between HTTP libraries. Both tools call this one spelling, so their
/// published retry counts cannot drift apart.
pub fn should_retry_status(status: u16) -> bool {
    matches!(status, 408 | 429) || (500..=599).contains(&status)
}

/// The largest `Retry-After` delta a caller may honour.
///
/// Equal to girpr's production backoff ceiling. A server cannot make a run
/// sleep longer by asking for more than the local policy would ever spend; a
/// larger value is treated as unparseable and the local schedule decides.
pub const RETRY_AFTER_MAX: Duration = Duration::from_secs(30);

/// Read a bounded `Retry-After` delta-seconds header.
///
/// `None` means the header is absent, unparseable, or larger than `max`, and
/// the caller must use its normal backoff. A value in range is returned
/// verbatim, so the next wait is exactly what the server asked for: no retry
/// before the stated delay and no overlong sleep after it. The HTTP-date
/// spelling is deliberately not parsed — treating it as unparseable falls back
/// to the local policy rather than guessing a clock the caller does not own.
///
/// The comparison is between whole durations, not whole seconds: a
/// sub-second `max` therefore honours only `"0"`, the one delta-seconds value
/// that fits inside it, and a fractional `max` such as 1.5 s honours `"1"`
/// but not `"2"`.
pub fn retry_after_delay(header: Option<&str>, max: Duration) -> Option<Duration> {
    let raw = header?.trim();
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let delay = Duration::from_secs(raw.parse().ok()?);
    (delay <= max).then_some(delay)
}

/// A caller-parameterised schedule for the waits between attempts.
///
/// A fresh [`DelaySequence`] is built per loop: a delay sequence is stateful,
/// and loops can run concurrently, so the schedule itself holds no delay state.
#[derive(Clone, Debug)]
pub struct Schedule {
    base_delay: Duration,
    factor: f64,
    jitter: f64,
    cap: Duration,
    kind: ScheduleKind,
}

/// Which delay sequence a [`Schedule`] builds.
#[derive(Clone, Debug)]
enum ScheduleKind {
    /// The exponential sequence.
    Exponential,
    /// Never waits: every delay is exactly zero.
    Zero,
    /// Already ended: every delay query answers `None`.
    Ended,
}

/// The multiplier an exponential schedule actually uses.
///
/// A finite factor of at least `1.0` passes through. Anything else — NaN, an
/// infinity, or a value below `1.0` that would shrink the delays toward a
/// zero-wait hot loop (or, for a negative factor, jump about unpredictably) —
/// is treated as `1.0`: a constant delay at the base, still clamped at the
/// cap. The constructor is infallible, so nonsense degrades to that safest
/// reading rather than being fed to the delay sequence unexamined.
fn sane_factor(factor: f64) -> f64 {
    if factor.is_finite() && factor >= 1.0 {
        factor
    } else {
        1.0
    }
}

/// The jitter an exponential schedule actually uses: `0.0` for NaN, otherwise
/// clamped into `0.0..=1.0`.
///
/// The documented spellings are `0.0` (exact) and fractions up to `1.0`
/// (±100 %); a larger magnitude would spread a delay below zero or past the
/// cap, and a negative one has no meaning in that contract, so both clamp to
/// the nearest honest end of the range.
fn sane_jitter(jitter: f64) -> f64 {
    if jitter.is_nan() {
        0.0
    } else {
        jitter.clamp(0.0, 1.0)
    }
}

impl Schedule {
    /// An exponential schedule: `base_delay`, multiplied by `factor` each time,
    /// spread by `jitter`, and clamped at `cap`.
    ///
    /// `jitter` is the caller's decision, not a fixed policy here. `0.0` keeps
    /// every delay exact (needed where artifacts must be byte-stable); `0.5`
    /// spreads each delay by ±50 % so loops that start together de-synchronise
    /// through random wait times.
    ///
    /// Nonsense numbers are normalised rather than passed on: a factor that
    /// is not finite or is below `1.0` behaves as `1.0`, and jitter is clamped
    /// into `0.0..=1.0` with NaN counting as `0.0` (see `sane_factor` /
    /// `sane_jitter`). Sane inputs are used exactly as given.
    pub fn exponential(base_delay: Duration, factor: f64, jitter: f64, cap: Duration) -> Self {
        Self {
            base_delay,
            factor: sane_factor(factor),
            jitter: sane_jitter(jitter),
            cap,
            kind: ScheduleKind::Exponential,
        }
    }

    /// A schedule that never waits, for tests that count attempts rather than
    /// spend delays.
    pub fn zero() -> Self {
        Self {
            base_delay: Duration::ZERO,
            factor: 1.0,
            jitter: 0.0,
            cap: Duration::ZERO,
            kind: ScheduleKind::Zero,
        }
    }

    /// A schedule that has already ended: every delay query answers `None`.
    ///
    /// The ended answer is part of the delay contract ([`DelaySequence::next_delay`]),
    /// so it is constructible here rather than only reachable inside the
    /// sequence arithmetic. A driver confronted with it stops retrying instead
    /// of spinning on immediate retries.
    pub fn ended() -> Self {
        Self {
            base_delay: Duration::ZERO,
            factor: 1.0,
            jitter: 0.0,
            cap: Duration::ZERO,
            kind: ScheduleKind::Ended,
        }
    }

    /// The stateful delay sequence for one retry loop.
    pub fn build(&self) -> DelaySequence {
        // The caller bounds attempts, so no sequence carries a wall-clock
        // cutoff: one would add a second bound and a source of
        // nondeterminism for an injected sleeper that need not advance real
        // time at all. An exponential sequence therefore never ends.
        match self.kind {
            ScheduleKind::Zero => DelaySequence(Sequence::Zero),
            ScheduleKind::Ended => DelaySequence(Sequence::Ended),
            ScheduleKind::Exponential => DelaySequence(Sequence::Exponential(ExponentialDelay {
                current: self.base_delay,
                multiplier: self.factor,
                jitter: self.jitter,
                cap: self.cap,
                // A zero-width jitter never draws, so only a jittered
                // sequence needs a seed.
                rng_state: if self.jitter == 0.0 { 0 } else { fresh_seed() },
            })),
        }
    }
}

/// The stateful view of a [`Schedule`] inside one retry loop.
///
/// Callers get the next delay through [`DelaySequence::next_delay`] and need no
/// knowledge of how the sequence advances its current interval or spreads it
/// by jitter, so that arithmetic stays in this leaf.
pub struct DelaySequence(Sequence);

/// Which delay sequence a [`DelaySequence`] is.
enum Sequence {
    /// Never waits: every delay is exactly zero.
    Zero,
    /// Already ended: every delay query answers `None`.
    Ended,
    /// The exponential sequence.
    Exponential(ExponentialDelay),
}

/// One exponential sequence: the current interval, how it grows, how far
/// jitter spreads it, and the state of the small generator that draws the
/// jitter.
struct ExponentialDelay {
    /// The interval the next delay is spread from. Advances (before jitter)
    /// to the next interval after every delay, clamped at `cap`.
    current: Duration,
    multiplier: f64,
    jitter: f64,
    cap: Duration,
    /// Counter-generator state; see [`ExponentialDelay::random_unit`].
    rng_state: u64,
}

impl ExponentialDelay {
    fn next_delay(&mut self) -> Duration {
        // Jitter spreads the *current* interval; the interval then advances
        // from that same un-jittered value, so a lucky or unlucky draw never
        // shifts the steps that follow. A zero jitter is exact and draws
        // nothing: the spread would be zero-width either way.
        let delay = if self.jitter == 0.0 {
            self.current
        } else {
            jittered_interval(self.current, self.jitter, self.random_unit())
        };
        self.current = advanced_interval(self.current, self.multiplier, self.cap);
        delay
    }

    /// The next uniform draw in `[0.0, 1.0)`, from a counter generator
    /// seeded once per sequence (see [`fresh_seed`]): the state advances by
    /// the golden-gamma constant and passes through [`mix64`], a bijection,
    /// so the sequence runs the full `2^64` period without repeating a draw.
    /// Jitter only has to de-synchronise loops that start together, so a
    /// fast non-cryptographic generator is enough; the 53-bit conversion
    /// matches the granularity a `f64` draw usually carries.
    fn random_unit(&mut self) -> f64 {
        self.rng_state = self.rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        (mix64(self.rng_state) >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }
}

/// Spread `current` by ±`jitter`: a uniform draw lands in
/// `[current * (1 - jitter), current * (1 + jitter)]`, computed in
/// nanoseconds — the endpoints included by way of the `+ 1.0`, then
/// truncated to whole nanoseconds. The cap bounds `current`, never this
/// spread result, so a jittered delay may exceed the cap by up to the
/// jitter factor.
fn jittered_interval(current: Duration, jitter: f64, random: f64) -> Duration {
    let current_nanos = duration_to_nanos(current);
    let delta = jitter * current_nanos;
    let min_interval = current_nanos - delta;
    let diff = 2.0 * delta;
    nanos_to_duration(min_interval + random * (diff + 1.0))
}

/// The interval after `current`: `current * multiplier`, or `cap` once the
/// next step would reach or pass it. Comparing against `cap / multiplier`
/// keeps the choice overflow-safe: a current interval already at that
/// threshold lands exactly on the cap instead of multiplying past it.
fn advanced_interval(current: Duration, multiplier: f64, cap: Duration) -> Duration {
    if duration_to_nanos(current) >= duration_to_nanos(cap) / multiplier {
        cap
    } else {
        nanos_to_duration(duration_to_nanos(current) * multiplier)
    }
}

fn duration_to_nanos(d: Duration) -> f64 {
    d.as_secs() as f64 * 1_000_000_000.0 + f64::from(d.subsec_nanos())
}

fn nanos_to_duration(nanos: f64) -> Duration {
    let secs = nanos / 1_000_000_000.0;
    let nanos = nanos as u64 % 1_000_000_000;
    Duration::new(secs as u64, nanos as u32)
}

/// The Murmur3 `fmix64` finaliser: a strong avalanche for one `u64`, used
/// both to seed the generator and to stir each step of it.
fn mix64(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    x = x.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    x ^= x >> 33;
    x
}

/// A seed for one jittered sequence, mixed from the current time, this
/// process, and a process-wide counter. The counter is what separates
/// sequences built back to back at the same instant: after mixing, nearby
/// counter values produce unrelated generators, so loops that start together
/// still draw unrelated jitter instead of moving in lockstep.
fn fresh_seed() -> u64 {
    static NEXT_SEED: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT_SEED.fetch_add(1, Ordering::Relaxed);
    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| (d.as_nanos() as u64) ^ ((d.as_nanos() >> 64) as u64));
    mix64(
        now_nanos
            ^ u64::from(std::process::id()).rotate_left(32)
            ^ mix64(sequence.wrapping_add(0x9E37_79B9_7F4A_7C15)),
    )
}

impl DelaySequence {
    /// The delay before the next attempt. `None` means the schedule has ended.
    ///
    /// Schedules built from [`Schedule::exponential`] / [`Schedule::zero`]
    /// never end (no finite elapsed-time cap is set), so a loop gets a delay
    /// before every further attempt; a [`Schedule::ended`] sequence always
    /// answers `None`. A loop that sees `None` should stop retrying and keep
    /// its last error — the shared driver does exactly that — rather than
    /// treating the ended schedule as a zero wait and spinning.
    pub fn next_delay(&mut self) -> Option<Duration> {
        match &mut self.0 {
            Sequence::Zero => Some(Duration::ZERO),
            Sequence::Ended => None,
            Sequence::Exponential(state) => Some(state.next_delay()),
        }
    }
}

/// The future [`Sleep::sleep`] hands back, boxed because this trait is a trait
/// object (an `async fn` in the trait is not dyn-compatible).
pub type SleepFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Something a retry loop can wait on, so tests can count delays instead of
/// spending them.
///
/// Async on purpose: a blocking `std::thread::sleep` would hold a runtime worker
/// for the whole backoff, so requests that are in flight could not progress
/// while one loop waited. [`RealSleep`] yields instead. The boxed return keeps
/// the trait usable as `dyn Sleep`, which is how callers inject a driver without
/// parameterising their own types over it.
pub trait Sleep: Send + Sync + fmt::Debug {
    /// Wait for `d`.
    fn sleep(&self, d: Duration) -> SleepFuture<'_>;
}

/// Real wall-clock waiting, without taking the worker with it.
#[derive(Debug, Default)]
pub struct RealSleep;

impl Sleep for RealSleep {
    fn sleep(&self, d: Duration) -> SleepFuture<'_> {
        Box::pin(async move {
            if !d.is_zero() {
                tokio::time::sleep(d).await;
            }
        })
    }
}

/// A sleeper that never waits.
///
/// Test-only: a caller selects it when a spawned process or an in-process test
/// must exercise a real retry without paying a production backoff. Unlike
/// [`RecordingSleep`] it records nothing, so a child process need not hand a
/// delay log back to its parent.
#[derive(Debug, Default)]
pub struct ZeroSleep;

impl Sleep for ZeroSleep {
    fn sleep(&self, _d: Duration) -> SleepFuture<'_> {
        Box::pin(async move {})
    }
}

/// Records what it was asked to wait for and returns immediately.
#[derive(Debug, Default)]
pub struct RecordingSleep(Mutex<Vec<Duration>>);

impl RecordingSleep {
    /// Every delay requested so far.
    pub fn delays(&self) -> Vec<Duration> {
        self.lock().clone()
    }

    /// Recover from poisoning: a recorded delay is evidence about a retry
    /// schedule, and losing it to an unrelated panic is worse than reading a
    /// vector that was fully written before the panic.
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Duration>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Sleep for RecordingSleep {
    fn sleep(&self, d: Duration) -> SleepFuture<'_> {
        Box::pin(async move {
            // The boxed body runs on first poll rather than at call time.
            // Every caller awaits the sleep before reading `delays()`, so the
            // recorded sequence is unchanged.
            self.lock().push(d);
        })
    }
}

/// A cap on the *total* time a family of retry loops may spend sleeping.
///
/// Nested retries multiply their waits: an outer loop's attempt can contain an
/// inner loop with a full schedule of its own. One budget handed to every loop
/// in that tree bounds the sum of their waits regardless of how deeply the
/// loops nest. It is claimed atomically, so concurrent loops cannot each spend
/// the whole amount. Clones share the remaining time.
#[derive(Clone, Debug)]
pub struct SleepBudget {
    remaining_ns: Arc<AtomicU64>,
}

impl SleepBudget {
    /// A budget of `total` sleeping time.
    pub fn new(total: Duration) -> Self {
        Self {
            remaining_ns: Arc::new(AtomicU64::new(as_nanos(total))),
        }
    }

    /// Claim up to `requested`, returning what is actually left to spend.
    ///
    /// A claim never waits and never exceeds the request: a loop that asked for
    /// a long backoff simply gets a shorter one once the budget is nearly
    /// spent. No further sleep is granted after it reaches zero.
    fn take(&self, requested: Duration) -> Duration {
        let want = as_nanos(requested);
        let mut left = self.remaining_ns.load(Ordering::Relaxed);
        loop {
            let grant = left.min(want);
            match self.remaining_ns.compare_exchange_weak(
                left,
                left - grant,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Duration::from_nanos(grant),
                Err(actual) => left = actual,
            }
        }
    }
}

fn as_nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// A [`Sleep`] that grants at most the remainder of a shared [`SleepBudget`].
///
/// The inner sleeper is unchanged: a budgeted `RealSleep` still yields the
/// worker, and a budgeted `RecordingSleep` still records the granted delays
/// without waiting. `None` means unbounded, the default for loops that are not
/// part of a nested retry tree.
#[derive(Debug)]
pub struct BudgetedSleep {
    inner: Arc<dyn Sleep>,
    budget: Option<SleepBudget>,
}

impl BudgetedSleep {
    /// Wrap `inner`, optionally capping every wait against `budget`.
    pub fn new(inner: Arc<dyn Sleep>, budget: Option<SleepBudget>) -> Self {
        Self { inner, budget }
    }

    /// The same inner sleeper with a fresh budget. The budget is *not* shared
    /// with the original: a new logical operation starts with a full allowance.
    pub fn with_budget(&self, budget: SleepBudget) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            budget: Some(budget),
        }
    }
}

impl Sleep for BudgetedSleep {
    fn sleep(&self, d: Duration) -> SleepFuture<'_> {
        Box::pin(async move {
            let granted = self.budget.as_ref().map_or(d, |b| b.take(d));
            self.inner.sleep(granted).await;
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One folded test for all `Retry-After` shapes: bounded values are honoured
    /// verbatim (so a 429 is never retried early), while absent, malformed and
    /// excessive values fall back to the caller's schedule.
    #[test]
    fn retry_after_contracts() {
        let max = RETRY_AFTER_MAX;
        for (raw, expected) in [
            ("0", Duration::ZERO),
            ("1", Duration::from_secs(1)),
            ("5", Duration::from_secs(5)),
            (" 12 ", Duration::from_secs(12)),
            ("30", max),
        ] {
            assert_eq!(
                retry_after_delay(Some(raw), max),
                Some(expected),
                "a bounded delta-seconds value is honoured verbatim: {raw:?}"
            );
        }
        for raw in [
            "",
            " ",
            "abc",
            "-1",
            "+5",
            "1.5",
            "5s",
            "Wed, 21 Oct 2015 07:28:00 GMT",
            "18446744073709551616",
        ] {
            assert_eq!(
                retry_after_delay(Some(raw), max),
                None,
                "an unparseable value falls back to the schedule: {raw:?}"
            );
        }
        for raw in ["31", "120", "18446744073709551615"] {
            assert_eq!(
                retry_after_delay(Some(raw), max),
                None,
                "an excessive value is clamped to the policy, never slept on: {raw:?}"
            );
        }
        assert_eq!(retry_after_delay(None, max), None, "no header uses backoff");
        // The ceiling is a parameter: a caller with a smaller allowance gets a
        // smaller usable window, and the boundary is inclusive at its own cap.
        let tiny = Duration::from_secs(2);
        assert_eq!(retry_after_delay(Some("2"), tiny), Some(tiny));
        assert_eq!(retry_after_delay(Some("3"), tiny), None);
        // The comparison is between durations, not whole seconds: inside a
        // sub-second allowance only "0" fits, and a fractional allowance
        // honours the whole seconds that fit inside it.
        let sub_second = Duration::from_millis(500);
        assert_eq!(
            retry_after_delay(Some("0"), sub_second),
            Some(Duration::ZERO)
        );
        assert_eq!(retry_after_delay(Some("1"), sub_second), None);
        let fractional = Duration::from_millis(1500);
        assert_eq!(
            retry_after_delay(Some("1"), fractional),
            Some(Duration::from_secs(1))
        );
        assert_eq!(retry_after_delay(Some("2"), fractional), None);
    }

    /// The retryable-status rule at its boundaries: `408`/`429` and the whole
    /// `5xx` band retry; `407`, the rest of `4xx`, `600` and values outside the
    /// HTTP range do not.
    #[test]
    fn should_retry_status_pins_the_boundaries() {
        for s in [408, 429, 500, 502, 503, 504, 599] {
            assert!(should_retry_status(s), "{s} must be retried");
        }
        for s in [
            0,
            99,
            100,
            200,
            204,
            301,
            400,
            401,
            403,
            404,
            407,
            410,
            451,
            600,
            999,
            1000,
            u16::MAX,
        ] {
            assert!(!should_retry_status(s), "{s} must not be retried");
        }
    }

    /// The three `Schedule` contract cases, folded into one process so nextest
    /// spawns one test instead of three. Every original assertion and message is
    /// kept; a labelled subcase names the schedule that failed.
    #[test]
    fn schedule_contracts() {
        let subcases: &[(&str, &dyn Fn())] = &[
            ("zero_jitter_schedule_is_exact_and_capped", &|| {
                let mut delays = Schedule::exponential(
                    Duration::from_millis(500),
                    2.0,
                    0.0,
                    Duration::from_secs(10),
                )
                .build();
                for expected in [
                    Duration::from_millis(500),
                    Duration::from_millis(1000),
                    Duration::from_millis(2000),
                    Duration::from_millis(4000),
                    Duration::from_millis(8000),
                    Duration::from_secs(10),
                ] {
                    assert_eq!(
                        delays.next_delay(),
                        Some(expected),
                        "zero jitter: expected {expected:?}"
                    );
                }
                for _ in 0..8 {
                    assert_eq!(
                        delays.next_delay(),
                        Some(Duration::from_secs(10)),
                        "zero jitter: capped at 10 s"
                    );
                }
            }),
            ("jitter_spreads_each_delay_within_the_caller_range", &|| {
                let cap = Duration::from_secs(10);
                let mut delays =
                    Schedule::exponential(Duration::from_secs(1), 2.0, 0.5, cap).build();
                // Jitter spreads the *current* interval, which doubles
                // each call up to the cap; the jitter is ±50 % of that
                // interval, not of the base.
                let mut current = Duration::from_secs(1);
                for _ in 0..16 {
                    let d = delays.next_delay().expect("no elapsed-time cap");
                    let low = current.mul_f64(0.5);
                    let high = current.mul_f64(1.5) + Duration::from_nanos(1);
                    assert!(low <= d && d <= high, "±50 % of {current:?}: {d:?}");
                    current = if current >= cap.div_f64(2.0) {
                        cap
                    } else {
                        current * 2
                    };
                }
            }),
            (
                "jittered_sequences_built_together_do_not_move_in_lockstep",
                &|| {
                    // Two sequences built back to back are the de-synchronisation
                    // case jitter exists for: they must not draw the same delays.
                    // Each sequence also varies its own delays rather than
                    // repeating one draw.
                    let build = || {
                        Schedule::exponential(
                            Duration::from_secs(1),
                            2.0,
                            0.5,
                            Duration::from_secs(10),
                        )
                        .build()
                    };
                    let collect = |delays: &mut DelaySequence| {
                        (0..16)
                            .map(|_| delays.next_delay().expect("no elapsed-time cap"))
                            .collect::<Vec<_>>()
                    };
                    let mut first = build();
                    let mut second = build();
                    let first_delays = collect(&mut first);
                    let second_delays = collect(&mut second);
                    assert_ne!(
                        first_delays, second_delays,
                        "loops that start together de-synchronise: {first_delays:?} vs {second_delays:?}"
                    );
                    assert!(
                        first_delays.windows(2).any(|w| w[0] != w[1]),
                        "one sequence draws varying jitter: {first_delays:?}"
                    );
                },
            ),
            ("zero_schedule_never_waits", &|| {
                let mut delays = Schedule::zero().build();
                for _ in 0..8 {
                    assert_eq!(
                        delays.next_delay(),
                        Some(Duration::ZERO),
                        "the zero schedule never waits"
                    );
                }
            }),
        ];
        for (label, run) in subcases {
            println!("subcase: {label}");
            run();
        }
    }

    #[tokio::test]
    async fn zero_and_recording_sleepers_return_immediately() {
        tokio::time::timeout(
            Duration::from_millis(100),
            ZeroSleep.sleep(Duration::from_secs(60)),
        )
        .await
        .expect("ZeroSleep must never wait");
        let recorder = RecordingSleep::default();
        tokio::time::timeout(
            Duration::from_millis(100),
            recorder.sleep(Duration::from_secs(60)),
        )
        .await
        .expect("RecordingSleep must never wait");
        assert_eq!(recorder.delays(), vec![Duration::from_secs(60)]);
    }

    #[tokio::test]
    async fn a_budget_is_shared_and_never_grants_more_than_remains() {
        let recorder = Arc::new(RecordingSleep::default());
        let budget = SleepBudget::new(Duration::from_secs(5));
        // Two loops in the same tree share one allowance, just as an outer
        // file retry and the chunk retries beneath it do.
        let first = BudgetedSleep::new(
            Arc::clone(&recorder) as Arc<dyn Sleep>,
            Some(budget.clone()),
        );
        let second = BudgetedSleep::new(Arc::clone(&recorder) as Arc<dyn Sleep>, Some(budget));
        first.sleep(Duration::from_secs(3)).await;
        second.sleep(Duration::from_secs(4)).await;
        first.sleep(Duration::from_secs(1)).await;
        assert_eq!(
            recorder.delays(),
            vec![
                Duration::from_secs(3),
                Duration::from_secs(2),
                Duration::ZERO
            ]
        );

        // A fresh operation gets a fresh budget, not the spent one.
        let fresh = first.with_budget(SleepBudget::new(Duration::from_secs(1)));
        fresh.sleep(Duration::from_secs(2)).await;
        assert_eq!(recorder.delays()[3], Duration::from_secs(1));

        // Without a budget the request is passed through untouched.
        let unbounded = BudgetedSleep::new(recorder.clone(), None);
        unbounded.sleep(Duration::from_secs(60)).await;
        assert_eq!(recorder.delays()[4], Duration::from_secs(60));
    }

    /// Nonsense schedule numbers normalise to the safest honest reading
    /// instead of being fed to the delay sequence unexamined: a non-finite
    /// or sub-`1.0` factor is a constant delay (never a shrink to a
    /// zero-wait hot loop),
    /// NaN/negative jitter is exact, and jitter past ±100 % clamps to ±100 %.
    #[test]
    fn nonsense_schedule_numbers_degrade_to_safe_delays() {
        for factor in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -2.0, 0.0, 0.5] {
            let mut delays = Schedule::exponential(
                Duration::from_millis(500),
                factor,
                0.0,
                Duration::from_secs(10),
            )
            .build();
            for _ in 0..4 {
                assert_eq!(
                    delays.next_delay(),
                    Some(Duration::from_millis(500)),
                    "factor {factor} must behave as a constant 1.0 delay"
                );
            }
        }
        for jitter in [f64::NAN, -0.5, f64::NEG_INFINITY] {
            let mut delays = Schedule::exponential(
                Duration::from_millis(500),
                2.0,
                jitter,
                Duration::from_secs(10),
            )
            .build();
            for expected in [
                Duration::from_millis(500),
                Duration::from_secs(1),
                Duration::from_secs(2),
            ] {
                assert_eq!(
                    delays.next_delay(),
                    Some(expected),
                    "jitter {jitter} must behave as exact 0.0"
                );
            }
        }
        // Jitter beyond ±100 % clamps to ±100 % of the current interval.
        for jitter in [5.0, f64::INFINITY] {
            let mut delays =
                Schedule::exponential(Duration::from_secs(1), 1.0, jitter, Duration::from_secs(10))
                    .build();
            for _ in 0..8 {
                let d = delays.next_delay().expect("no elapsed-time cap");
                assert!(
                    d <= Duration::from_secs(2) + Duration::from_nanos(1),
                    "jitter {jitter} clamped to ±100 % of 1 s: {d:?}"
                );
            }
        }
    }

    /// An ended schedule answers `None` forever; it is the one schedule a
    /// driver must stop on rather than retry through.
    #[test]
    fn ended_schedule_always_answers_none() {
        let mut delays = Schedule::ended().build();
        for _ in 0..4 {
            assert_eq!(delays.next_delay(), None);
        }
    }
}
