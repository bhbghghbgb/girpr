//! `--check-only` verification leaves: verify planned files and report damage,
//! write nothing (docs/02 step 6.5). The production entry is the unit executor
//! in [`super::super::jobs`], which drives `check_one`, `record_check`,
//! `report_check_failure` and `verify_persistent` in plan order.
//!
//! This path answers "is my install intact?" without touching it: no
//! `config.ini` bump, no purge, no `*_tmp` sweep, no audio scan write.
//!
//! **With `--scan`, this answers the plan's question, not a fresh one.** The
//! plan-phase scan already read every file once, so the check reuses those
//! verdicts instead of hashing again — that is what makes `--check-only --scan`
//! a single read of the install. Presence and length are still re-stat'd
//! against the current disk, but the digest is the scan's: a same-length
//! content change *after* the scan is deliberately not re-hashed and can be
//! reported intact. An operator who needs an answer about the current bytes
//! must run `--check-only` without `--scan`.
//!
//! The exit status is [`RunExit::Success`](crate::RunExit::Success) when clean
//! and [`RunExit::CheckFailed`](crate::RunExit::CheckFailed) when any file
//! fails size, MD5, or is unreadable. A check task that panics is a run failure
//! ([`RunExit::Write`](crate::RunExit::Write)), not a damage verdict: the file
//! was not shown to be bad, the verifier itself broke.
//!
//! `files_skipped` counts verified-clean files and `files_failed` counts damaged
//! ones, so the `SUMMARY`/`PROGRESS` counters read the same as a repair run.

use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::Ordering;

use crate::report::{Outcome, Summary};
use crate::util;

use crate::repair::persistent::{self, PersistentState};
use girpr_chunk_cost::nonneg;
use girpr_chunk_verify::{Verdict, WholeFileVerdict, verify_whole_file};
use girpr_fetch::persistent::{hotfix_is_intact, verify_manifest_bytes};
use girpr_persistent_plan::PersistentRow;
use girpr_repair_plan::PlannedFile;

// The whole-plan verifier below is now exercised only by this module's tests:
// production check-only runs through the shared unit executor in `jobs.rs`,
// which calls `check_one` and the warning fold helpers directly. Keeping the
// phase's own timer and ticker test-only is what guarantees the executor owns
// the one ticker a check run has.
#[cfg(test)]
use crate::config::RunFailure;
#[cfg(test)]
use crate::repair::scan::ScanReport;
#[cfg(test)]
use crate::report;
#[cfg(test)]
use futures_util::StreamExt;
#[cfg(test)]
use girpr_repair_plan::{FileId, RepairPlan};
#[cfg(test)]
use std::sync::Arc;

/// Verify the whole plan; returns the number of damaged files.
///
/// Test-only now: production check-only drives `check_one` through the unit
/// executor in `super::super::jobs`, which calls the same leaf and the same
/// warning/counter helpers below. This adapter stays for the phase's tests.
///
/// When the run carried a `--scan`, the scan's verdicts are used instead of
/// reading the files again: the scan already read them, and the answer it
/// carries is the same one. That is what makes `--check-only --scan` a
/// single read of the install.
///
/// The verdict here is the one the *plan-phase scan* produced, not a fresh
/// read. Presence and length are checked against the disk; the digest is not
/// re-hashed. A content change that keeps the length after the scan is
/// therefore reported with the scan's digest and may yield a clean result.
/// This is intentional — `--check-only --scan` answers the plan's question in
/// one read. A fresh check of the current bytes must omit `--scan`.
///
/// The checks are blocking filesystem reads, so each file is checked on the
/// blocking pool and `jobs` bounds how many run at once. The results are folded
/// in plan order even when the tasks finish out of order, so the failure log
/// and the counters stay deterministic.
#[cfg(test)]
pub async fn verify_plan(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    plan: Arc<RepairPlan>,
    summary: Arc<Summary>,
    output: report::OutputFormat,
    scan: Option<Arc<ScanReport>>,
    jobs: usize,
) -> Result<u64, RunFailure> {
    verify_plan_with(
        game_dir, root, plan, summary, output, scan, jobs, None, check_one,
    )
    .await
}

/// The body of [`verify_plan`], with the per-file check injectable for tests.
///
/// `folded` receives the number of outcomes folded so far, once per completion.
/// Most tests pass `None`; the live-progress test uses it to wait for a specific
/// fold instead of polling the counters.
#[cfg(test)]
#[allow(clippy::too_many_arguments)] // the phase's inputs are one run's shared context
async fn verify_plan_with<F>(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    plan: Arc<RepairPlan>,
    summary: Arc<Summary>,
    output: report::OutputFormat,
    scan: Option<Arc<ScanReport>>,
    jobs: usize,
    folded: Option<std::sync::mpsc::Sender<usize>>,
    check: F,
) -> Result<u64, RunFailure>
where
    F: for<'a> Fn(&PlannedFile, &anyhow::Result<PathBuf>, DigestSource<'a>) -> CheckOutcome
        + Send
        + Sync
        + 'static,
{
    let timer = crate::phase::PhaseTimer::start("check");
    // One progress owner for the phase: the ticker reads the counters below as
    // they are folded. Dropping the guard on return stops it, so the check-only
    // path never leaves a ticker behind.
    let _progress = report::ProgressGuard::start(Arc::clone(&summary), output);
    // The install root is resolved once here, not once per file, and shared by
    // the blocking tasks. `None` keeps the per-file `contained_join` fallback.
    let root: Option<Arc<util::PathRoot>> = root.cloned().map(Arc::new);
    let game_dir = game_dir.to_path_buf();
    let check = Arc::new(check);
    let mut outcomes: Vec<(usize, CheckOutcome)> = Vec::with_capacity(plan.len());
    // The window comes from the shared leaf; this phase keeps its own failure
    // policy: a broken verifier is a fatal run failure, never a damage verdict.
    let mut checks = girpr_async_join::join_iter(
        0..plan.len(),
        jobs,
        girpr_async_join::Wording::new("check", girpr_async_join::DEFAULT_FALLBACK),
        |idx| {
            let plan = Arc::clone(&plan);
            let game_dir = game_dir.clone();
            let root = root.clone();
            let scan = scan.clone();
            let check = Arc::clone(&check);
            async move {
                // Raw `spawn_blocking` is enough here: the closure only reads
                // and returns a `CheckOutcome`, and every `CHECK fail` line is
                // emitted by the ordered fold below, on the caller's thread. A
                // closure that logged per file would need
                // `spawn_blocking_traced` to carry a scoped dispatcher.
                let result = tokio::task::spawn_blocking(move || {
                    let f = &plan.files()[idx];
                    // Resolve once. A containment failure is a *diagnostic*:
                    // `build_plan` already refused an escaping rel, so this is
                    // defence in depth, and it must not be mislabelled as a
                    // size mismatch (which is what `.ok()` did here). The run's
                    // cached root saves the per-file base resolution when it has
                    // one; `None` keeps the old `contained_join` fallback.
                    let path = root.map_or_else(
                        || util::contained_join(&game_dir, &f.rel),
                        |root| root.join_validated(&f.rel),
                    );
                    match scan.as_deref().and_then(|s| s.get(&plan, FileId::new(idx))) {
                        Some(v) => check(f, &path, DigestSource::Scanned(v)),
                        None => check(f, &path, DigestSource::Read),
                    }
                })
                .await;
                (idx, result)
            }
        },
    );
    // Fold each finished task into the live counters immediately. The ordered
    // pass below still owns the failure log, so its order stays deterministic.
    while let Some((idx, result)) = checks.next().await {
        match result {
            Ok(outcome) => {
                record_check(&summary, &outcome);
                outcomes.push((idx, outcome));
                if let Some(tx) = &folded {
                    // The count, not a bare ping: a waiter can tell which
                    // completion it observed.
                    let _ = tx.send(outcomes.len());
                }
            }
            Err(girpr_async_join::JoinOutcome::Failed(e)) => {
                // A panicked or cancelled task is a bug, not a damage verdict:
                // the file was never shown to be bad. Report the same run
                // failure class the purge tasks use instead of folding it into
                // `RunExit::CheckFailed`.
                //
                // Returning drops the stream, so no further file starts. A
                // check already running on the blocking pool cannot be
                // cancelled: it finishes its read before releasing the thread.
                // That tail is bounded by `jobs` reads, and it affects only
                // teardown — the output and exit class above are already
                // decided. Cutting it short would need a cancellation check
                // threaded through the read itself, which is a wider change
                // than this failure path justifies.
                return Err(RunFailure::write(anyhow::anyhow!("check task failed: {e}")));
            }
            Err(girpr_async_join::JoinOutcome::Lost { why }) => {
                // The leaf recovered the payload; the same fatal class applies
                // when a future never reported at all.
                let why = why.unwrap_or_else(|| "the check task did not report".to_string());
                return Err(RunFailure::write(anyhow::anyhow!(
                    "check task failed: {why}"
                )));
            }
        }
    }
    outcomes.sort_by_key(|(idx, _)| *idx);

    let mut bad = 0u64;
    let mut damaged_chunks = 0u64;
    for (idx, outcome) in outcomes {
        let f = &plan.files()[idx];
        if !outcome.ok {
            bad += 1;
            damaged_chunks += outcome.damaged_chunks.unwrap_or(0);
            report_check_failure(f, &outcome);
        }
    }
    // Keep the check's own damaged-chunk tally on the summary for callers that
    // need it, but leave the emitted `damaged_chunks` key alone: that key is
    // the plan-phase scan's figure and its presence is part of the output
    // contract. Publishing after the tally is what tells a clean check
    // (measured, zero) apart from a check that never ran.
    summary.publish_check_damaged_chunks(damaged_chunks);
    tracing::info!(
        phase = % "check",
        duration_ms = timer.elapsed_ms(),
        "check-only: total={} bad={} damaged_chunks={}",
        plan.len(),
        bad,
        damaged_chunks
    );
    timer.disarm();
    Ok(bad)
}

/// Fold one finished check into the phase counters as soon as it completes, so
/// the ticker's `done` tracks the pass instead of waiting for the ordered fold.
///
/// Shared with the unit executor: counters move on completion there too, so the
/// executor's one ticker sees the same live figures the check path always used.
pub(in crate::repair) fn record_check(summary: &Summary, outcome: &CheckOutcome) {
    if outcome.ok {
        summary.tick_outcome(Outcome::Skipped);
    } else {
        summary.tick_outcome(Outcome::Failed);
    }
}

/// Emit one `CHECK fail` line, with exactly the message and fields the phase
/// has always used.
///
/// The executor folds counters in completion order but emits warnings in unit
/// input order. Both call sites go through this one warn site so the two planes
/// cannot drift: the message text, the field names and the optional fields are
/// defined here alone.
pub(in crate::repair) fn report_check_failure(f: &PlannedFile, outcome: &CheckOutcome) {
    if outcome.ok {
        return;
    }
    // The one warn site: every failure shape is logged here, in the same
    // fields as before the branches were merged.
    if let Some(failure) = &outcome.failure {
        match failure {
            CheckFailure::PathEscaped(e) => {
                tracing::warn!(
                    file = %f.rel,
                    error = %e,
                    "CHECK fail: path escapes the game dir"
                );
            }
            CheckFailure::Unreadable(e) => {
                tracing::warn!(file = %f.rel, error = %e, "CHECK fail: unreadable");
            }
            CheckFailure::Absent => {
                tracing::warn!(file = %f.rel, expect_size = f.size, actual_size = ?Option::<u64>::None, "CHECK fail: size");
            }
            CheckFailure::Size(n) => {
                tracing::warn!(file = %f.rel, expect_size = f.size, actual_size = ?Some(n), "CHECK fail: size");
            }
            CheckFailure::Md5 {
                actual,
                damaged_chunks: Some(n),
            } => {
                tracing::warn!(
                    file = %f.rel,
                    expect_md5 = %f.md5,
                    actual_md5 = %actual,
                    damaged_chunks = *n,
                    "CHECK fail: md5"
                );
            }
            CheckFailure::Md5 {
                actual,
                damaged_chunks: None,
            } => {
                tracing::warn!(file = %f.rel, expect_md5 = %f.md5, actual_md5 = %actual, "CHECK fail: md5");
            }
            CheckFailure::Read(e) => {
                tracing::warn!(file = %f.rel, "CHECK fail: unreadable: {e}");
            }
            #[cfg(test)]
            CheckFailure::TestGateExpired(why) => {
                tracing::warn!(file = %f.rel, "CHECK fail: test double: {why}");
            }
        }
    }
}

/// With `--with-persistent`, "intact" also covers the persistent tier.
///
/// Three independent checks, all read-only and all against the decisions the
/// plan half already made:
/// 1. every asset's size and preferred digest (MD5 or XXH64 when the row has
///    one) via the same `girpr_fetch` gate the execute half uses;
/// 2. every mirror's bytes against the dispatcher's descriptor MD5/size —
///    a truncated or replaced `*_versions_persist` is damage even when the
///    hotfix files themselves are intact;
/// 3. every marker's presence and exact bytes, with the base hash source
///    re-read here so the block is the one publish would write — an omission
///    is expected, not damage.
///
/// Each bad item increments `files_failed` and the returned count, so the
/// caller turns any of them into `RunExit::CheckFailed` (exit 4). A clean item
/// increments `files_skipped`, matching the base check's counters.
pub fn verify_persistent(
    game_dir: &Path,
    exe_file_name: &str,
    state: &PersistentState,
    summary: &Summary,
) -> u64 {
    let mut bad = 0u64;
    // The check must answer about the marker block publish would write, not the one
    // the plan rendered from pre-repair bytes. The same helper post uses
    // re-reads the base hash source here, so check and publish cannot disagree.
    let markers = match persistent::refresh_markers_after_repair(game_dir, exe_file_name, state) {
        Ok((markers, _)) => markers,
        Err(e) => {
            tracing::warn!(
                error = %format!("{e:#}"),
                "CHECK fail: persistent base hash source unreadable"
            );
            summary.tick_outcome(Outcome::Failed);
            return 1;
        }
    };
    for asset in &state.plan.assets {
        let row = PersistentRow {
            remote_name: asset.rel.clone(),
            md5: asset.md5.clone(),
            hash: asset.hash,
            file_size: asset.size,
        };
        let intact = match util::contained_join(game_dir, &asset.rel) {
            Ok(target) => hotfix_is_intact(&row, &target),
            Err(e) => {
                tracing::warn!(
                    file = %asset.rel,
                    error = %format!("{e:#}"),
                    "CHECK fail: persistent path escapes the game dir"
                );
                false
            }
        };
        record_persistent(summary, &mut bad, intact, || {
            tracing::warn!(file = %asset.rel, expect_size = asset.size, "CHECK fail: persistent file");
        });
    }
    for (rel, _) in &state.plan.mirrors {
        let intact = match util::contained_join(game_dir, rel) {
            Ok(target) => match std::fs::read(&target) {
                Ok(bytes) => state
                    .dispatch
                    .manifest_digests
                    .iter()
                    .find(|d| util::clean_rel(&d.mirror_rel).is_ok_and(|r| r == *rel))
                    .is_some_and(|d| verify_manifest_bytes(d, &bytes).is_ok()),
                Err(_) => false,
            },
            Err(e) => {
                tracing::warn!(
                    file = %rel,
                    error = %format!("{e:#}"),
                    "CHECK fail: persistent path escapes the game dir"
                );
                false
            }
        };
        record_persistent(summary, &mut bad, intact, || {
            tracing::warn!(file = %rel, "CHECK fail: persistent mirror");
        });
    }
    for marker in &markers {
        let intact = match util::contained_join(game_dir, &marker.path) {
            Ok(target) => {
                std::fs::read(&target).is_ok_and(|bytes| bytes == marker.value.as_bytes())
            }
            Err(e) => {
                tracing::warn!(
                    file = %marker.path,
                    error = %format!("{e:#}"),
                    "CHECK fail: persistent path escapes the game dir"
                );
                false
            }
        };
        record_persistent(summary, &mut bad, intact, || {
            tracing::warn!(
                file = %marker.path,
                expect_value = %marker.value,
                "CHECK fail: marker"
            );
        });
    }
    bad
}

/// Fold one persistent verdict into the counters, logging the failure through
/// the one call site per item so an absent, damaged and escaping path all read
/// as `CHECK fail` and none is silently skipped.
fn record_persistent(summary: &Summary, bad: &mut u64, intact: bool, warn: impl FnOnce()) {
    if intact {
        summary.tick_outcome(Outcome::Skipped);
    } else {
        *bad += 1;
        summary.tick_outcome(Outcome::Failed);
        warn();
    }
}

/// Where the digest a check compares against the manifest came from.
#[derive(Clone, Copy)]
pub(in crate::repair) enum DigestSource<'a> {
    /// The plan-phase scan already hashed the file; its verdict also knows
    /// which chunks are wrong where they belong. The digest is the scan's,
    /// not a fresh read: a same-length change after the scan is not seen.
    /// Presence and length are still re-checked against the disk.
    Scanned(&'a Verdict),
    /// The check hashes the file itself, and only after the presence and
    /// length checks pass, so an absent or wrongly sized file is never read.
    Read,
}

/// Why one checked file is damaged. Each shape has its own fields, and the
/// caller has the one warn site for all of them.
pub(in crate::repair) enum CheckFailure {
    /// The rel escaped the game dir (defence in depth; `build_plan` already
    /// refused an escaping rel).
    PathEscaped(String),
    /// The presence probe could not stat the file.
    Unreadable(String),
    /// The file is not there.
    Absent,
    /// The file exists with another length.
    Size(u64),
    /// The length matched but the digest did not. `damaged_chunks` is the
    /// scan's count, and `None` when the digest was read here.
    Md5 {
        actual: String,
        damaged_chunks: Option<u64>,
    },
    /// Reading the file for its digest failed.
    Read(String),
    /// Test double only: a deliberate gate wait expired, not a real read
    /// failure. Compiled out of production so it cannot become a verdict.
    #[cfg(test)]
    TestGateExpired(&'static str),
}

/// What checking one planned file found.
pub(in crate::repair) struct CheckOutcome {
    /// The file matched the manifest: present, the declared length, the
    /// declared digest.
    pub(in crate::repair) ok: bool,
    /// The chunks the scan found wrong where they belong, on a scanned
    /// mismatch.
    pub(in crate::repair) damaged_chunks: Option<u64>,
    /// The failure shape, for the caller's one warn site. `None` when `ok`.
    pub(in crate::repair) failure: Option<CheckFailure>,
}

impl CheckOutcome {
    fn clean() -> Self {
        Self {
            ok: true,
            damaged_chunks: None,
            failure: None,
        }
    }

    fn failed(failure: CheckFailure) -> Self {
        let damaged_chunks = match &failure {
            CheckFailure::Md5 { damaged_chunks, .. } => *damaged_chunks,
            _ => None,
        };
        Self {
            ok: false,
            damaged_chunks,
            failure: Some(failure),
        }
    }
}

/// The filesystem reads a check makes.
///
/// Production always uses [`CheckIo::REAL`]. Naming the two reads lets a test
/// hand the real check a failing length read or digest, so the failure shapes
/// a host will not produce on demand are reached through the check itself
/// rather than by injecting its result.
struct CheckIo {
    file_len: fn(&Path) -> util::FileLen,
    md5_file: fn(&Path) -> anyhow::Result<util::Md5>,
}

impl CheckIo {
    /// The reads every production check uses.
    const REAL: Self = Self {
        file_len: util::file_len,
        md5_file: util::md5::md5_file_digest,
    };
}

/// Check one planned file against the manifest.
///
/// Presence and length are checked for both digest sources: the scan is a
/// shortcut for the *read*, not for the "is it there" answer. An absent or
/// unreadable file's scan verdict carries the empty digest, and a legitimate
/// empty file's manifest entry has exactly that digest, so the digest alone
/// cannot tell them apart.
pub(in crate::repair) fn check_one(
    f: &PlannedFile,
    path: &anyhow::Result<PathBuf>,
    digest: DigestSource<'_>,
) -> CheckOutcome {
    check_one_with(f, path, digest, CheckIo::REAL)
}

/// [`check_one`] with its filesystem reads named, for tests that need a read
/// the host cannot be made to fail.
fn check_one_with(
    f: &PlannedFile,
    path: &anyhow::Result<PathBuf>,
    digest: DigestSource<'_>,
    io: CheckIo,
) -> CheckOutcome {
    let path = match path {
        Ok(path) => path,
        Err(e) => {
            return CheckOutcome::failed(CheckFailure::PathEscaped(format!("{e:#}")));
        }
    };
    // A stat that fails for a reason other than absence is a diagnostic, not a
    // presence answer. It stays here: the gate knows only "there" and "not
    // there", and this phase keeps its own wording for the third case.
    let observed_size = match (io.file_len)(path) {
        util::FileLen::Present(n) => Some(n),
        util::FileLen::Unreadable(e) => {
            return CheckOutcome::failed(CheckFailure::Unreadable(e.to_string()));
        }
        util::FileLen::Absent => None,
    };
    // The digest source is injected: the scan's verdict needs no read, while a
    // fresh check hashes only after presence and length pass. Both flow through
    // the one gate; the next action and warning stay in this caller's arms.
    let verdict = match digest {
        DigestSource::Scanned(v) => {
            verify_whole_file(nonneg(f.size), &f.md5, observed_size, || {
                Ok::<_, anyhow::Error>(v.file_md5.to_hex())
            })
        }
        DigestSource::Read => verify_whole_file(nonneg(f.size), &f.md5, observed_size, || {
            (io.md5_file)(path).map(|digest| digest.to_hex())
        }),
    };
    match verdict {
        WholeFileVerdict::Absent => CheckOutcome::failed(CheckFailure::Absent),
        WholeFileVerdict::LengthMismatch { actual, .. } => {
            CheckOutcome::failed(CheckFailure::Size(actual))
        }
        WholeFileVerdict::DigestUnavailable(e) => {
            CheckOutcome::failed(CheckFailure::Read(format!("{e:#}")))
        }
        WholeFileVerdict::DigestMismatch { actual, .. } => {
            let damaged_chunks = match digest {
                DigestSource::Scanned(v) => Some(v.damaged_chunks()),
                DigestSource::Read => None,
            };
            CheckOutcome::failed(CheckFailure::Md5 {
                actual,
                damaged_chunks,
            })
        }
        WholeFileVerdict::Match { .. } => CheckOutcome::clean(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::Md5;
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};
    use tracing::Level;

    /// The live-progress test's whole budget for a stuck gate. The harness
    /// waits and the injected slow check's release wait all measure against one
    /// absolute deadline derived from this, so a gate that never opens fails at
    /// a single known point instead of granting each wait its own fresh
    /// allowance. This bounds how long the test tolerates a broken gate; it is
    /// not a timing assertion, because every wait wakes on its notify.
    const GATE_WAIT: Duration = Duration::from_secs(2);

    /// Time left before `deadline`, or `None` once it has passed. The slow
    /// check's release wait records an expired deadline (no positive time
    /// left) as a failed outcome; the two harness waits collapse it to a zero
    /// timeout because they only need to wake, and the assertion that follows
    /// reports the shared deadline.
    fn before(deadline: Instant) -> Option<Duration> {
        deadline.checked_duration_since(Instant::now())
    }

    /// A passed deadline means the wait that uses this expires immediately.
    fn remaining_or_zero(deadline: Instant) -> Duration {
        before(deadline).unwrap_or_default()
    }

    fn planned(rel: &str, size: i64, md5: &str) -> PlannedFile {
        PlannedFile {
            rel: rel.into(),
            size,
            md5: md5.into(),
            url_prefix: Arc::from(""),
            chunks: Vec::new(),
        }
    }

    fn plan_of(files: Vec<PlannedFile>) -> RepairPlan {
        RepairPlan::from_files("9.9", files)
    }

    fn verdict(file_md5: &str, dest_ok: Vec<bool>) -> Verdict {
        Verdict {
            file_md5: Md5::parse_hex(file_md5).unwrap(),
            dest_ok,
            source_ok: Vec::new(),
            file_len: 0,
            modified: None,
        }
    }

    /// The documented `level` field of a captured JSON record.
    ///
    /// The JSON subscriber writes the level as its own named field, so there is
    /// no rendered prefix to scan and no bare number that could be mistaken for
    /// a level.
    fn logged_level(record: &Value) -> Result<Level, String> {
        let name = record["level"]
            .as_str()
            .ok_or_else(|| format!("captured record has no string `level`: {record}"))?;
        name.parse()
            .map_err(|_| format!("captured record has an unknown `level` {name:?}"))
    }

    /// The documented `message` field of a captured JSON record.
    fn logged_message(record: &Value) -> Result<&str, String> {
        record["message"]
            .as_str()
            .ok_or_else(|| format!("captured record has no string `message`: {record}"))
    }

    /// One captured event per record, as `(level, message)` read straight from
    /// the two documented fields. A record missing either field fails instead
    /// of silently shrinking the set of events under assertion.
    fn log_records(logs: &[Value]) -> Result<Vec<(Level, &str)>, String> {
        logs.iter()
            .map(|record| Ok((logged_level(record)?, logged_message(record)?)))
            .collect()
    }

    /// A captured event reduced to the fields a check assertion uses: the
    /// documented `level` and `message` plus the event's own fields. The
    /// formatter's `timestamp` and `target` are dropped so two runs over the
    /// same plan compare equal; they are bookkeeping, not part of the decision.
    fn check_fields(record: &Value) -> Value {
        let mut fields = record
            .as_object()
            .expect("a captured record is a JSON object")
            .clone();
        fields.remove("timestamp");
        fields.remove("target");
        Value::Object(fields)
    }

    /// The `CHECK fail` events from a capture, with their documented fields,
    /// so two runs can be compared for the same warning set and order and a
    /// failure that stops being a warning is caught too.
    fn check_warnings(logs: &[Value]) -> Result<Vec<(Level, Value)>, String> {
        Ok(log_records(logs)?
            .into_iter()
            .zip(logs)
            .filter(|((_, message), _)| message.contains("CHECK fail"))
            .map(|((level, _), record)| (level, check_fields(record)))
            .collect())
    }

    /// The one `check-only: total=` event, with the level it was logged at.
    fn check_summary(logs: &[Value]) -> Result<(Level, Value), String> {
        let mut found = log_records(logs)?
            .into_iter()
            .zip(logs)
            .filter(|((_, message), _)| message.contains("check-only: total="));
        match (found.next(), found.next()) {
            (Some(((level, _), record)), None) => Ok((level, check_fields(record))),
            (None, _) => Err("the check summary was not logged".to_string()),
            (Some(_), Some(_)) => Err("the check summary was logged twice".to_string()),
        }
    }

    /// A capture missing either documented field is an error rather than a
    /// silently dropped event: the warning set under assertion must be whole.
    #[test]
    fn a_capture_missing_a_documented_field_is_an_error() {
        assert!(check_warnings(&[json!({ "message": "CHECK fail: md5" })]).is_err());
        assert!(check_warnings(&[json!({ "level": "WARN" })]).is_err());
    }

    /// Run one verify on a current-thread runtime and return its counters and
    /// captured JSON records. The check tasks use the blocking pool; only the
    /// ordered fold logs, so the captured events stay deterministic.
    async fn run_verify(
        base: &Path,
        plan: &Arc<RepairPlan>,
        scan: &Option<Arc<ScanReport>>,
        jobs: usize,
    ) -> (u64, u64, u64, u64, Vec<Value>) {
        let summary = Arc::new(Summary::default());
        let (bad, logs) = girpr_log::test_support::logs_of_async_json(verify_plan(
            base,
            None,
            Arc::clone(plan),
            Arc::clone(&summary),
            report::OutputFormat::Text,
            scan.clone(),
            jobs,
        ))
        .await;
        let bad = bad.expect("the check tasks finish");
        (
            bad,
            summary.files_skipped.load(Ordering::Relaxed),
            summary.files_failed.load(Ordering::Relaxed),
            summary
                .check_damaged_chunks()
                .expect("the check measured it"),
            logs,
        )
    }

    /// The jobs flag bounds the checks without changing their answer: same
    /// clean/failed counts, same damaged-chunk total, same warnings in the same
    /// plan order, whether one file runs at a time or all of them do.
    #[tokio::test(flavor = "current_thread")]
    async fn parallel_checks_match_one_job_and_stay_in_plan_order() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "parallel_parity");
        let base = &*dir;
        std::fs::write(base.join("a.dat"), b"aaaa").unwrap();
        std::fs::write(base.join("b.dat"), b"bbbb").unwrap();
        let clean_md5 = util::md5::md5_digest(b"aaaa").to_hex();
        let plan = Arc::new(plan_of(vec![
            planned("a.dat", 4, &clean_md5),
            planned("b.dat", 4, "ffffffffffffffffffffffffffffffff"),
            planned("c.dat", 7, "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"),
        ]));
        let scan = Some(Arc::new(ScanReport::for_test(
            &plan,
            vec![
                None,
                Some(verdict(
                    "00000000000000000000000000000000",
                    vec![true, false, false],
                )),
                None,
            ],
        )));

        let one = run_verify(base, &plan, &scan, 1).await;
        let many = run_verify(base, &plan, &scan, 4).await;

        assert_eq!(
            (one.0, one.1, one.2, one.3),
            (many.0, many.1, many.2, many.3),
            "jobs must not change the verdict or the counters"
        );
        assert_eq!((one.0, one.1, one.2, one.3), (2, 1, 2, 2));
        let one_warnings =
            check_warnings(&one.4).expect("every captured record has a level and a message");
        assert_eq!(
            one_warnings,
            check_warnings(&many.4).expect("every captured record has a level and a message"),
            "the warning set and its plan order are jobs-independent"
        );
        assert_eq!(one_warnings.len(), 2, "{one_warnings:?}");
        assert!(
            one_warnings.iter().all(|(level, _)| *level == Level::WARN),
            "every check failure is a warning: {one_warnings:?}"
        );
        assert_eq!(one_warnings[0].1["level"], "WARN");
        assert_eq!(one_warnings[0].1["message"], "CHECK fail: md5");
        assert_eq!(one_warnings[0].1["file"], "b.dat");
        assert_eq!(one_warnings[1].1["level"], "WARN");
        assert_eq!(one_warnings[1].1["message"], "CHECK fail: size");
        assert_eq!(one_warnings[1].1["file"], "c.dat");
        let (summary_level, summary) =
            check_summary(&one.4).expect("the check summary is logged once");
        assert_eq!(
            summary_level,
            Level::INFO,
            "the check summary is informational"
        );
        assert_eq!(
            summary["message"], "check-only: total=3 bad=2 damaged_chunks=2",
            "the scan's damaged-chunk total is folded once: {summary}"
        );
    }

    /// A clean pass records a measured zero, not the same "never measured"
    /// state a default `Summary` carries.
    #[tokio::test(flavor = "current_thread")]
    async fn a_clean_check_measures_zero() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "clean_zero");
        let base = &*dir;
        std::fs::write(base.join("a.dat"), b"aaaa").unwrap();
        let md5 = util::md5::md5_digest(b"aaaa").to_hex();
        let plan = Arc::new(plan_of(vec![planned("a.dat", 4, &md5)]));
        let scan = None;

        let (bad, skipped, failed, damaged_chunks, _) = run_verify(base, &plan, &scan, 2).await;

        assert_eq!((bad, skipped, failed), (0, 1, 0));
        assert_eq!(
            damaged_chunks, 0,
            "a clean check measured zero damaged chunks"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_panicked_check_task_fails_the_run_instead_of_reporting_damage() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "task_panic");
        let base = &*dir;
        let plan = Arc::new(plan_of(vec![planned(
            "a.dat",
            0,
            "00000000000000000000000000000000",
        )]));
        let summary = Arc::new(Summary::default());

        let err = verify_plan_with(
            base,
            None,
            plan,
            Arc::clone(&summary),
            report::OutputFormat::Text,
            None,
            1,
            None,
            |_: &PlannedFile, _: &anyhow::Result<PathBuf>, _: DigestSource<'_>| -> CheckOutcome {
                panic!("injected check-task panic")
            },
        )
        .await
        .expect_err("a panicked check task is a run failure");

        assert_eq!(
            err.exit_code,
            crate::RunExit::Write,
            "a broken verifier is RunExit::Write, not RunExit::CheckFailed"
        );
        assert_eq!(
            summary.files_failed.load(Ordering::Relaxed),
            0,
            "the file was never shown to be damaged"
        );
    }

    /// The test-double failure shape is logged by the same warn site as a real
    /// damage verdict. Injecting the outcome exercises that branch without
    /// waiting for a gate to expire.
    #[tokio::test(flavor = "current_thread")]
    async fn an_expired_gate_outcome_is_logged_as_a_test_double() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "test_double_log");
        let base = &*dir;
        let rel = "a.dat";
        let plan = Arc::new(plan_of(vec![planned(
            rel,
            0,
            "00000000000000000000000000000000",
        )]));
        let summary = Arc::new(Summary::default());
        let why = "injected gate expiry";

        let (bad, logs) = girpr_log::test_support::logs_of_async_json(verify_plan_with(
            base,
            None,
            plan,
            Arc::clone(&summary),
            report::OutputFormat::Text,
            None,
            1,
            None,
            move |_: &PlannedFile,
                  _: &anyhow::Result<PathBuf>,
                  _: DigestSource<'_>|
                  -> CheckOutcome {
                CheckOutcome::failed(CheckFailure::TestGateExpired(why))
            },
        ))
        .await;
        let bad = bad.expect("the check task finishes");
        assert_eq!(bad, 1, "the injected failure is counted as damage");

        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
        let expected = format!("CHECK fail: test double: {why}");
        let warnings =
            check_warnings(&logs).expect("every captured record has a level and a message");
        assert_eq!(
            warnings.len(),
            1,
            "the expired gate is logged once, through the one warn site"
        );
        assert_eq!(warnings[0].0, Level::WARN);
        assert_eq!(warnings[0].1["message"].as_str(), Some(expected.as_str()));
        assert_eq!(warnings[0].1["file"].as_str(), Some(rel));
    }

    /// The failure shape one planned file reports, keyed by its rel.
    ///
    /// Every arm of the one warn site prints its own line, so the shapes are
    /// named here once and the expected lines are written out in full below:
    /// a message, a field, or an arm that stops firing has to fail the test.
    fn injected_failure(rel: &str) -> Option<CheckFailure> {
        Some(match rel {
            "escaped.dat" => CheckFailure::PathEscaped("the rel escapes the game dir".to_string()),
            "unreadable.dat" => {
                CheckFailure::Unreadable("the file could not be statted".to_string())
            }
            "absent.dat" => CheckFailure::Absent,
            "sized.dat" => CheckFailure::Size(19),
            "md5.dat" => CheckFailure::Md5 {
                actual: "66666666666666666666666666666666".to_string(),
                damaged_chunks: None,
            },
            "scanned_md5.dat" => CheckFailure::Md5 {
                actual: "88888888888888888888888888888888".to_string(),
                damaged_chunks: Some(2),
            },
            "read.dat" => CheckFailure::Read("the digest read failed".to_string()),
            _ => return None,
        })
    }

    /// Every failure shape reaches the operator as its own line.
    ///
    /// The shapes are injected through the same seam the real check uses, so
    /// the lines come from the one production warn site and not from a copy of
    /// it. The plan's rels name the arms, and an unknown rel is a bug in the
    /// plan rather than a silent clean file.
    #[tokio::test(flavor = "current_thread")]
    async fn every_failure_shape_is_logged_with_its_own_line() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "warn_arms");
        let base = &*dir;
        let plan = Arc::new(plan_of(vec![
            planned("escaped.dat", 7, "11111111111111111111111111111111"),
            planned("unreadable.dat", 11, "22222222222222222222222222222222"),
            planned("absent.dat", 13, "33333333333333333333333333333333"),
            planned("sized.dat", 17, "44444444444444444444444444444444"),
            planned("md5.dat", 23, "55555555555555555555555555555555"),
            planned("scanned_md5.dat", 29, "77777777777777777777777777777777"),
            planned("read.dat", 31, "99999999999999999999999999999999"),
            planned("clean.dat", 37, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ]));
        let summary = Arc::new(Summary::default());

        let (bad, logs) = girpr_log::test_support::logs_of_async_json(verify_plan_with(
            base,
            None,
            plan,
            Arc::clone(&summary),
            report::OutputFormat::Text,
            None,
            1,
            None,
            |f: &PlannedFile, _: &anyhow::Result<PathBuf>, _: DigestSource<'_>| -> CheckOutcome {
                match injected_failure(&f.rel) {
                    Some(failure) => CheckOutcome::failed(failure),
                    None => {
                        assert_eq!(
                            f.rel, "clean.dat",
                            "the plan holds the injected arms and one clean file"
                        );
                        CheckOutcome::clean()
                    }
                }
            },
        ))
        .await;
        let bad = bad.expect("the check tasks finish");
        assert_eq!(bad, 7, "every injected failure counts as damage");

        let expected_warnings = vec![
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: path escapes the game dir",
                    "file": "escaped.dat",
                    "error": "the rel escapes the game dir",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: unreadable",
                    "file": "unreadable.dat",
                    "error": "the file could not be statted",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: size",
                    "file": "absent.dat",
                    "expect_size": 13,
                    "actual_size": "None",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: size",
                    "file": "sized.dat",
                    "expect_size": 17,
                    "actual_size": "Some(19)",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: md5",
                    "file": "md5.dat",
                    "expect_md5": "55555555555555555555555555555555",
                    "actual_md5": "66666666666666666666666666666666",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: md5",
                    "file": "scanned_md5.dat",
                    "expect_md5": "77777777777777777777777777777777",
                    "actual_md5": "88888888888888888888888888888888",
                    "damaged_chunks": 2,
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: unreadable: the digest read failed",
                    "file": "read.dat",
                }),
            ),
        ];
        assert_eq!(
            check_warnings(&logs).expect("every captured record has a level and a message"),
            expected_warnings,
            "each failure shape has its own fields, in plan order, at the warn level"
        );
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 7);
        assert_eq!(summary.files_skipped.load(Ordering::Relaxed), 1);
        assert_eq!(
            summary.check_damaged_chunks(),
            Some(2),
            "only the scanned mismatch carries a chunk count"
        );
    }

    /// A containment failure is a diagnostic the check itself makes: the
    /// escaping path is the input, so no filesystem failure has to be faked.
    #[test]
    fn an_escaped_path_is_a_check_failure() {
        let f = planned("..\\outside.dat", 4, "00000000000000000000000000000000");
        let path: anyhow::Result<PathBuf> = Err(anyhow::anyhow!("the rel escapes the game dir"));

        let outcome = check_one(&f, &path, DigestSource::Read);

        assert!(!outcome.ok);
        assert!(matches!(
            outcome.failure,
            Some(CheckFailure::PathEscaped(ref e)) if e == "the rel escapes the game dir"
        ));
        assert_eq!(outcome.damaged_chunks, None);
    }

    /// A stat that fails for a reason other than absence is unreadable, not
    /// absent and not a length mismatch. The injected probe stands in for the
    /// denied stat a test host will not grant on demand.
    #[test]
    fn an_unreadable_length_probe_is_a_check_failure() {
        let f = planned("f.dat", 4, "00000000000000000000000000000000");
        let path: anyhow::Result<PathBuf> = Ok(PathBuf::from("f.dat"));

        let outcome = check_one_with(
            &f,
            &path,
            DigestSource::Read,
            CheckIo {
                file_len: |_| {
                    util::FileLen::Unreadable(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "attribute read denied",
                    ))
                },
                md5_file: |_| panic!("an unreadable file is never hashed"),
            },
        );

        assert!(!outcome.ok);
        assert!(matches!(
            outcome.failure,
            Some(CheckFailure::Unreadable(ref e)) if e.contains("attribute read denied")
        ));
        assert_eq!(outcome.damaged_chunks, None);
    }

    /// A digest read that fails after the presence and length checks is its
    /// own failure shape. The injected digest probe stands in for a read the
    /// test cannot make fail after a successful stat.
    #[test]
    fn a_failed_digest_read_is_a_check_failure() {
        let expected = util::md5::md5_digest(b"aaaa").to_hex();
        let f = planned("f.dat", 4, &expected);
        let path: anyhow::Result<PathBuf> = Ok(PathBuf::from("f.dat"));

        let outcome = check_one_with(
            &f,
            &path,
            DigestSource::Read,
            CheckIo {
                file_len: |_| util::FileLen::Present(4),
                md5_file: |_| Err(anyhow::anyhow!("the digest read failed")),
            },
        );

        assert!(!outcome.ok);
        assert!(matches!(
            outcome.failure,
            Some(CheckFailure::Read(ref e)) if e == "the digest read failed"
        ));
        assert_eq!(outcome.damaged_chunks, None);
    }

    /// A negative declared size reads as no bytes, the same conversion the
    /// repair writers apply: an empty file carrying the empty digest checks
    /// clean against it rather than against a widened huge length.
    #[test]
    fn a_negative_declared_size_reads_as_no_bytes() {
        let f = planned("f.dat", -1, &Md5::EMPTY.to_hex());
        let path: anyhow::Result<PathBuf> = Ok(PathBuf::from("f.dat"));

        let outcome = check_one_with(
            &f,
            &path,
            DigestSource::Read,
            CheckIo {
                file_len: |_| util::FileLen::Present(0),
                md5_file: |_| Ok(Md5::EMPTY),
            },
        );

        assert!(outcome.ok, "an empty file satisfies a no-bytes declaration");
        assert!(outcome.failure.is_none());
    }

    /// The ticker reads the counters while the pass is still running, so a
    /// finished check is folded before the slowest one returns. The gate keeps
    /// one task blocked without sleeping; the other task's counter must be
    /// visible while it is held.
    #[test]
    fn finished_checks_move_the_counters_before_the_pass_ends() {
        #[derive(Default)]
        struct Gate {
            slow_started: bool,
            fast_done: bool,
            release_slow: bool,
            slow_wait_expired: bool,
        }

        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "live_progress");
        let base = dir.to_path_buf();
        let plan = Arc::new(plan_of(vec![
            planned("slow.dat", 0, "00000000000000000000000000000000"),
            planned("fast.dat", 0, "00000000000000000000000000000000"),
        ]));
        let summary = Arc::new(Summary::default());
        let gate = Arc::new((
            std::sync::Mutex::new(Gate::default()),
            std::sync::Condvar::new(),
        ));
        // The fold reports each completion on this channel. The test waits for
        // the signal instead of polling the counter, so it has no timing
        // assumption to violate on a single-core or heavily loaded host.
        let (folded_tx, folded_rx) = std::sync::mpsc::channel::<usize>();
        // One absolute deadline for the whole test. The slow check's release
        // wait and both harness waits measure against it, so on a stuck gate
        // there is one expiry point to read in the failure, not three
        // independent allowances that can race. Each wait's headroom is the
        // time left at that point, not a fresh `GATE_WAIT`: a wait that starts
        // late gets less of the shared budget.
        let deadline = Instant::now() + GATE_WAIT;

        let thread_summary = Arc::clone(&summary);
        let thread_gate = Arc::clone(&gate);
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime
                .block_on(verify_plan_with(
                    &base,
                    None,
                    plan,
                    thread_summary,
                    report::OutputFormat::Text,
                    None,
                    2,
                    Some(folded_tx),
                    move |f: &PlannedFile,
                          _: &anyhow::Result<PathBuf>,
                          _: DigestSource<'_>|
                          -> CheckOutcome {
                        let (lock, cv) = &*thread_gate;
                        let mut state = lock.lock().unwrap();
                        if f.rel == "slow.dat" {
                            state.slow_started = true;
                            cv.notify_all();
                            // The release wait shares the test's deadline: a
                            // release that never comes expires here and is
                            // reported as a failed outcome, so a stuck gate
                            // cannot be folded as a clean pass. It is a hang
                            // guard, not a timing assertion: the wait wakes on
                            // the release notify.
                            while !state.release_slow {
                                match before(deadline) {
                                    Some(left) if !left.is_zero() => {
                                        state = cv.wait_timeout(state, left).unwrap().0;
                                    }
                                    _ => {
                                        state.slow_wait_expired = true;
                                        cv.notify_all();
                                        break;
                                    }
                                }
                            }
                            if state.slow_wait_expired {
                                // Deliberately not `clean()`: an expired
                                // release must move the counters, so the
                                // failure cannot read as a passing check.
                                return CheckOutcome::failed(CheckFailure::TestGateExpired(
                                    "the slow check's gate wait expired before release",
                                ));
                            }
                        } else {
                            state.fast_done = true;
                            cv.notify_all();
                        }
                        CheckOutcome::clean()
                    },
                ))
                .expect("the checks finish")
        });

        // Wait until both tasks have reached their gate: one is held, the
        // other has returned and is ready to be folded. This measures against
        // the shared deadline, which only guards against the suite hanging
        // when a task never arrives; the wait still wakes on the notify, so it
        // is not a timing bound.
        let (lock, cv) = &*gate;
        let state = lock.lock().unwrap();
        let (state, _) = cv
            .wait_timeout_while(state, remaining_or_zero(deadline), |state| {
                !(state.slow_started && state.fast_done)
            })
            .unwrap();
        assert!(
            state.slow_started && state.fast_done,
            "the checks did not reach the live-progress gate before the shared {GATE_WAIT:?} deadline"
        );
        drop(state);

        // The first fold is the finished task. `recv_timeout` parks the test
        // thread until the fold happens and turns a lost fold into a clear
        // failure instead of hanging the suite.
        assert_eq!(
            folded_rx.recv_timeout(remaining_or_zero(deadline)),
            Ok(1),
            "the finished check was not folded before the shared {GATE_WAIT:?} deadline while the slow task was held"
        );
        assert_eq!(
            summary.files_skipped.load(Ordering::Relaxed),
            1,
            "only the finished task is folded so far"
        );
        assert_eq!(
            summary.files_failed.load(Ordering::Relaxed),
            0,
            "a failed fold here means the held check's wait expired instead of waiting"
        );

        let (lock, cv) = &*gate;
        let mut state = lock.lock().unwrap();
        state.release_slow = true;
        cv.notify_all();
        drop(state);

        let joined = thread.join().expect("the check thread finishes");
        let (lock, _) = &*gate;
        let state = lock.lock().unwrap();
        assert!(
            !state.slow_wait_expired,
            "the slow check's wait for release expired at the shared {GATE_WAIT:?} deadline"
        );
        drop(state);
        assert_eq!(
            joined, 0,
            "the slow check reported damage instead of a clean result"
        );
        assert_eq!(summary.files_skipped.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_scanned_mismatch_carries_the_damaged_chunks() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "scanned_md5");
        let base = &*dir;
        std::fs::write(base.join("f.dat"), b"on disk").unwrap();
        let f = planned("f.dat", 7, "expected");
        let path = util::contained_join(base, &f.rel);
        let actual_hex = "00000000000000000000000000000002";

        let outcome = check_one(
            &f,
            &path,
            DigestSource::Scanned(&verdict(actual_hex, vec![true, false, false])),
        );
        assert!(!outcome.ok);
        assert_eq!(
            outcome.damaged_chunks,
            Some(2),
            "the scan's count is carried once"
        );
        assert!(matches!(
            outcome.failure,
            Some(CheckFailure::Md5 {
                ref actual,
                damaged_chunks: Some(2)
            }) if actual == actual_hex
        ));
    }

    #[test]
    fn an_absent_file_fails_before_the_digest_is_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "absent");
        let f = planned("missing.dat", 7, "expected");
        let path = util::contained_join(&dir, &f.rel);

        for digest in [
            DigestSource::Read,
            DigestSource::Scanned(&verdict("00000000000000000000000000000000", vec![true])),
        ] {
            let outcome = check_one(&f, &path, digest);
            assert!(!outcome.ok);
            assert!(
                matches!(outcome.failure, Some(CheckFailure::Absent)),
                "presence is checked even when the scan has a verdict"
            );
            assert_eq!(outcome.damaged_chunks, None);
        }
    }

    /// A scanned check trusts the scan's digest — it must not read the file a
    /// second time — but the presence and length checks still run against the
    /// disk, so a file that changed after the scan is still caught where those
    /// checks can see it. A content change that keeps the length is deliberately
    /// *not* caught: `--check-only --scan` answers the plan's question in one
    /// read, not a fresh question about the current bytes.
    #[test]
    fn a_scanned_check_uses_the_scan_digest_but_still_checks_the_length() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "scanned_trusts_digest");
        let base = &*dir;
        std::fs::write(base.join("f.dat"), b"on disk").unwrap();
        let expected = "0123456789abcdef0123456789abcdef";
        let scan = verdict(expected, vec![true]);

        // The on-disk bytes do not hash to `expected`, but the scan says they
        // did: using the scan's answer means no second read.
        let same_size = planned("f.dat", 7, expected);
        let path = util::contained_join(base, &same_size.rel);
        assert!(
            check_one(&same_size, &path, DigestSource::Scanned(&scan)).ok,
            "the scan's digest is the digest"
        );

        // The length check is not delegated to the scan.
        let changed_length = planned("f.dat", 8, expected);
        let outcome = check_one(&changed_length, &path, DigestSource::Scanned(&scan));
        assert!(!outcome.ok);
        assert!(
            matches!(outcome.failure, Some(CheckFailure::Size(7))),
            "a length change after the scan is still damage"
        );
    }
}
