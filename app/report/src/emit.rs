//! The one writer for the run's stdout data plane.
//!
//! The record order is fixed: `REPORT` once the metadata is known, `PLAN` when
//! the run asked for it, zero or more `PROGRESS` ticks from the phase's single
//! [`ProgressGuard`], and `SUMMARY` last, emitted once by the caller after
//! the consuming pipeline's `run` returns. No phase emits `SUMMARY`.
//!
//! Ownership rule: a phase that has long-running work starts **one**
//! [`ProgressGuard`] for its shared [`Summary`] and drops it when the phase
//! returns. The ticker is the only `PROGRESS` producer; per-file loops and
//! blocking tasks update counters but never emit. That is what keeps two
//! tickers from interleaving into the same stream.
//!
//! [`emit`] is the only writer. Its policy for every record: render once,
//! mirror the rendered line to the log and write stdout through the shared
//! sink, never panic, and never change the exit code.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use girpr_audio_language::AudioCode;

use super::record::{OutputFormat, PROGRESS_INTERVAL_SECS, Record};
use super::summary::{Summary, conditional_extras};

// The writer tests name the newline-appending writer directly; `emit` uses the
// sink built on it. The re-export exists only for those tests.
#[cfg(test)]
pub(super) use girpr_report_core::write_line;
use girpr_report_core::write_record_line;

/// Emit one record to **both** stdout and the log in the run's chosen plane, so
/// unattended runs keep it regardless of which stream is captured.
///
/// The log carries the rendered line as a `tracing` event message rather than
/// the record, so both streams carry the same data plane. The file layer's
/// text formatter prefixes each event (timestamp, level, target), so a
/// log-file line is not byte-identical to the stdout line and a JSON-mode log
/// file is not a bare NDJSON stream; only stdout is.
/// NOTE(design-intent): the dual emission is deliberate (automation contract,
/// see `docs/girpr/machine-contracts.md`, record stream).
pub fn emit(record: &Record, format: OutputFormat) {
    let line = record.render(format);
    // The log mirror is written first: a consumer that closed stdout must not
    // also cost the run its record in the log. The shared sink does both in one
    // step; the broken-pipe policy stays here, where this binary's contract
    // lives.
    match write_record_line(&mut std::io::stdout().lock(), &line, |line| {
        tracing::info!("{line}");
    }) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            tracing::debug!("stdout closed: {e}");
        }
        Err(e) => tracing::warn!("stdout write failed ({:?}): {e}", e.kind()),
    }
}

/// The `PROGRESS` snapshot: where the run is, without touching the disk.
///
/// `total` is the one all-in [`Summary::total`], the same figure `SUMMARY`
/// reports. Persistent units share the global counters, so their work is in
/// the denominator too; `plan_files` alone stays base-only. An unflagged run
/// therefore keeps a byte-identical `PROGRESS` line.
pub fn progress_record(sum: &Summary) -> Record {
    // One load of the triple, and `done` derived from those very values:
    // reloading through `done()` under concurrent ticks could print a
    // `done` that is not the sum of the three counters on the same line.
    let skipped = sum.files_skipped.load(Ordering::Relaxed);
    let repaired = sum.files_repaired.load(Ordering::Relaxed);
    let failed = sum.files_failed.load(Ordering::Relaxed);
    let done = skipped.saturating_add(repaired).saturating_add(failed);
    let dl = sum.download.settled();
    Record::keyed("PROGRESS")
        .put("done", done)
        .put("total", sum.total)
        .put("skipped", skipped)
        .put("repaired", repaired)
        .put("failed", failed)
        .put("download_bytes", dl)
}

/// Emit the current progress snapshot.
pub fn emit_progress(sum: &Summary, format: OutputFormat) {
    emit(&progress_record(sum), format);
}

/// Owns a phase's `PROGRESS` ticker for as long as the phase runs.
///
/// A phase with long-running work starts exactly one guard for its shared
/// counters and drops it on the way out (including an early return or a
/// panic): dropping stops the ticker, so no later phase can inherit a running
/// stream. It is an RAII handle rather than a global because two live guards
/// would otherwise be two silent tickers.
pub struct ProgressGuard {
    task: tokio::task::JoinHandle<()>,
}

impl ProgressGuard {
    /// Start the ticker for a phase whose counters `sum` holds.
    pub fn start(sum: Arc<Summary>, format: OutputFormat) -> Self {
        Self::spawn(sum, format, Duration::from_secs(PROGRESS_INTERVAL_SECS))
    }

    /// The same ticker at a shorter interval, for the start/stop tests.
    #[cfg(test)]
    pub fn start_with_interval(
        sum: Arc<Summary>,
        format: OutputFormat,
        interval: Duration,
    ) -> Self {
        Self::spawn(sum, format, interval)
    }

    fn spawn(sum: Arc<Summary>, format: OutputFormat, interval: Duration) -> Self {
        let task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            // The first tick fires immediately; skip it so a phase only reports
            // after a full interval has passed.
            ticker.tick().await;
            loop {
                ticker.tick().await;
                emit_progress(&sum, format);
            }
        });
        Self { task }
    }
}

impl Drop for ProgressGuard {
    fn drop(&mut self) {
        // Abort, do not await: the ticker spends its life asleep between ticks,
        // and joining it would block the runtime for up to a whole interval.
        self.task.abort();
    }
}

/// The provenance fields of the one-time begin report.
///
/// The field order is the report's field order: the caller names every value
/// once, and the formatter turns the group into the `REPORT` record.
/// [`report_record`] is the only reader.
///
/// The API-derived values are borrowed as scalars rather than as the HYP
/// DTOs that carry them. That is the seam between the two planes: the report
/// plane renders whatever the caller extracts and does not depend on the
/// fetch crate or the shape of its DTOs. The rendered bytes are unchanged.
///
/// The fields are public because the pipeline that constructs this value lives
/// in the consuming crate; the value stays a thin borrowed view, so no field
/// order or value vocabulary leaks into `girpr-fetch`.
pub struct ReportProvenance<'a> {
    /// The on-disk `config.ini` version, or `None` when absent.
    pub local_version: &'a Option<String>,
    /// The version the run is moving to.
    pub latest_version: &'a str,
    /// The game/business channel.
    pub biz: &'a str,
    /// The launcher's executable name (`GameConfig::exe_file_name`).
    pub exe_file_name: &'a str,
    /// The launcher's default download mode (`GameConfig::default_download_mode`).
    pub default_download_mode: &'a str,
    /// The selected branch (`GameBranchPackage::branch`).
    pub branch: &'a str,
    /// The selected package id (`GameBranchPackage::package_id`).
    pub package_id: &'a str,
    /// The target build id (`ChunkBuild::build_id`).
    pub build_id: &'a str,
    /// The branch's declared diff tags (`GameBranchPackage::diff_tags`).
    pub diff_tags: &'a [String],
    /// The effective audio language set.
    pub audio_langs: &'a HashSet<AudioCode>,
}

/// The one-time begin report, written right after the metadata calls. Parsers
/// get it before any repair starts: `local_version` is the on-disk `config.ini`
/// value (`none` when absent), `latest_version` is the "will be updated to" tag;
/// the rest come from the HYP/Sophon APIs, not from config. `audio_langs`
/// is the effective set.
///
/// Provenance: Starward `GameConfigService.SetGameConfigIniAsync`
/// (lines 75-98 of
/// `reference-projects/Starward-next/src/Starward.GameInstall/GameConfigService.cs`
/// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`),
/// the same field set the launcher shows the user before installing.
/// `docs/girpr/repair-findings-and-verdict.md` §3 owns that `config.ini`
/// provenance claim.
pub fn report_record(provenance: &ReportProvenance<'_>) -> Record {
    // A code's ordering is its spelling's, so the sorted join spells the
    // same `audio_langs` value a sorted set of strings did.
    let mut langs: Vec<&AudioCode> = provenance.audio_langs.iter().collect();
    langs.sort();
    let audio_joined: Vec<&str> = langs.iter().map(|s| s.as_str()).collect();
    let local = provenance.local_version.as_deref().unwrap_or("none");
    Record::keyed("REPORT")
        .put("local_version", local)
        .put("latest_version", provenance.latest_version)
        .put("biz", provenance.biz)
        .put("exe", provenance.exe_file_name)
        .put("download_mode", provenance.default_download_mode)
        .put("branch", provenance.branch)
        .put("package_id", provenance.package_id)
        .put("build_id", provenance.build_id)
        .put("audio_langs", audio_joined.join(","))
        .put("diff_tags", provenance.diff_tags.join(","))
}

/// The final `SUMMARY`, ending every non-fatal run.
///
/// A fatal failure is the exception: the caller prints `FATAL` instead and
/// emits no `SUMMARY`, so this record is absent from that run's stream.
///
/// Trailing conditional keys (`limited`, `scoped`, `config_bumped`,
/// `plan_files`, …) are appended only when their flag is
/// active, so an unflagged run's line is byte-identical to a run that passes no
/// flags at all.
pub fn summary_record(sum: &Summary, exit: i32) -> Record {
    let skipped = sum.files_skipped.load(Ordering::Relaxed);
    let repaired = sum.files_repaired.load(Ordering::Relaxed);
    let failed = sum.files_failed.load(Ordering::Relaxed);
    let dl = sum.download.settled();
    let del = sum.deleted_extra_bytes.load(Ordering::Relaxed);
    let base = Record::keyed("SUMMARY")
        .put("total", sum.total)
        .put("skipped", skipped)
        .put("repaired", repaired)
        .put("failed", failed)
        .put("download_bytes", dl)
        .put("deleted_extra_bytes", del)
        .put("exit", exit);
    conditional_extras(sum)
        .into_iter()
        .fold(base, |rec, extra| extra.put(rec))
}
