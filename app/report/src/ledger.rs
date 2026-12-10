//! The runtime ledger: the live counters the mid-flight hard stops read.
//!
//! A pre-flight refusal asks *"is this plan too big?"* — answerable before any
//! work starts. A runtime hard stop asks *"has this run already done too much?"*
//! — answerable only once a counter crosses the line, and for anything the plan
//! could not predict.
//!
//! [`crate::Summary`] owns the counters; this module owns the *rules*
//! for reserving against a ceiling, so the arithmetic is one tested place
//! rather than two `fetch_add` sites in `repair::file`.
//!
//! The counter itself is the [`Meter`]: one type, two numbers, and the rule
//! that tells them apart.

use std::sync::atomic::{AtomicU64, Ordering};

use super::summary::Summary;
use girpr_util_counter::{add_saturating, try_charge, try_refund};

/// Which runtime ceiling bound, if any.
///
/// The value the `SUMMARY` reports is the **flag**, not a vocabulary word:
/// `stopped=--max-write-bytes` says which ceiling bound without the reader
/// having to know a mapping, and it scales with the number of ceilings — the
/// flat vocabulary (`bytes` / `write` / `delete`) needed a new word per
/// ceiling, and the words said less than the flags do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoppedBy {
    /// No ceiling bound.
    #[default]
    None,
    /// `--max-download-bytes` — the live download figure.
    Download,
    /// `--max-write-bytes` — the live write figure.
    Write,
    /// `--max-verified-download-bytes` — the settled download figure.
    VerifiedDownload,
    /// `--max-verified-write-bytes` — the settled write figure.
    VerifiedWrite,
}

impl StoppedBy {
    /// The flag as the user typed it, or `None` when nothing bound.
    pub fn flag(self) -> Option<&'static str> {
        match self {
            StoppedBy::None => None,
            StoppedBy::Download => Some("--max-download-bytes"),
            StoppedBy::Write => Some("--max-write-bytes"),
            StoppedBy::VerifiedDownload => Some("--max-verified-download-bytes"),
            StoppedBy::VerifiedWrite => Some("--max-verified-write-bytes"),
        }
    }

    /// Which of the meter's two numbers the ceiling bounded: `live` or
    /// `settled`.
    pub fn figure(self) -> &'static str {
        match self {
            StoppedBy::Download | StoppedBy::Write => "live",
            StoppedBy::VerifiedDownload | StoppedBy::VerifiedWrite => "settled",
            StoppedBy::None => "none",
        }
    }

    /// The number the ceiling bounded, in the run's own figures.
    pub fn count(self, sum: &Summary) -> u64 {
        match self {
            StoppedBy::Download => sum.download.live(),
            StoppedBy::Write => sum.write.live(),
            StoppedBy::VerifiedDownload => sum.download.settled(),
            StoppedBy::VerifiedWrite => sum.write.settled(),
            StoppedBy::None => 0,
        }
    }

    /// The marker's number.
    fn as_u8(self) -> u8 {
        match self {
            StoppedBy::None => 0,
            StoppedBy::Download => 1,
            StoppedBy::Write => 2,
            StoppedBy::VerifiedDownload => 3,
            StoppedBy::VerifiedWrite => 4,
        }
    }

    /// The number's meaning.
    fn from_u8(v: u8) -> Self {
        match v {
            1 => StoppedBy::Download,
            2 => StoppedBy::Write,
            3 => StoppedBy::VerifiedDownload,
            4 => StoppedBy::VerifiedWrite,
            _ => StoppedBy::None,
        }
    }
}

/// A counter with two numbers.
///
/// - **live** is charged *before* the resource is consumed. It is monotone — a
///   byte that crossed the wire or landed in the install is spent, whether it
///   turns out to be good or not — it is what a runtime hard stop reads, and
///   it is what a budget is about.
/// - **settled** is charged *after* the resource validated, and it is what the
///   `SUMMARY` reports: the bytes the repair was *allowed* to spend.
///
/// The two are equal in the happy path and differ exactly when something
/// failed. `download_bytes` and `write_bytes` are both this pair: the settle
/// happens where the resource validated — for the download, where the file is
/// promoted, and for the write, at the write site.
///
/// The rule that makes it work:
///
/// > A byte is **live** from the moment it is committed, and **settled** once
/// > it has been validated. The difference between the two numbers is the
/// > waste: the bytes that were spent and did not become part of the install.
///
/// A ceiling bounds the **live** figure, because the bytes are gone either
/// way. The **settled** figure is what a *verified* ceiling bounds: the bytes
/// the repair was allowed to spend, which is a function of the install rather
/// than of the transport.
///
/// This type is part of [`crate::Summary`]'s public field surface, so it is
/// re-exported at the crate root: a caller can name the meter behind
/// [`Summary::download`](crate::Summary#structfield.download) and
/// [`Summary::write`](crate::Summary#structfield.write).
#[derive(Debug)]
pub struct Meter {
    /// The bytes the run has spent.
    live: AtomicU64,
    /// The bytes that passed their gate.
    settled: AtomicU64,
    /// The ceiling on the live figure. `u64::MAX` = none, so the hot path is
    /// a compare-and-swap against a number rather than an `Option` check.
    live_limit: AtomicU64,
    /// The ceiling on the settled figure. `u64::MAX` = none.
    settled_limit: AtomicU64,
}

impl Default for Meter {
    /// A meter with no ceiling — the ceiling sentinel is `u64::MAX`, and a
    /// derived `Default` would start every run at a ceiling of **zero**.
    fn default() -> Self {
        Self::new()
    }
}

impl Meter {
    /// A meter with nothing counted and no ceiling asked for.
    pub fn new() -> Self {
        Self {
            live: AtomicU64::new(0),
            settled: AtomicU64::new(0),
            live_limit: AtomicU64::new(u64::MAX),
            settled_limit: AtomicU64::new(u64::MAX),
        }
    }

    /// A plain-value copy, for handing a shared meter back to the caller.
    pub fn snapshot(&self) -> Self {
        Self {
            live: AtomicU64::new(self.live.load(Ordering::Relaxed)),
            settled: AtomicU64::new(self.settled.load(Ordering::Relaxed)),
            live_limit: AtomicU64::new(self.live_limit.load(Ordering::Relaxed)),
            settled_limit: AtomicU64::new(self.settled_limit.load(Ordering::Relaxed)),
        }
    }

    /// The live ceiling, or `None` when no ceiling was asked for.
    pub fn live_limit(&self) -> Option<u64> {
        let l = self.live_limit.load(Ordering::Relaxed);
        (l != u64::MAX).then_some(l)
    }

    /// Install the live ceiling. `None` is stored as `u64::MAX`, so the hot
    /// path is a compare-and-swap against a number rather than an `Option`
    /// check.
    pub fn set_live_limit(&mut self, limit: Option<u64>) {
        self.live_limit
            .store(limit.unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// The settled ("verified") ceiling, or `None`.
    pub fn settled_limit(&self) -> Option<u64> {
        let l = self.settled_limit.load(Ordering::Relaxed);
        (l != u64::MAX).then_some(l)
    }

    /// Install the settled ceiling. `None` is stored as `u64::MAX`.
    pub fn set_settled_limit(&mut self, limit: Option<u64>) {
        self.settled_limit
            .store(limit.unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// Charge `n` bytes against the live ceiling — all or nothing.
    ///
    /// Reserving *before* the resource is consumed is what makes the stop
    /// exact rather than approximate: with N files in flight, a check-then-add
    /// would overshoot by up to N-1 chunks, and a ceiling is a ceiling, not a
    /// guideline. Returns `false` — having added nothing — when the ceiling
    /// blocks the charge, which is the caller's signal to stop the run.
    pub fn charge_live(&self, n: u64) -> bool {
        let limit = self.live_limit.load(Ordering::Relaxed);
        if limit == u64::MAX {
            // No ceiling: there is nothing to compare against, so a plain
            // `fetch_add` answers "yes" without a compare-exchange loop. The
            // ceiling is installed once, before any task starts (and stored as
            // this sentinel), so it cannot appear mid-run; a meter whose
            // sentinel is replaced between this load and the add would merely
            // charge one reservation it would otherwise have refused.
            add_saturating(&self.live, n);
            return true;
        }
        // The ceiling test and the charge are one compare-exchange in the
        // shared leaf, so two reservations that both see room cannot both
        // commit past the limit.
        try_charge(&self.live, n, limit).committed
    }

    /// Give `n` charged bytes back: the resource turned out to deliver nothing
    /// at all, so nothing was spent.
    ///
    /// This is the **only** way the live figure goes down. A resource that was
    /// consumed and then failed is *not* refunded: those bytes were spent, and
    /// the difference between the two numbers is exactly what says so.
    ///
    /// A refund larger than the live figure saturates at zero and warns: the
    /// counter is what a ceiling bounds, and wrapping it to a figure near
    /// `u64::MAX` would switch the ceiling off for the rest of the run. The
    /// warning keeps the caller's logic error visible without panicking a
    /// release run.
    pub fn refund_live(&self, n: u64) {
        let outcome = try_refund(&self.live, n);
        if outcome.saturated {
            tracing::warn!(
                refund = n,
                live = outcome.previous,
                "refund exceeds the live byte figure; saturating at zero"
            );
        }
    }

    /// Correct a charge once the real byte count is known.
    ///
    /// The reservation is the manifest's `compressed_size`; the caller's real
    /// measurement is folded back in here, so the live figure is exact *by
    /// construction* rather than by assumption, which is what `gircap`'s
    /// `download_bytes == patchmaps/<id>.json → totals.download_bytes`
    /// assertion is written against.
    ///
    /// A negative delta takes the hardened [`Self::refund_live`] path, and a
    /// positive one saturates rather than wrapping.
    pub fn adjust_live(&self, delta: i64) {
        if delta < 0 {
            self.refund_live(delta.unsigned_abs());
        } else if delta > 0 {
            add_saturating(&self.live, delta as u64);
        }
    }

    /// Charge `n` bytes that passed their gate.
    ///
    /// The bytes are counted whether the settled ceiling is crossed or not —
    /// the charge happened, and a figure that stopped counting would be a lie.
    /// The return value says whether the settled figure is still within its
    /// ceiling: `false` means the ceiling bound, and the caller trips the
    /// stop.
    ///
    /// The charge and the check are **one** compare-and-swap, so two files
    /// settling at the same time cannot both slip past the line: the figure
    /// is exact, and the one that crossed it is the one that says so.
    pub fn settle(&self, n: u64) -> bool {
        let limit = self.settled_limit.load(Ordering::Relaxed);
        if limit == u64::MAX {
            // No ceiling: the charge can never report "out of budget", so the
            // compare-and-swap that fuses charge and check has nothing to
            // check. See `charge_live` for the install-once assumption and the
            // saturation note. The limited path below keeps its single CAS.
            add_saturating(&self.settled, n);
            return true;
        }
        // A settle always charges, even past the ceiling: the bytes were spent.
        // Charge with no ceiling in the leaf, then apply this meter's own
        // within-limit verdict to the value that actually committed.
        try_charge(&self.settled, n, u64::MAX).next <= limit
    }

    /// Give `n` settled bytes back: they were charged for bytes that then
    /// did not land, so they never passed from charge to fact.
    ///
    /// Both callers give back a pre-publish charge whose bytes never
    /// landed: the charge hook itself when its own ceiling verdict refuses
    /// the publish it was charging for (the settle committed — that is how
    /// the verdict was reached), and the publish refund hook when the
    /// publish route then fails before any byte lands. Leaving either
    /// charge in would report bytes from a gated source that are not in
    /// the install. A refund larger than the settled figure saturates at
    /// zero and warns, on the same rule as [`Self::refund_live`].
    pub fn refund_settled(&self, n: u64) {
        let outcome = try_refund(&self.settled, n);
        if outcome.saturated {
            tracing::warn!(
                refund = n,
                settled = outcome.previous,
                "settled refund exceeds the settled byte figure; saturating at zero"
            );
        }
    }

    /// The bytes the run has spent.
    pub fn live(&self) -> u64 {
        self.live.load(Ordering::Relaxed)
    }

    /// The bytes that passed their gate.
    pub fn settled(&self) -> u64 {
        self.settled.load(Ordering::Relaxed)
    }
}

impl Summary {
    /// `--max-download-bytes`, or `None` when the flag is absent.
    pub fn max_download_bytes(&self) -> Option<u64> {
        self.download.live_limit()
    }

    /// Install the runtime ceiling. Called once, before any task starts.
    /// `None` is stored as `u64::MAX`, so the hot path is a compare-and-swap
    /// against a number rather than an `Option` check.
    pub fn set_download_limit(&mut self, limit: Option<u64>) {
        self.download.set_live_limit(limit);
    }

    /// `--max-verified-download-bytes`, or `None`.
    pub fn max_verified_download_bytes(&self) -> Option<u64> {
        self.download.settled_limit()
    }

    /// Install the verified (settled) download ceiling.
    pub fn set_verified_download_limit(&mut self, limit: Option<u64>) {
        self.download.set_settled_limit(limit);
    }

    /// Reserve `n` bytes against the download ceiling, adding them to the live
    /// counter — all or nothing.
    ///
    /// Reserving *before* the fetch is what bounds the run under
    /// `--jobs N`: with N files in flight, a check-then-add would
    /// overshoot by up to N-1 chunks. Returns `false` — having added nothing —
    /// when the ceiling blocks the reservation, which is the caller's signal
    /// to stop the run.
    ///
    /// The reservation is the manifest's `compressed_size`; the caller's real
    /// measurement (`blob.len()`, or the bytes a failed attempt delivered) is
    /// folded back in by [`Self::adjust_download_bytes`]. A body that arrives
    /// after its reservation can therefore carry the live figure past the
    /// limit between two reservations; the settle site trips the stop as soon
    /// as it sees that, so the overrun is the in-flight body, not a free pass.
    pub fn reserve_download_bytes(&self, n: u64) -> bool {
        self.download.charge_live(n)
    }

    /// Correct a reservation once the real byte count is known.
    ///
    /// Capture invariant A6 says `len(blob) == compressed_size`, so the delta is
    /// normally zero; folding it in anyway keeps the live figure exact *by
    /// construction* rather than by assumption, which is what `gircap`'s
    /// `download_bytes == patchmaps/<id>.json → totals.download_bytes`
    /// assertion is written against.
    pub fn adjust_download_bytes(&self, delta: i64) {
        self.download.adjust_live(delta);
    }

    /// Settle the bytes of a file that was actually repaired.
    ///
    /// This is the reported `download_bytes`: the bytes of the files that were
    /// **promoted**, not the bytes that crossed the wire. An attempt that
    /// failed and was retried settles nothing — its bytes are spent (the live
    /// figure has them) and they are not part of the install.
    ///
    /// The return value says whether the settled figure is still within the
    /// *verified* ceiling; `false` means it bound, and the caller trips the
    /// stop.
    pub fn settle_download_bytes(&self, n: u64) -> bool {
        self.download.settle(n)
    }

    /// Which runtime ceiling bound, if any. Checked at every file-task entry,
    /// so the remaining files drop out instead of queueing behind the ceiling.
    pub fn stopped_by(&self) -> StoppedBy {
        StoppedBy::from_u8(self.stopped_by.load(Ordering::Relaxed))
    }

    /// Trip the runtime hard stop. Idempotent: the first ceiling to reach the
    /// line wins and the rest simply observe the marker.
    pub fn stop(&self, which: StoppedBy) {
        let _ = self.stopped_by.compare_exchange(
            0,
            which.as_u8(),
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }

    /// `--max-write-bytes`, or `None`.
    pub fn max_write_bytes(&self) -> Option<u64> {
        self.write.live_limit()
    }

    /// Install the write ceiling.
    pub fn set_write_limit(&mut self, limit: Option<u64>) {
        self.write.set_live_limit(limit);
    }

    /// `--max-verified-write-bytes`, or `None`.
    pub fn max_verified_write_bytes(&self) -> Option<u64> {
        self.write.settled_limit()
    }

    /// Install the verified (settled) write ceiling.
    pub fn set_verified_write_limit(&mut self, limit: Option<u64>) {
        self.write.set_settled_limit(limit);
    }

    /// Reserve `n` bytes of disk writes against the ceiling — see
    /// [`Self::reserve_download_bytes`] for why this is a reservation and not a
    /// check-then-add.
    ///
    /// **This is the live figure** ([`Summary::write`]): it counts every byte
    /// that lands in the install, gate or no gate. The ceiling exists to bound
    /// the disk, and a chunk that fails its digest has already been written —
    /// the bytes are spent whether they are good or not.
    ///
    /// The *reported* figure is the settled one, which counts only the bytes
    /// whose source passed its gate; see [`Self::note_write_bytes`].
    ///
    /// **This is the only genuinely un-counted cost in the tool.**
    /// `SUMMARY download_bytes` counts the network; this counts the disk. Every
    /// reuse-copy (`out.write_all(&buf[..n])` in `try_reuse_slice`) and every
    /// downloaded-chunk write lands in the install — the target itself on the
    /// in-place path, `{path}_tmp` on the temp path — and appears in *neither*
    /// `download_bytes` nor the plan's estimate, so a zero-reuse run writes its
    /// entire payload to disk while reporting a network cost of almost nothing.
    pub fn reserve_write_bytes(&self, n: u64) -> bool {
        self.write.charge_live(n)
    }

    /// Record `n` bytes that were written into the install **from a source
    /// that passed its gate** — a chunk's MD5, a reuse slice's MD5, a staged
    /// chunk's MD5, the scan's source verdict, the structural zero-fill.
    ///
    /// This is the settled figure, and the point of having it separate from
    /// [`Self::reserve_write_bytes`] is that it is a function of the *input
    /// state*: the same install against a clean origin and against one that
    /// serves a corrupt chunk reports the same number, because the corrupt
    /// chunk never passed a gate and contributes nothing.
    ///
    /// It is charged at the write sites and is cumulative across attempts —
    /// the same as the counter it replaces — except for its give-backs,
    /// both for pre-publish charges whose bytes never landed: a charge
    /// whose own ceiling verdict refuses the publish, and a committed
    /// charge whose publish route fails before landing, each returned by
    /// [`Self::refund_settled_write_bytes`].
    ///
    /// The return value says whether the settled figure is still within the
    /// *verified* ceiling; `false` means it bound, and the caller trips the
    /// stop.
    pub fn note_write_bytes(&self, n: u64) -> bool {
        self.write.settle(n)
    }

    /// Give a live write charge back: the bytes it reserved never landed.
    ///
    /// Reserved before a publish that a ceiling then refused, or before a
    /// publish route that then failed before landing anything, so nothing
    /// reached the install and the live figure must not keep them.
    pub fn refund_live_write_bytes(&self, n: u64) {
        self.write.refund_live(n);
    }

    /// Give a settled write charge back: the bytes it counted never landed.
    ///
    /// See [`Meter::refund_settled`]: both give-back paths refund a
    /// pre-publish charge whose bytes never landed — the refusal whose
    /// settle proved the verified ceiling bound, and the committed charge
    /// a failed publish stranded — so the settled figure keeps none of them.
    pub fn refund_settled_write_bytes(&self, n: u64) {
        self.write.refund_settled(n);
    }

    /// Trip the runtime **write** hard stop. The marker says *which* ceiling
    /// bound — that distinction is the entire point of the `stopped=` key.
    pub fn stop_writes(&self) {
        self.stop(StoppedBy::Write);
    }
    /// `--max-ram-bytes`, or `None`.
    pub fn max_ram_bytes(&self) -> Option<u64> {
        let l = self.ram_limit.load(Ordering::Relaxed);
        (l != u64::MAX).then_some(l)
    }

    /// Install the RAM ceiling.
    pub fn set_ram_limit(&mut self, limit: Option<u64>) {
        self.ram_limit
            .store(limit.unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// Reserve `n` bytes of staging RAM — all or nothing.
    ///
    /// The same reservation shape as [`Self::reserve_write_bytes`]: a
    /// compare-and-swap against a `u64::MAX` sentinel, so the hot path is a
    /// number and not an `Option` check. A refused reservation adds nothing,
    /// and the caller degrades to the other write order rather than failing
    /// the file.
    ///
    /// The peak is tracked separately from the live total: the live total
    /// goes back down when a file is done, and the interesting number is how
    /// much was staged at once.
    pub fn reserve_ram_bytes(&self, n: u64) -> bool {
        let limit = self.ram_limit.load(Ordering::Relaxed);
        let outcome = try_charge(&self.ram_reserved, n, limit);
        if outcome.committed {
            // The peak is a meter-local fact, not part of the charge: it keeps
            // the most that was ever staged, while `ram_reserved` comes back
            // down on release.
            self.ram_bytes.fetch_max(outcome.next, Ordering::Relaxed);
        }
        outcome.committed
    }

    /// Give a reservation back: the file that held it is done.
    ///
    /// A release larger than the reserved figure saturates at zero and warns:
    /// the counter is what the next reservation compares against its ceiling,
    /// and wrapping it to a figure near `u64::MAX` would refuse every later
    /// reservation for the rest of the run. The warning keeps the caller's
    /// logic error visible without panicking a release run.
    pub fn release_ram_bytes(&self, n: u64) {
        let outcome = try_refund(&self.ram_reserved, n);
        if outcome.saturated {
            tracing::warn!(
                release = n,
                reserved = outcome.previous,
                "release exceeds the staged RAM figure; saturating at zero"
            );
        }
    }

    /// The peak staged payload of the run.
    pub fn ram_peak_bytes(&self) -> u64 {
        self.ram_bytes.load(Ordering::Relaxed)
    }

    /// `--fail-fast` armed?
    pub fn fail_fast(&self) -> bool {
        self.fail_fast.load(Ordering::Relaxed)
    }

    /// Arm (or disarm) `--fail-fast`. Called once, before any task starts.
    pub fn set_fail_fast(&mut self, on: bool) {
        self.fail_fast.store(on, Ordering::Relaxed);
    }

    /// `true` once `--fail-fast` has seen a file exhaust its retries: no further
    /// files are started and in-flight ones stop retrying.
    pub fn aborted(&self) -> bool {
        self.aborted.load(Ordering::Relaxed)
    }

    /// Trip the `--fail-fast` abort.
    pub fn abort(&self) {
        self.aborted.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    /// The meter's two numbers, and the rule that tells them apart.
    ///
    /// The live figure is the **spend**: the bytes the run caused, whatever
    /// became of them. The settled figure is the **accomplishment**: the bytes
    /// that passed their gate. The difference between the two is the waste.
    #[test]
    fn a_meter_counts_the_spend_and_the_settled_bytes_apart() {
        let m = Meter::new();
        assert_eq!(m.live(), 0);
        assert_eq!(m.settled(), 0);
        // 100 bytes cross the wire and 60 of them pass their gate.
        assert!(m.charge_live(100));
        m.settle(60);
        assert_eq!(m.live(), 100, "the spend is what a ceiling bounds");
        assert_eq!(m.settled(), 60, "the settled figure is what is reported");
        // A resource that delivered **nothing** is the only thing that gives a
        // charge back.
        assert!(m.charge_live(10));
        m.refund_live(10);
        assert_eq!(m.live(), 100);
        // A resource that was consumed and then failed is *not* refunded: those
        // bytes were spent, and the difference between the two numbers is
        // exactly what says so.
        assert!(m.charge_live(10));
        assert_eq!(m.live(), 110);
        assert_eq!(m.settled(), 60);
    }

    /// A refund larger than the live figure saturates at zero and warns: a
    /// wrapped figure would switch the ceiling off for the rest of the run.
    #[test]
    fn a_refund_never_takes_the_live_figure_below_zero() {
        let m = Meter::new();
        assert!(m.charge_live(100));
        m.refund_live(30);
        m.refund_live(30);
        assert_eq!(m.live(), 40);
        let logs = girpr_log::test_support::logs_of(|| m.refund_live(1000));
        assert_eq!(m.live(), 0, "the refund saturates instead of wrapping");
        assert!(
            logs.contains("refund") && logs.contains("1000"),
            "the attempted refund is reported: {logs}"
        );
    }

    /// A settled refund gives back exactly the bytes charged for a publish
    /// that never landed, and an oversized one saturates at zero with a
    /// warning instead of wrapping.
    #[test]
    fn a_settled_refund_takes_back_only_what_was_charged() {
        let m = Meter::new();
        m.settle(60);
        m.refund_settled(25);
        assert_eq!(m.settled(), 35);
        let logs = girpr_log::test_support::logs_of(|| m.refund_settled(1000));
        assert_eq!(m.settled(), 0, "the refund saturates instead of wrapping");
        assert!(
            logs.contains("settled refund") && logs.contains("1000"),
            "the attempted refund is reported: {logs}"
        );
    }

    /// The negative branch of `adjust_live` goes through the same hardened
    /// refund, so an oversized correction cannot disable the ceiling either.
    #[test]
    fn a_negative_adjustment_saturates_at_zero() {
        let mut m = Meter::new();
        m.set_live_limit(Some(100));
        assert!(m.charge_live(40));
        m.adjust_live(-1000);
        assert_eq!(m.live(), 0, "the adjustment saturates instead of wrapping");
        // The ceiling still bounds the figure after the oversized correction.
        assert!(m.charge_live(100));
        assert!(!m.charge_live(1), "the ceiling still binds");
        assert_eq!(m.live(), 100);
    }

    /// The two ceilings bound different numbers: the live one is checked when
    /// the bytes are spent, the settled one when they are settled.
    #[test]
    fn the_two_ceilings_bound_different_numbers() {
        let mut m = Meter::new();
        m.set_live_limit(Some(100));
        m.set_settled_limit(Some(50));
        assert_eq!(m.live_limit(), Some(100));
        assert_eq!(m.settled_limit(), Some(50));
        assert!(m.charge_live(100));
        assert!(
            !m.charge_live(1),
            "the live ceiling refuses, and adds nothing"
        );
        assert_eq!(m.live(), 100);
        // The settled ceiling is checked on the settle, not on the charge: the
        // bytes were spent either way, and a figure that stopped counting
        // would be a lie.
        assert!(!m.settle(60), "the settled ceiling bound");
        assert_eq!(m.settled(), 60);
        // The boundary passes: "> N" trips, "== N" does not.
        let mut m = Meter::new();
        m.set_settled_limit(Some(50));
        assert!(m.settle(50), "the boundary passes");
        assert!(!m.settle(1), "one more byte trips it");
    }

    #[test]
    fn an_unlimited_summary_always_accepts() {
        let s = Summary::default();
        assert_eq!(s.max_download_bytes(), None);
        assert!(s.reserve_download_bytes(1));
        assert!(s.reserve_download_bytes(u64::MAX / 2));
        assert_eq!(s.download.live(), 1 + u64::MAX / 2);
    }

    /// A settled figure is a sum, so the order in which chunks settle against
    /// an active ceiling cannot change the result: every byte is counted once
    /// and the ceiling still binds afterwards. This is the property the
    /// in-file fetch window relies on when sibling chunks finish out of order.
    #[test]
    fn out_of_order_settlement_against_a_ceiling_is_exact() {
        let mut s = Summary::default();
        s.set_verified_write_limit(Some(100));
        let s = Arc::new(s);
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let s = Arc::clone(&s);
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        s.note_write_bytes(3);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(
            s.write.settled(),
            120,
            "every out-of-order settle counted exactly once"
        );
        assert!(
            !s.note_write_bytes(1),
            "the ceiling still binds after the settles crossed it"
        );
    }

    /// The no-ceiling charge takes the `fetch_add` fast path: every call
    /// answers yes, and concurrent charges still add up to the exact sum.
    #[test]
    fn an_unlimited_charge_accepts_concurrently_and_counts_exactly() {
        let s = Arc::new(Summary::default());
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let s = s.clone();
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        assert!(s.reserve_write_bytes(7), "no ceiling ever refuses");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(s.write.live(), 4 * 25 * 7);
    }

    /// The same for the settled figure: with no verified ceiling the settle
    /// always reports "within limit" and still counts every byte.
    #[test]
    fn an_unlimited_settle_accepts_concurrently_and_counts_exactly() {
        let s = Arc::new(Summary::default());
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let s = s.clone();
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        assert!(s.note_write_bytes(11), "no ceiling ever refuses");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(s.write.settled(), 4 * 25 * 11);
    }

    /// The fast path saturates rather than wrapping at the top of the range:
    /// a meter cannot be pushed back to a small figure that would switch a
    /// ceiling off.
    #[test]
    fn the_unlimited_path_saturates_at_the_top_of_the_range() {
        let m = Meter::new();
        assert!(m.charge_live(u64::MAX));
        assert_eq!(m.live(), u64::MAX);
        assert!(m.charge_live(1));
        assert_eq!(m.live(), u64::MAX, "the charge saturates, not wraps");

        let m = Meter::new();
        assert!(m.settle(u64::MAX));
        assert_eq!(m.settled(), u64::MAX);
        assert!(m.settle(1));
        assert_eq!(m.settled(), u64::MAX, "the settle saturates, not wraps");
    }

    /// A charge within `n` of the top is decided by the same atomic step that
    /// performs it, so threads that both see room cannot both take it and wrap
    /// the counter. A load followed by `fetch_add` loses exactly this race:
    /// every thread sees `MAX - 1` as room for one more byte.
    ///
    /// A barrier releases every charging thread at once, so they contend on the
    /// same cell. In whatever order they commit, the saturating add keeps the
    /// figure at `u64::MAX` rather than wrapping to a small number that would
    /// switch the ceiling off.
    #[test]
    fn concurrent_charges_cannot_wrap_a_meter_near_the_top() {
        const THREADS: usize = 8;
        let s = Arc::new(Summary::default());
        assert!(s.reserve_download_bytes(u64::MAX - 1));
        let start = Arc::new(Barrier::new(THREADS));
        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                let s = s.clone();
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    assert!(s.reserve_download_bytes(1), "no ceiling ever refuses");
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(
            s.download.live(),
            u64::MAX,
            "charges at the top saturate, never wrap"
        );
    }

    /// A ceiling installed after construction is still honored: the setter
    /// allows it, and the fast path must not have cached the sentinel.
    #[test]
    fn a_limit_installed_after_construction_still_binds() {
        let mut m = Meter::new();
        assert!(m.charge_live(100), "no ceiling yet");
        assert!(m.settle(100), "no verified ceiling yet");
        m.set_live_limit(Some(100));
        m.set_settled_limit(Some(100));
        assert_eq!(m.live_limit(), Some(100));
        assert_eq!(m.settled_limit(), Some(100));
        assert!(!m.charge_live(1), "the late live ceiling binds");
        assert_eq!(m.live(), 100, "the refused charge added nothing");
        assert!(!m.settle(1), "the late verified ceiling binds");
        assert_eq!(m.settled(), 101, "the settle counted before reporting");
    }

    #[test]
    fn a_reservation_is_all_or_nothing_and_the_boundary_is_inclusive() {
        let mut s = Summary::default();
        s.set_download_limit(Some(100));
        assert_eq!(s.max_download_bytes(), Some(100));
        assert!(s.reserve_download_bytes(60));
        assert_eq!(s.download.live(), 60);
        // 60 + 40 == the limit: allowed.
        assert!(s.reserve_download_bytes(40));
        assert_eq!(s.download.live(), 100);
        // One more byte: refused, and nothing was added.
        assert!(!s.reserve_download_bytes(1));
        assert_eq!(s.download.live(), 100, "no partial add");
        // A zero-byte reservation must still not slip past a zero ceiling.
        let mut s0 = Summary::default();
        s0.set_download_limit(Some(0));
        assert!(s0.reserve_download_bytes(0), "0 <= 0");
        assert!(!s0.reserve_download_bytes(1));
    }

    #[test]
    fn concurrent_reservations_never_exceed_the_ceiling() {
        let mut s = Summary::default();
        s.set_download_limit(Some(1000));
        let s = Arc::new(s);
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let s = s.clone();
                std::thread::spawn(move || {
                    let mut taken = 0u64;
                    for _ in 0..100 {
                        if s.reserve_download_bytes(100) {
                            taken += 1;
                        }
                    }
                    taken
                })
            })
            .collect();
        let total: u64 = handles.into_iter().map(|h| h.join().unwrap()).sum();
        let counted = s.download.live();
        assert_eq!(
            total * 100,
            counted,
            "every accepted reservation counted once"
        );
        assert!(
            counted <= 1000,
            "eight racing reservations overshot: {counted}"
        );
    }

    #[test]
    fn the_stop_marker_survives_a_snapshot() {
        // `repair::run` reads the marker *after* the unit executor has
        // snapshotted the Summary, so the copy must carry it.
        let s = Summary::default();
        assert_eq!(s.stopped_by(), StoppedBy::None);
        s.stop(StoppedBy::Download);
        assert_eq!(s.stopped_by(), StoppedBy::Download);
        assert_eq!(s.snapshot().stopped_by(), StoppedBy::Download);
        // The first ceiling to reach the line wins: the rest observe it.
        s.stop(StoppedBy::Write);
        assert_eq!(s.stopped_by(), StoppedBy::Download);
    }

    /// The `stopped=` value is the flag that bound — self-describing, and it
    /// scales with the number of ceilings.
    #[test]
    fn every_stop_names_its_flag() {
        assert_eq!(StoppedBy::None.flag(), None);
        assert_eq!(StoppedBy::Download.flag(), Some("--max-download-bytes"));
        assert_eq!(StoppedBy::Write.flag(), Some("--max-write-bytes"));
        assert_eq!(
            StoppedBy::VerifiedDownload.flag(),
            Some("--max-verified-download-bytes")
        );
        assert_eq!(
            StoppedBy::VerifiedWrite.flag(),
            Some("--max-verified-write-bytes")
        );
        // And each one says which of the meter's two numbers it bounded.
        assert_eq!(StoppedBy::Download.figure(), "live");
        assert_eq!(StoppedBy::VerifiedWrite.figure(), "settled");
    }

    #[test]
    fn a_delta_folds_back_into_a_reservation() {
        let s = Summary::default();
        s.reserve_download_bytes(100);
        s.adjust_download_bytes(-30);
        assert_eq!(s.download.live(), 70);
        s.adjust_download_bytes(5);
        assert_eq!(s.download.live(), 75);
        s.adjust_download_bytes(0);
        assert_eq!(s.download.live(), 75);
    }

    /// The RAM reservation has the same shape as the write reservation: all
    /// or nothing, and the boundary is inclusive. A file that cannot get its
    /// reservation degrades to the other write order — it never fails — so
    /// the refusal has to be exact.
    #[test]
    fn a_ram_reservation_is_all_or_nothing_and_the_boundary_is_inclusive() {
        let mut s = Summary::default();
        s.set_ram_limit(Some(100));
        assert_eq!(s.max_ram_bytes(), Some(100));
        assert!(s.reserve_ram_bytes(60));
        assert_eq!(s.ram_reserved.load(Ordering::Relaxed), 60);
        // 60 + 40 == the limit: allowed.
        assert!(s.reserve_ram_bytes(40));
        assert_eq!(s.ram_reserved.load(Ordering::Relaxed), 100);
        // One more byte: refused, and nothing was added.
        assert!(!s.reserve_ram_bytes(1));
        assert_eq!(
            s.ram_reserved.load(Ordering::Relaxed),
            100,
            "no partial add"
        );
        // The peak remembers what was staged at once, even after it is given
        // back.
        assert_eq!(s.ram_peak_bytes(), 100);
        s.release_ram_bytes(100);
        assert_eq!(s.ram_reserved.load(Ordering::Relaxed), 0);
        assert_eq!(s.ram_peak_bytes(), 100, "the peak is not a live total");
    }

    #[test]
    fn an_unlimited_summary_accepts_any_ram_reservation() {
        let s = Summary::default();
        assert_eq!(s.max_ram_bytes(), None);
        assert!(s.reserve_ram_bytes(1 << 30));
        assert!(s.reserve_ram_bytes(u64::MAX / 2));
    }

    /// A release larger than the reservation saturates at zero and warns: a
    /// wrapped figure would sit near `u64::MAX` and refuse every later
    /// reservation for the rest of the run.
    #[test]
    fn a_ram_release_never_takes_the_reserved_figure_below_zero() {
        let mut s = Summary::default();
        s.set_ram_limit(Some(100));
        assert!(s.reserve_ram_bytes(100));
        s.release_ram_bytes(30);
        s.release_ram_bytes(30);
        assert_eq!(s.ram_reserved.load(Ordering::Relaxed), 40);
        let logs = girpr_log::test_support::logs_of(|| s.release_ram_bytes(1000));
        assert_eq!(
            s.ram_reserved.load(Ordering::Relaxed),
            0,
            "the release saturates instead of wrapping"
        );
        assert!(
            logs.contains("release") && logs.contains("1000"),
            "the attempted release is reported: {logs}"
        );
        // The ceiling still bounds the figure after the oversized release.
        assert!(s.reserve_ram_bytes(100));
        assert!(!s.reserve_ram_bytes(1), "the ceiling still binds");
    }

    #[test]
    fn concurrent_ram_reservations_never_exceed_the_budget() {
        let mut s = Summary::default();
        s.set_ram_limit(Some(1000));
        let s = Arc::new(s);
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let s = s.clone();
                std::thread::spawn(move || {
                    let mut taken = 0u64;
                    for _ in 0..100 {
                        if s.reserve_ram_bytes(100) {
                            taken += 1;
                        }
                    }
                    taken
                })
            })
            .collect();
        let total: u64 = handles.into_iter().map(|h| h.join().unwrap()).sum();
        assert_eq!(total * 100, s.ram_reserved.load(Ordering::Relaxed));
        assert!(
            s.ram_reserved.load(Ordering::Relaxed) <= 1000,
            "eight racing reservations overshot"
        );
    }
}
