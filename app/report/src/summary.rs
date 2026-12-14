use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use super::counter::add_saturating;
use super::ledger::Meter;
use super::record::Record;

/// A byte ceiling whose "no ceiling" sentinel is `u64::MAX`.
///
/// `AtomicU64`'s derived `Default` is **zero**, so a `Summary` that derived
/// `Default` would start every run at a ceiling of zero — refusing the first
/// byte. This newtype owns the sentinel so the rest of [`Summary`] can derive
/// its `Default`.
#[derive(Debug)]
pub struct Ceiling(AtomicU64);

impl Default for Ceiling {
    fn default() -> Self {
        Self(AtomicU64::new(u64::MAX))
    }
}

impl Ceiling {
    /// The stored ceiling; `u64::MAX` means "no ceiling".
    ///
    /// `pub` because [`Summary::ram_limit`] is a public field: an external
    /// reader that can hold the value must also be able to read it.
    pub fn load(&self, order: Ordering) -> u64 {
        self.0.load(order)
    }

    /// Install a ceiling; `u64::MAX` means "no ceiling".
    pub fn store(&self, value: u64, order: Ordering) {
        self.0.store(value, order);
    }

    /// A plain-value copy, like [`Summary::snapshot`].
    fn snapshot(&self) -> Self {
        Self(AtomicU64::new(self.load(Ordering::Relaxed)))
    }
}

/// Run counters. The atomic fields are shared with the per-file tasks, hence
/// [`Summary::snapshot`] to read them back out once the tasks are joined.
///
/// The types of the public counter fields — [`SummaryFlags`], [`Meter`] and
/// [`Ceiling`] — are re-exported alongside [`Summary`], so a
/// caller outside the crate can name every value it can read.
#[derive(Debug, Default)]
pub struct Summary {
    /// The one all-in outcome-tick budget: every unit the run may complete,
    /// across both the base and persistent tiers. It is the `total` of **both**
    /// `PROGRESS` and `SUMMARY`. The plan phase seeds it with the base plan so
    /// early exits (`--print-plan`, a ceiling refusal) still report a figure;
    /// the unit window then replaces it with the ticks its dispatch list can
    /// actually move, including persistent work.
    pub total: u64,
    /// The base plan's file count. It is the figure behind the conditional
    /// `plan_files=` key and the base-plan input to the preflight ceiling.
    /// Unlike [`Summary::total`] it never includes persistent work.
    pub plan_file_count: u64,
    pub files_skipped: AtomicU64,
    pub files_repaired: AtomicU64,
    pub files_failed: AtomicU64,
    /// Chunks supplied from the staging store during this run (gate-passed
    /// staged hits). Incremented by [`Self::add_staged_hit`]; stage-only
    /// runs tally bytes here without hits (see [`Self::add_staged_bytes`]).
    pub staged_hits: AtomicU64,
    /// Compressed bytes supplied from (or staged into) the store this run.
    /// For consumption hits this is the actual bytes read from the store;
    /// for stage-only it is the executor's tally. See `SummaryFlags`.
    pub staged_bytes: AtomicU64,
    /// The network meter: the bytes that crossed the wire (**live**) and the
    /// bytes of the files that were actually repaired (**settled**).
    ///
    /// The reported `download_bytes` is the **settled** figure: it is a
    /// function of the install, not of the transport, because an attempt that
    /// failed and was retried settles nothing. The `--max-download-bytes`
    /// ceiling bounds the **live** figure, which is the traffic the run
    /// actually caused — the bytes are spent whether they turn out to be good
    /// or not.
    ///
    /// See `Meter` for the rule that tells the two apart.
    pub download: Meter,
    /// Unified cleanup counter (Collapse files-cleanup parity): every byte
    /// deleted by `--purge-before` / `--purge-after` (temps, orphans,
    /// deprecated files) lands here. No split accounting.
    pub deleted_extra_bytes: AtomicU64,
    /// Conditional keys — see `SummaryFlags`. Set once, before the tasks
    /// start; plain values, so no atomics are needed.
    pub flags: SummaryFlags,
    /// Which runtime ceiling bound, if any. `0` = none; the numbers are
    /// `StoppedBy`'s. A single marker rather than a flag per ceiling, because
    /// the *value* the `SUMMARY` reports is the flag that bound — see
    /// `SummaryFlags::stopped`.
    pub stopped_by: AtomicU8,
    /// The disk meter: the bytes that landed in the install (**live**) and the
    /// bytes written from sources that passed their gate (**settled**).
    ///
    /// The reported `write_bytes` is the **settled** figure: it is a function
    /// of the install, not of the transport, because a chunk whose digest
    /// fails contributes nothing. The `--max-write-bytes` ceiling bounds the
    /// **live** figure, which is the disk the run actually took: a chunk that
    /// fails its digest has already been written, and the bytes are spent
    /// whether they are good or not.
    ///
    /// See `Meter` for the rule that tells the two apart.
    pub write: Meter,
    /// `--fail-fast` armed.
    pub fail_fast: AtomicBool,
    /// `--fail-fast` has tripped: stop starting files, stop retrying.
    pub aborted: AtomicBool,
    /// `--max-ram-bytes`; see `Ceiling` for the `u64::MAX` sentinel.
    pub ram_limit: Ceiling,
    /// RAM currently reserved for staging the bytes a file has to move
    /// inside itself. Live, not cumulative: a file gives its reservation
    /// back when it is done.
    pub ram_reserved: AtomicU64,
    /// The peak staged payload of the run — the most RAM that was staged at
    /// once. This is the number the `SUMMARY ram_bytes=` key reports.
    pub ram_bytes: AtomicU64,
    /// Files repaired **in place**: the target was written where it lies.
    pub files_inplace: AtomicU64,
    /// Files repaired through `{path}.tmp`.
    pub files_temp: AtomicU64,
    /// Bytes the file's size says the repair did **not** have to write: the
    /// ranges that were already correct in place, and a `{path}.tmp` prefix a
    /// resumed run kept instead of rewriting. The disk claim of the run, in one
    /// number.
    ///
    /// A kept `.tmp` prefix is **not verified yet** — it is unverified bytes the
    /// repair chose not to rewrite, and only the final whole-file MD5 gate
    /// proves them. A file whose prefix fails that gate is deleted and rebuilt,
    /// so those bytes were counted here but did not survive. In-place kept
    /// ranges, by contrast, were checked as they were read.
    ///
    /// It is the complement of the **settled** writes — the bytes that landed
    /// in the install from a source that passed its gate — and the settled
    /// writes are the *file's*, accumulated across its attempts: a chunk an
    /// abandoned attempt wrote is in the install, so the next attempt finds it
    /// correct and does not write it again. It was the last attempt's figure
    /// that made this counter over-report, and a run that had to retry claimed
    /// it had touched fewer bytes than it had.
    pub kept_bytes: AtomicU64,
    /// The chunks the check phase found wrong where they belong, across the
    /// verified plan. Zero when the check read the digests itself, because that
    /// path does not map a mismatch to chunks; the `--scan` path does.
    ///
    /// Kept apart from [`SummaryFlags::damaged_chunks`], which is the
    /// plan-phase scan's figure and a conditional `SUMMARY` key. This is an
    /// internal tally: it lets a caller of `--check-only` see the same total
    /// the phase logs without changing the emitted keys.
    ///
    /// Read it through the `check_damaged_chunks()` accessor: this raw counter
    /// is zero both before the check has run and after a clean one. Writes go
    /// through `publish_check_damaged_chunks`, which sets the tally and then
    /// marks it measured, so no production store reaches this field without
    /// the flag.
    pub(super) check_damaged_chunks: AtomicU64,
    /// Whether the check has published its raw damaged-chunk tally.
    /// `false` on a default `Summary`, so "not measured" is not read as
    /// "measured zero".
    ///
    /// The store is `Release` and the accessor's load is `Acquire`: a reader
    /// that observes the flag also observes the tally it publishes.
    pub(super) check_damaged_chunks_measured: AtomicBool,
}

/// The three ways a unit of work can conclude.
///
/// One **tick** is one increment of `files_skipped`, `files_repaired` or
/// `files_failed`. Every dispatched unit contributes exactly one tick, so the
/// sum of the three counters ([`Summary::done`]) is the run's progress and
/// [`Summary::total`] is its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Skipped,
    Repaired,
    Failed,
}

impl Summary {
    /// A run with no counters moved and no ceiling requested.
    pub fn new() -> Self {
        Self::default()
    }

    /// The outcome ticks moved so far: `skipped + repaired + failed`.
    ///
    /// All three counters are read `Relaxed`; the ticker only needs a
    /// consistent-enough snapshot for a progress line, never an ordering
    /// guarantee. The sum saturates rather than wrapping.
    pub fn done(&self) -> u64 {
        self.files_skipped
            .load(Ordering::Relaxed)
            .saturating_add(self.files_repaired.load(Ordering::Relaxed))
            .saturating_add(self.files_failed.load(Ordering::Relaxed))
    }

    /// Move exactly one outcome tick, into the counter named by `outcome`.
    ///
    /// This is the one way production code moves an outcome counter: every
    /// base file, persistent asset and persistent check item calls it once.
    pub fn tick_outcome(&self, outcome: Outcome) {
        let counter = match outcome {
            Outcome::Skipped => &self.files_skipped,
            Outcome::Repaired => &self.files_repaired,
            Outcome::Failed => &self.files_failed,
        };
        add_saturating(counter, 1);
    }

    /// Plain-value copy, for handing a shared `Summary` back to the caller.
    pub fn snapshot(&self) -> Self {
        Self {
            total: self.total,
            plan_file_count: self.plan_file_count,
            files_skipped: AtomicU64::new(self.files_skipped.load(Ordering::Relaxed)),
            files_repaired: AtomicU64::new(self.files_repaired.load(Ordering::Relaxed)),
            files_failed: AtomicU64::new(self.files_failed.load(Ordering::Relaxed)),
            staged_hits: AtomicU64::new(self.staged_hits.load(Ordering::Relaxed)),
            staged_bytes: AtomicU64::new(self.staged_bytes.load(Ordering::Relaxed)),
            download: self.download.snapshot(),
            deleted_extra_bytes: AtomicU64::new(self.deleted_extra_bytes.load(Ordering::Relaxed)),
            flags: self.flags,
            // A snapshot must not lose the ceiling or the stop marker: the
            // caller reads both *after* the tasks have been joined, which is
            // the only moment either can be meaningful.
            stopped_by: AtomicU8::new(self.stopped_by.load(Ordering::Relaxed)),
            write: self.write.snapshot(),
            fail_fast: AtomicBool::new(self.fail_fast.load(Ordering::Relaxed)),
            aborted: AtomicBool::new(self.aborted.load(Ordering::Relaxed)),
            ram_limit: self.ram_limit.snapshot(),
            ram_reserved: AtomicU64::new(self.ram_reserved.load(Ordering::Relaxed)),
            ram_bytes: AtomicU64::new(self.ram_bytes.load(Ordering::Relaxed)),
            files_inplace: AtomicU64::new(self.files_inplace.load(Ordering::Relaxed)),
            files_temp: AtomicU64::new(self.files_temp.load(Ordering::Relaxed)),
            kept_bytes: AtomicU64::new(self.kept_bytes.load(Ordering::Relaxed)),
            check_damaged_chunks: AtomicU64::new(self.check_damaged_chunks.load(Ordering::Relaxed)),
            check_damaged_chunks_measured: AtomicBool::new(
                self.check_damaged_chunks_measured.load(Ordering::Relaxed),
            ),
        }
    }

    /// Add the bytes a cleanup pass deleted to the unified counter.
    ///
    /// The total is a sum of on-disk sizes, so it can only exceed `u64::MAX` if
    /// the volume itself could. Saturation keeps that unreachable case from
    /// wrapping, on the same rule the per-entry sums inside the passes follow.
    /// For every reachable input the result is the exact sum.
    pub fn add_deleted_bytes(&self, bytes: u64) {
        add_saturating(&self.deleted_extra_bytes, bytes);
    }

    /// Count one file repaired in place. Saturating, on the same rule as
    /// [`Self::add_deleted_bytes`]: a tally that wraps would read as a
    /// small count again, which no ceiling or report can afford.
    pub fn add_inplace_file(&self) {
        add_saturating(&self.files_inplace, 1);
    }

    /// Count one file repaired through `{path}.tmp`. Saturating, like
    /// [`Self::add_inplace_file`].
    pub fn add_temp_file(&self) {
        add_saturating(&self.files_temp, 1);
    }

    /// Add bytes the repair did not have to write to the kept tally.
    /// Saturating, like [`Self::add_deleted_bytes`].
    pub fn add_kept_bytes(&self, bytes: u64) {
        add_saturating(&self.kept_bytes, bytes);
    }

    /// Count one chunk supplied from the staging store and add its
    /// compressed bytes. Saturating, like [`Self::add_deleted_bytes`], so a
    /// tally can never wrap back to a small figure.
    pub fn add_staged_hit(&self, compressed: u64) {
        self.add_staged_hits(1, compressed);
    }

    /// Count `count` chunks supplied from the staging store and add their
    /// compressed bytes, saturating like [`Self::add_staged_hit`]. The fold
    /// sites settle a whole file's staged chunks at once (a file may have
    /// supplied several), which is the same tally with the count batched.
    pub fn add_staged_hits(&self, count: u64, compressed: u64) {
        add_saturating(&self.staged_hits, count);
        add_saturating(&self.staged_bytes, compressed);
    }

    /// Add staged bytes without counting a hit: the stage-only executor's
    /// tally (present and fetched blobs both contribute bytes, neither is a
    /// consumption hit).
    pub fn add_staged_bytes(&self, compressed: u64) {
        add_saturating(&self.staged_bytes, compressed);
    }

    /// Publish the check's damaged-chunk tally, then mark it measured.
    ///
    /// The store order is the point: a reader that observes the measured flag
    /// through [`Summary::check_damaged_chunks`] also observes the tally it
    /// publishes.
    pub fn publish_check_damaged_chunks(&self, chunks: u64) {
        self.check_damaged_chunks.store(chunks, Ordering::Relaxed);
        self.check_damaged_chunks_measured
            .store(true, Ordering::Release);
    }

    /// The chunks the check phase found wrong, or `None` when the check has
    /// not run.
    ///
    /// The raw `check_damaged_chunks` counter is zero both before the check
    /// and after a clean one; this accessor tells those apart. A measured zero
    /// does not by itself mean the run was clean: a check that reads the
    /// digests itself cannot locate the bad chunks, so a damaged file found
    /// that way contributes nothing here.
    pub fn check_damaged_chunks(&self) -> Option<u64> {
        self.check_damaged_chunks_measured
            .load(Ordering::Acquire)
            .then(|| self.check_damaged_chunks.load(Ordering::Relaxed))
    }
}

/// The **conditional** `SUMMARY` keys — see
/// `docs/girpr/scope-limitations.md`, `SUMMARY` additions.
///
/// Every one is emitted *only* when its flag is active — the same discipline
/// `girsync` used for `identical=N`: an unflagged run's output is byte-identical
/// to a run that never passes the flags at all. That is what keeps the machine
/// contract non-breaking when this surface grows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SummaryFlags {
    /// Any resource ceiling active (`--max-files`, `--max-download-bytes`, …).
    pub limited: bool,
    /// Any path scope active (`--include` / `--exclude`).
    pub scoped: bool,
    /// `--max-download-bytes`'s estimate for the (filtered) plan.
    pub plan_download_bytes: Option<u64>,
    /// The bytes that crossed the wire — the **live** download figure.
    ///
    /// Emitted only when `--max-download-bytes` is active, beside the settled
    /// `download_bytes`: the two are the same quantity in the happy path and
    /// differ exactly when the transport misbehaved, and a reader who has only
    /// one of them cannot tell a clean run from a lucky one.
    pub download_bytes_spent: Option<u64>,
    /// Bytes written into the install, when `--max-write-bytes` is active.
    pub write_bytes: Option<u64>,
    /// The bytes that landed in the install — the **live** write figure.
    ///
    /// Emitted only when `--max-write-bytes` is active, beside the settled
    /// `write_bytes`: the live one is what the ceiling bounds (the disk the
    /// run took), the settled one is what the install needed.
    pub write_bytes_spent: Option<u64>,
    /// Whether the **local** build's manifests loaded (`getBuild(local)`).
    /// `None` when no local version was known, so the key is absent on a fresh
    /// install and on a run that never had a version to look up.
    ///
    /// This is the one degradation that is otherwise invisible and yet changes
    /// the numbers: with no local manifest the reuse map is empty, so every
    /// chunk downloads, `download_bytes` rises, and `est_download_bytes` rises
    /// with it — while the run still exits `0`. A run that reused 8 chunks and
    /// fetched 2 would otherwise look exactly like one that fetched all 10. The
    /// fallback itself is correct (a tag the server no longer serves must cost
    /// more bytes, never give a wrong result); this key just makes the
    /// degradation assertable by a machine consumer instead of discoverable only
    /// by reading a `warn` line.
    pub local_manifest: Option<&'static str>,
    /// What a **runtime** hard stop cut short, vs a pre-flight refusal which
    /// wrote nothing at all.
    ///
    /// The value is the **flag** that bound — `--max-download-bytes`,
    /// `--max-write-bytes`, `--max-delete-bytes` — rather than a vocabulary
    /// word: it is self-describing, it scales with the number of ceilings, and
    /// it is the shape a script already has to write.
    pub stopped: Option<&'static str>,
    /// `config.ini` was deliberately not bumped, because a scoped (or
    /// `--purge-only`) run has deliberately not put the bytes in place.
    pub config_bumped_zero: bool,
    /// `--repair-mode`: the mode the user asked for, and with it the
    /// numbers that say which paths the run used. Emitted **only** when the
    /// flag was passed — the same discipline every other conditional key
    /// follows.
    ///
    /// The four keys travel together because they answer one question: "how
    /// did this run touch the disk?". `repair_mode` says what was asked
    /// for, `inplace` and `temp` say what actually happened, and
    /// `kept_bytes` says how many bytes did not have to be written at all.
    pub repair_mode: Option<&'static str>,
    /// Files repaired in place.
    pub files_inplace: Option<u64>,
    /// Files repaired through `{path}.tmp`.
    pub files_temp: Option<u64>,
    /// Bytes the repair did not rewrite: in-place ranges that were already
    /// correct, plus a resumed, not-yet-verified `{path}.tmp` prefix.
    ///
    /// The complement of the **settled** writes: see
    /// [`Summary::kept_bytes`].
    pub kept_bytes: Option<u64>,
    /// The peak staged payload — the most RAM that was staged at once.
    /// Emitted only when `--max-ram-bytes` was passed.
    pub ram_bytes: Option<u64>,
    /// The chunks that are wrong where they belong, over the whole plan.
    /// Emitted only when `--scan` was passed: without the scan nobody knows
    /// which chunks are damaged, only which files are.
    pub damaged_chunks: Option<u64>,
    /// Walk/metadata failures that made the purge candidate list incomplete,
    /// so its `total_bytes` is only a lower bound. Emitted only when non-zero,
    /// independent of any ceiling: a failed stat is reportable whether or not
    /// `--max-delete-bytes` was asked for.
    pub purge_errors: Option<u64>,
    /// On-disk paths (files and directories) the active scope hid from the
    /// purge walk, so they were deliberately left in place. A count of paths,
    /// not bytes. Emitted only when non-zero.
    pub purge_hidden: Option<u64>,
    /// `--with-persistent`: what the persistent tier did. One of
    /// `published` · `suppressed` · `listed` · `skipped` · `failed`.
    /// Absent on an unflagged run, like every key below.
    pub persistent: Option<&'static str>,
    /// Planned persistent assets, after the path scope was applied.
    pub persistent_files: Option<u64>,
    /// Persistent assets repaired this run: downloaded, passed their
    /// digest gate and put down — at the target, or at the verified temp
    /// sibling when the target could not be opened. Already-intact assets
    /// are skipped and not counted, though their digest check passed.
    pub persistent_repaired: Option<u64>,
    /// Persistent work that failed this run: assets in a repair run (plus a
    /// failed prerequisite barrier), and every bad asset, mirror and marker
    /// in a check-only run.
    pub persistent_failed: Option<u64>,
    /// `omitted` only when `res_versions_streaming` was absent, so no
    /// `base_res_version_hash` marker could be rendered.
    pub persistent_base_hash: Option<&'static str>,
    /// What a fast-resume session did with its state record: `written`,
    /// `reused`, `updated`, or `discarded` for a whole-record roll. Absent on
    /// an unflagged run.
    pub resume_state: Option<&'static str>,
    /// Files whose recorded verification still held, so no bytes were read
    /// for them again. Absent on an unflagged run.
    pub resume_skipped: Option<u64>,
    /// Chunks supplied from the staging store this run (gate-passed).
    /// Absent unless `--staging-dir` was configured (and, for stage-only
    /// runs, the hits half stays absent — only bytes are tallied).
    pub staged_hits: Option<u64>,
    /// Compressed bytes supplied from / staged into the store this run.
    /// Absent unless `--staging-dir` was configured.
    pub staged_bytes: Option<u64>,
    /// Files skipped unread by `--update`'s trust rule. Absent unless
    /// `--update` was passed.
    pub trusted: Option<u64>,
    /// Planned sizes of the trusted-skipped files, summed saturatingly.
    /// Absent unless `--update` was passed.
    pub trusted_bytes: Option<u64>,
}

/// One conditional `SUMMARY` entry.
///
/// A [`Record`] field rather than a second rendering: appending to the record
/// puts the key on the text line and into the JSON object in the same step, so
/// the conditional tail cannot be extended on one plane and forgotten on the
/// other.
#[derive(Debug, Clone, Copy)]
pub enum Extra {
    Num(&'static str, u64),
    Word(&'static str, &'static str),
}

impl Extra {
    /// Only the rendering paths are used in production; `key` exists so a test
    /// can assert the fixed order of the conditional tail.
    #[cfg(test)]
    pub(crate) fn key(&self) -> &'static str {
        match self {
            Extra::Num(k, _) | Extra::Word(k, _) => k,
        }
    }

    pub(crate) fn put(self, rec: Record) -> Record {
        match self {
            Extra::Num(k, v) => rec.put(k, v),
            Extra::Word(k, v) => rec.put(k, v),
        }
    }
}

/// The conditional tail under construction.
///
/// The push order is the order the `SUMMARY` line prints — a contract — so it
/// is written down once, in [`conditional_extras`], with the `Extra` variant
/// noise left to these two methods.
#[derive(Default)]
struct Extras(Vec<Extra>);

impl Extras {
    fn num(&mut self, key: &'static str, value: u64) {
        self.0.push(Extra::Num(key, value));
    }

    fn word(&mut self, key: &'static str, value: &'static str) {
        self.0.push(Extra::Word(key, value));
    }
}

/// The conditional tail of a `SUMMARY`, in a fixed order so two runs' lines
/// diff cleanly. Empty (and therefore invisible) on an unflagged run.
pub(crate) fn conditional_extras(sum: &Summary) -> Vec<Extra> {
    let f = &sum.flags;
    let mut out = Extras::default();
    if f.limited {
        out.num("limited", 1);
    }
    if f.scoped {
        out.num("scoped", 1);
    }
    if f.scoped || f.config_bumped_zero {
        // A scoped (or `--purge-only`) run deliberately did not put the bytes
        // in place, so it does not advance config.ini. Emitted as a key
        // rather than left to be discovered by reading the file.
        out.num("config_bumped", 0);
    }
    if f.limited || f.scoped {
        out.num("plan_files", sum.plan_file_count);
    }
    if let Some(n) = f.plan_download_bytes {
        out.num("plan_download_bytes", n);
    }
    // The spent figure comes before the settled one it belongs to: the pair
    // is one story, and the order says "what it spent, what it got".
    if let Some(n) = f.download_bytes_spent {
        out.num("download_bytes_spent", n);
    }
    if let Some(n) = f.write_bytes {
        out.num("write_bytes", n);
    }
    if let Some(n) = f.write_bytes_spent {
        out.num("write_bytes_spent", n);
    }
    // The repair-mode group: what was asked for, what happened, and how
    // many bytes did not have to be written.
    if let Some(mode) = f.repair_mode {
        out.word("repair_mode", mode);
        out.num("inplace", f.files_inplace.unwrap_or(0));
        out.num("temp", f.files_temp.unwrap_or(0));
        out.num("kept_bytes", f.kept_bytes.unwrap_or(0));
    }
    if let Some(n) = f.ram_bytes {
        out.num("ram_bytes", n);
    }
    if let Some(n) = f.damaged_chunks {
        out.num("damaged_chunks", n);
    }
    // Purge diagnostics: facts about the walk, not verdicts about it. Kept
    // next to the other fact key (`local_manifest`) and absent on a clean or
    // unpurged run, which keeps the tail byte-identical in those cases.
    if let Some(n) = f.purge_errors {
        out.num("purge_errors", n);
    }
    if let Some(n) = f.purge_hidden {
        out.num("purge_hidden", n);
    }
    if let Some(s) = f.stopped {
        out.word("stopped", s);
    }
    // Last: this is a fact about the run, not a verdict about it, and it is the
    // key a reader needs in order to trust the two byte counts above it.
    if let Some(s) = f.local_manifest {
        out.word("local_manifest", s);
    }
    // The persistent group is appended next to the last pre-existing key, so
    // an unflagged run's tail ends exactly where it always did. Every member
    // is `None` unless `--with-persistent` was passed.
    if let Some(s) = f.persistent {
        out.word("persistent", s);
    }
    if let Some(n) = f.persistent_files {
        out.num("persistent_files", n);
    }
    if let Some(n) = f.persistent_repaired {
        out.num("persistent_repaired", n);
    }
    if let Some(n) = f.persistent_failed {
        out.num("persistent_failed", n);
    }
    if let Some(s) = f.persistent_base_hash {
        out.word("persistent_base_hash", s);
    }
    // The resume keys are appended after the persistent group: like it, they
    // are flag-only, so an unflagged run's tail ends exactly where it always
    // did.
    if let Some(s) = f.resume_state {
        out.word("resume_state", s);
    }
    if let Some(n) = f.resume_skipped {
        out.num("resume_skipped", n);
    }
    // The staging/update keys are appended after the resume group, in this
    // order: staged hits/bytes first (the store's own account), then the
    // `--update` trust pair. Each is `Some`-only, so an unflagged run's
    // tail ends exactly where it always did.
    if let Some(n) = f.staged_hits {
        out.num("staged_hits", n);
    }
    if let Some(n) = f.staged_bytes {
        out.num("staged_bytes", n);
    }
    if let Some(n) = f.trusted {
        out.num("trusted", n);
    }
    if let Some(n) = f.trusted_bytes {
        out.num("trusted_bytes", n);
    }
    out.0
}
