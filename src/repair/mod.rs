//! The one command, split into phases.
//!
//! [`run`] is the coordinator and holds no logic of its own beyond phase order
//! and the exit-code contract; the work lives in the submodules:
//!
//! | Phase | Module | docs/02 |
//! |---|---|---|
//! | local state + server metadata | `metadata` | steps 1–2 |
//! | begin `REPORT` | [`crate::report`] | step 2.5 |
//! | manifests + local chunk map | `manifest` | step 3 |
//! | work list + purge candidates | `plan` | steps 4, 5, 7 |
//! | repair + `--check-only` unit executor | `jobs` | steps 6, 6.5 |
//! | per-file repair leaf | `file` | step 6 |
//! | `--check-only` verify leaf | `check` | step 6.5 |
//! | post-phase | `post` | step 7 |
//!
//! `audio` owns the audio scan-file format used by `metadata` and `post`.
//!
//! The run has two halves:
//!
//! **Plan** — metadata → `REPORT` → manifests (with the local reuse map and both
//! stale inputs — the legacy deprecated list and the patch-build deletes —
//! fetched alongside) → `girpr_repair_plan::build_plan` → the purge plan. The two
//! lists are unioned and every path still present in the fetched live chunk
//! manifests is subtracted, so the sweep target is decided here and touches
//! nothing. That is what lets the scope-of-work ceilings refuse *before* any of
//! it runs.
//!
//! **Execute** — `create_dir_all` → the stale sweep → `--purge-before` →
//! one bounded unit window (repair units, or check-only verification) →
//! the post-phase. Every write and delete lives here.
//!
//! Phase order overall:
//! 1. prepare `game_dir` (create when missing, unless read-only),
//! 2. metadata, then the begin report, so a parser sees the on-disk and target
//!    versions before anything is downloaded,
//! 3. manifests + reuse map + both stale lists (in parallel) → the sweep target
//!    (live paths subtracted) → work list (nothing written yet),
//! 4. `create_dir_all` + stale sweep + `--purge-before` cleanup, to free room
//!    for the repair,
//! 5. `--check-only` returns here, before any download (exit `0` clean / `4`
//!    damaged),
//! 6. one bounded unit window over persistent assets and base files; any failed
//!    unit returns exit `3` and skips the post-phase, so `config.ini` never
//!    advances over a damaged install,
//! 7. post-phase, then the caller prints `SUMMARY`.

// The audio scan-file boundary lives in its own acyclic leaf crate. The alias
// keeps every existing `audio::…` call site (here and in `phases::metadata`)
// pointing at the same names, while the facade depends on the crate directly
// so an edit to the repair, report or CLI modules leaves it cached and narrow
// consumers can link it without this facade.
use girpr_audio as audio;
pub(crate) mod diagnostics;
mod execute;
pub(crate) mod file;
mod jobs;
pub(crate) mod persistent;
pub(crate) mod persistent_exec;
pub mod phases;
mod plan;
pub mod purge;
pub mod reuse;
pub mod scan;
pub mod scope;
pub(crate) mod session;
#[cfg(test)]
pub(crate) mod test_support;

use girpr_repair_plan::{PurgePlan, RepairPlan};
pub use phases::metadata::Meta;

// The unit executor and the persistent/post/metadata modules reach these
// execute-half helpers through this module, as they did when they lived here.
use execute::{install_run_limits, note_failed, spawn_blocking_traced};

use std::path::PathBuf;
use std::sync::Arc;

// The plan values and their pure decisions live in an acyclic leaf. This module
// keeps only the I/O, fetch, walk and publish policies that consume them.
use girpr_repair_plan::{LocalChunkMap, PurgeKeys};

use crate::config::{RunCtx, RunExit, RunFailure};
use crate::phase::PhaseTimer;
use crate::report::Summary;

use scan::ScanReport;

/// Bring one install to the latest live version.
///
/// Returns the run counters and the process exit code as a [`RunExit`].
///
/// The work is split in two halves: `plan_phase` decides everything and
/// touches nothing, then `execute_phase` carries it out. This function is
/// only the phase order.
pub async fn run(ctx: RunCtx) -> Result<(Summary, RunExit), RunFailure> {
    // The whole run's duration is not a substitute for the phase durations: it
    // is the context that makes them add up.
    let run_timer = PhaseTimer::start("run");
    // The counters accumulate across both halves and an early plan return still
    // has to hand them back, so `run` owns the `Summary` and lends it out.
    let mut summary = Summary::default();
    // The record is opened/discarded here, after argument validation and before
    // any plan work. A bad CLI invocation cannot destroy evidence, and every
    // plan-half return leaves whatever prepare decided untouched.
    let mut session = session::prepare(&ctx)?;
    // Both halves are captured so the one `Ok` gate can own the plain run's
    // deferred discard. A fatal `Err` from either half leaves the record
    // untouched, and the timer's drop reports the run as incomplete.
    let outcome = match plan::plan_phase(&ctx, &mut summary, &mut session).await {
        Ok(PlanOutcome::Finished(code)) => Ok((summary, code)),
        Ok(PlanOutcome::Ready(phase)) => {
            execute::execute_phase(&ctx, *phase, summary, &mut session).await
        }
        Err(e) => Err(e),
    };
    if outcome.is_ok() {
        session::finish_pending_discard(&session);
        run_timer.finish();
    }
    outcome
}

/// Everything the plan half decided, handed to the execute half unchanged.
///
/// Every value here was computed before `game_dir` was created, which is what
/// makes the plan half inspectable and its refusals free of side effects. The
/// execute half re-derives its own root after `create_dir_all`; the `game_dir`
/// carried here is the plan-phase form, which the second canonicalize refines.
struct PlanPhase {
    /// The install root as the plan phase resolved it (`canonicalize`, or the
    /// raw `ctx.game_dir`). The execute half re-canonicalizes after creating it.
    game_dir: PathBuf,
    /// The metadata the plan was built against; the post-phase and the audio
    /// scan-file write read it.
    meta: Meta,
    /// The HTTP client the manifests were fetched with. The unit executor reuses
    /// it rather than constructing a second one.
    http: reqwest::Client,
    /// The work list after the fast-resume filter, shared with the unit
    /// executor and the check-only verifier. The unit window derives the
    /// all-in `SUMMARY::total` from the units it actually dispatches from this
    /// view. The full plan is also what the plan half used for purge keep-sets
    /// and publishing before this view was made.
    filtered_plan: Arc<RepairPlan>,
    /// The up-front purge candidates, when a purge or `--print-plan` asked for
    /// them. Shared rather than cloned: the before pass hands the blocking
    /// delete task the same plan the post-phase later reads.
    purge_plan: Option<Arc<PurgePlan>>,
    /// The plan-derived keep inputs, folded once here and reused by the
    /// post-repair pass. `None` when no purge flag or `--print-plan` asked for
    /// a purge plan at all.
    purge_keys: Option<Arc<PurgeKeys>>,
    /// The install scan, when `--scan` asked for it. Shared with the
    /// `--check-only` verifier so neither path deep-clones it.
    scan: Option<Arc<ScanReport>>,
    /// The stale sweep target: the legacy deprecated list unioned with the
    /// patch-build deletes, with every path still present in the fetched live
    /// chunk manifests subtracted (empty in read-only modes, or when both
    /// best-effort fetches failed). Shared by `Arc` so the sweep's blocking
    /// delete task borrows the same elements instead of cloning them for
    /// `'static`.
    stale: Arc<[String]>,
    /// The local chunk map, shared with the unit executor and the scan.
    local_map: Arc<LocalChunkMap>,
    /// The persistent plan and its scope verdict, when the flag was passed.
    /// The unit executor reads its assets and the post phase publishes the
    /// marker block from it.
    persistent: Option<Arc<persistent::PersistentState>>,
    /// The fast-resume recorder, `None` when no writable session opted in.
    /// Shared with every file task and the persistent tasks; read once more by
    /// the store at the end of the execute half.
    recorder: Option<session::Recorder>,
    /// Best-effort identity observations from the plan-phase fetch, needed by
    /// the store to write the session's live target row.
    observations: session::TargetObservations,
    /// Per-manifest identities and their verified-rel owners, derived from the
    /// same already-fetched values. The store records them and the recorder
    /// uses the owners map to tag each row; no new network request is made.
    manifest_observations: session::ManifestObservations,
}

/// How [`plan_phase`] ends.
///
/// The assertion and `--print-plan` returns happen before anything is mutated,
/// so they are outcomes of the plan rather than failures. The [`Summary`] is
/// owned by [`run`], which returns it with the code here.
enum PlanOutcome {
    /// The plan is complete and execute half still has work to do.
    ///
    /// Boxed so the enum stays one word; `PlanPhase` is the whole run state.
    Ready(Box<PlanPhase>),
    /// The run ends in the plan half: [`RunExit::Limit`] for a scope ceiling,
    /// [`RunExit::Success`] for `--print-plan`.
    Finished(RunExit),
}

#[cfg(test)]
mod tests {
    use super::execute::{
        apply_run_flags, failed_file_outranks_limit, finish, note_failed, note_stopped,
        prepare_install, purge_delete_join_failure, spawn_blocking_traced,
    };
    use super::plan::{
        build_stale_list, disk_planning_join_failure, fetch_deprecated, hash_deprecated_list,
        normalize_deprecated, purge_planning_join_failure, reuse_from_latest,
    };
    use super::{RunExit, Summary, phases};
    use crate::Biz;
    use crate::hyp::HypClient;
    use crate::retry::BackoffPolicy;
    use crate::sophon::SophonChunkFile;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    /// A blocking task still reaches the caller's scoped subscriber: the pool
    /// thread has no thread-local dispatcher, and the cleanup passes log the
    /// deletes they perform.
    #[tokio::test(flavor = "current_thread")]
    async fn a_blocking_task_keeps_the_callers_subscriber() {
        let (_, logs) = girpr_log::test_support::logs_of_async(async {
            spawn_blocking_traced(|| tracing::info!("blocking line"))
                .await
                .unwrap();
        })
        .await;
        assert!(logs.contains("blocking line"), "{logs}");
    }

    /// `spawn_blocking_traced` spawns eagerly: the closure runs before its
    /// handle is awaited, which is what lets a caller start a read alongside
    /// other work and collect it later.
    ///
    /// The receive is the proof: a handle that only spawned on `await` would
    /// leave it to time out. The deadline is a guard against hanging the suite,
    /// not a timing bound, because the closure signals as soon as it runs.
    #[tokio::test]
    async fn a_blocking_task_starts_before_its_handle_is_awaited() {
        const RECEIVE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = spawn_blocking_traced(move || {
            tx.send(()).expect("the test receiver is alive");
        });

        // Nothing has awaited `handle` yet.
        rx.recv_timeout(RECEIVE_WAIT)
            .expect("the blocking closure ran before its handle was awaited");

        handle.await.expect("the blocking task finishes");
    }

    /// Each single-task join site outside the bounded window keeps its
    /// existing prefix and write class, and reports the lost task's payload
    /// under its own label: a string payload as-is, a non-string payload
    /// marked with the fallback and its type. A cancelled task is reported
    /// as cancelled, never as a panic.
    #[tokio::test]
    async fn single_task_join_failures_keep_their_prefix_label_and_write_class() {
        type JoinFailure = fn(tokio::task::JoinError) -> crate::config::RunFailure;
        let sites: [(&str, JoinFailure, &str, &str); 3] = [
            (
                "disk planning",
                disk_planning_join_failure,
                "disk planning task failed before any write:",
                "the disk planning task panicked:",
            ),
            (
                "purge planning",
                purge_planning_join_failure,
                "purge planning task failed before any delete:",
                "the purge planning task panicked:",
            ),
            (
                "purge delete",
                purge_delete_join_failure,
                "purge delete task failed before the repair:",
                "the purge delete task panicked:",
            ),
        ];

        for (site, join_failure, prefix, label) in sites {
            // A string panic keeps its payload, under the site's prefix and label.
            let task = tokio::spawn(async move { panic!("{site} exploded") });
            let error = task.await.expect_err("the task panicked");
            let failure = join_failure(error);
            assert_eq!(failure.exit_code, RunExit::Write, "{site}");
            let text = format!("{failure:#}");
            assert!(
                text.starts_with(&format!("{prefix} {label}")),
                "{site}: the failure keeps its prefix and label: {text}"
            );
            assert!(
                text.contains(&format!("{site} exploded")),
                "{site}: the payload is kept, not the generic task label: {text}"
            );

            // A non-string panic is marked with the fallback and its payload type.
            let task = tokio::spawn(async { std::panic::panic_any(42u32) });
            let error = task.await.expect_err("the task panicked");
            let failure = join_failure(error);
            assert_eq!(failure.exit_code, RunExit::Write, "{site}");
            let text = format!("{failure:#}");
            assert!(
                text.starts_with(&format!("{prefix} {label}")),
                "{site}: the failure keeps its prefix and label: {text}"
            );
            assert!(
                text.contains(girpr_async_join::DEFAULT_FALLBACK) && text.contains("TypeId"),
                "{site}: a non-string payload is marked, not silently the fallback: {text}"
            );
        }

        // A cancelled task is not a panic, and keeps the same write class.
        let task = tokio::spawn(std::future::pending::<()>());
        task.abort();
        let error = task.await.expect_err("an aborted task fails to join");
        let failure = disk_planning_join_failure(error);
        assert_eq!(failure.exit_code, RunExit::Write);
        let text = format!("{failure:#}");
        assert!(
            text.starts_with(
                "disk planning task failed before any write: \
                 the disk planning task was cancelled:"
            ),
            "a cancelled task is not reported as a panic: {text}"
        );
        assert!(
            !text.contains("the disk planning task panicked"),
            "a cancelled task is not reported as a panic: {text}"
        );
    }

    /// `SUMMARY`'s `stopped=` names the **first** ceiling to bind: a later
    /// phase that also hits one must not rewrite the answer.
    #[test]
    fn the_first_ceiling_to_bind_keeps_the_stopped_flag() {
        let mut summary = Summary::new();
        note_stopped(&mut summary, "--max-write-bytes");
        note_stopped(&mut summary, "--max-delete-bytes");
        assert_eq!(summary.flags.stopped, Some("--max-write-bytes"));
    }

    /// A failed unit is counted and tallied exactly once; the run aborts only
    /// when fail-fast is armed, so other failures let the window continue.
    #[test]
    fn note_failed_counts_tallies_and_aborts_only_on_fail_fast() {
        let summary = Summary::new();
        let mut tallied = false;
        note_failed(&summary, || tallied = true);
        assert!(tallied, "the caller's tally runs with the tick");
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
        assert!(!summary.aborted(), "no abort without fail-fast");

        let mut fast = Summary::new();
        fast.set_fail_fast(true);
        note_failed(&fast, || {});
        assert_eq!(fast.files_failed.load(Ordering::Relaxed), 1);
        assert!(fast.aborted(), "fail-fast aborts after the tick");
    }

    /// `persistent=failed` names persistent work only: a base-file failure
    /// (global `files_failed > 0` with no persistent failure folded) leaves
    /// the plan's status word untouched, and a folded persistent failure
    /// replaces it.
    #[test]
    fn a_base_only_failure_does_not_mark_the_persistent_tier_failed() {
        let mut ctx = crate::test_support::ctx_default(PathBuf::from("game"));
        ctx.with_persistent = true;
        let mut summary = Summary::new();
        summary.flags.persistent = Some("published");
        summary.flags.persistent_files = Some(1);
        summary.flags.persistent_repaired = Some(0);
        summary.flags.persistent_failed = Some(0);
        summary.tick_outcome(crate::report::Outcome::Failed);

        let limit = apply_run_flags(&ctx, &mut summary);
        assert!(limit.is_none(), "no ceiling was installed on this summary");
        assert_eq!(
            summary.flags.persistent,
            Some("published"),
            "a base-only failure is not a persistent failure"
        );

        summary.flags.persistent_failed = Some(1);
        apply_run_flags(&ctx, &mut summary);
        assert_eq!(summary.flags.persistent, Some("failed"));
    }

    /// The latest-manifest shortcut needs a usable local build as well as tag
    /// equality. Without it the published `local_manifest=unavailable` and
    /// "full-fetch fallback" must stay truthful: no latest-derived reuse map,
    /// so every chunk downloads as the run announced.
    #[test]
    fn the_latest_reuse_shortcut_requires_a_local_build() {
        assert!(reuse_from_latest(Some("5.0.0"), "5.0.0", true));
        assert!(!reuse_from_latest(Some("5.0.0"), "5.0.0", false));
        assert!(!reuse_from_latest(Some("4.9.0"), "5.0.0", true));
        assert!(!reuse_from_latest(None, "5.0.0", true));
    }

    /// A failed file is exit 3 even when a ceiling also stopped the run; the
    /// ceiling is still recorded in `SUMMARY` by `apply_run_flags`.
    #[test]
    fn a_failed_file_outranks_a_runtime_ceiling() {
        assert_eq!(
            failed_file_outranks_limit(1, Some(RunExit::Limit)),
            Some(RunExit::Write)
        );
        assert_eq!(
            failed_file_outranks_limit(0, Some(RunExit::Limit)),
            Some(RunExit::Limit)
        );
        assert_eq!(failed_file_outranks_limit(0, None), None);
        assert_eq!(
            failed_file_outranks_limit(3, None),
            Some(RunExit::Write),
            "a failure needs no ceiling to be a write-class exit"
        );
    }

    /// A clean post-phase is success; only a delete ceiling is a limit.
    #[test]
    fn the_post_outcomes_keep_their_documented_codes() {
        let cases = [
            (phases::post::PostOutcome::Ok, RunExit::Success),
            (phases::post::PostOutcome::DeletedNothing, RunExit::Success),
            (phases::post::PostOutcome::DeleteCeiling, RunExit::Limit),
        ];
        for (outcome, expected) in cases {
            let mut summary = Summary::new();
            assert_eq!(finish(outcome, &mut summary), expected);
        }
    }

    /// The deprecated list is normalised in place and keeps its order, while a
    /// name that is not a plain relative path is dropped and warned about: the
    /// list is a delete sink, so an absolute or escaping name must never reach
    /// it.
    #[test]
    fn deprecated_names_are_normalised_and_unsafe_ones_dropped() {
        let mut list = vec![
            "old\\legacy.dll".to_string(),
            "../victim.dll".to_string(),
            "./kept//file.dat".to_string(),
            "/abs/evil.dll".to_string(),
            "other\\stale.bin".to_string(),
            "C:/abs/evil.dll".to_string(),
            "a//b\\c.dat".to_string(),
        ];

        let logs = crate::repair::test_support::logs_of(|| normalize_deprecated(&mut list));

        assert_eq!(
            list,
            vec![
                "old/legacy.dll",
                "kept/file.dat",
                "other/stale.bin",
                "a/b/c.dat",
            ],
            "survivors keep their input order and take the / form"
        );
        assert_eq!(
            logs.matches("deprecated path is not a plain relative path; ignored")
                .count(),
            3,
            "each dropped name warns exactly once: {logs}"
        );
        for dropped in ["../victim.dll", "/abs/evil.dll", "C:/abs/evil.dll"] {
            assert!(
                logs.contains(dropped),
                "the warning names the dropped path {dropped:?}: {logs}"
            );
        }
    }

    /// The fetch path normalises the server's names before they reach the
    /// post-phase: unsafe entries never enter the delete list, and the
    /// survivors are in `/` form. Calling the helper directly would not catch
    /// a fetch that skipped it.
    #[tokio::test]
    async fn fetch_deprecated_normalises_the_server_list() {
        let server = crate::test_http::serve_bodies(vec![
            r#"{"retcode":0,"message":"OK","data":{"deprecated_file_configs":[{"deprecated_files":[{"name":"old\\legacy.dll"},{"name":"../victim.dll"},{"name":"./kept//file.dat"},{"name":"/abs/evil.dll"},{"name":"a//b\\c.dat"}]}]}}"#,
        ])
        .await;
        let hyp = HypClient::new_with_bases(
            Biz::Hk4eGlobal,
            server.uri(),
            "http://sophon.test/api".into(),
            BackoffPolicy::none(),
        )
        .expect("build the stub client");

        let list = fetch_deprecated(&hyp)
            .await
            .expect("the server answered successfully");

        assert_eq!(
            &list[..],
            ["old/legacy.dll", "kept/file.dat", "a/b/c.dat"],
            "the fetch drops unsafe names and hands on / forms in input order"
        );
    }

    /// A failed deprecated fetch is `None`, not an empty success: only a real
    /// answer may become an identity observation.
    #[tokio::test]
    async fn fetch_deprecated_reports_failure_as_none() {
        let server = crate::test_http::serve_bodies(vec![
            r#"{"retcode":-1,"message":"busy","data":null}"#,
            r#"{"retcode":-1,"message":"busy","data":null}"#,
        ])
        .await;
        let hyp = HypClient::new_with_bases(
            Biz::Hk4eGlobal,
            server.uri(),
            "http://sophon.test/api".into(),
            BackoffPolicy::none(),
        )
        .expect("build the stub client");
        assert!(fetch_deprecated(&hyp).await.is_none());
    }

    /// The content hash is over normalized names in fetch order, length-prefixed
    /// so distinct lists cannot collide by concatenation.
    #[test]
    fn deprecated_list_hash_depends_on_the_exact_normalized_list() {
        let one = vec!["ab".to_string(), "c".to_string()];
        let two = vec!["a".to_string(), "bc".to_string()];
        assert_ne!(hash_deprecated_list(&one), hash_deprecated_list(&two));
        assert_eq!(
            hash_deprecated_list(&one),
            hash_deprecated_list(&one.clone())
        );
        assert_ne!(hash_deprecated_list(&[]), hash_deprecated_list(&one));
    }

    /// The sweep target is the union of both advisory lists, minus whatever the
    /// live chunk manifests still carry. The keep set comes from the fetched
    /// manifests only, duplicates keep their first sighting, and a live path
    /// spelled with `\` still exempts the `/` target.
    #[test]
    fn the_stale_target_unions_both_lists_and_exempts_live_paths() {
        fn live(rel: &str) -> SophonChunkFile {
            SophonChunkFile {
                file: rel.to_string(),
                ..Default::default()
            }
        }

        let deprecated: Vec<String> = ["old/legacy.dll", "game/kept.dat", "shared.dat"]
            .into_iter()
            .map(String::from)
            .collect();
        // Patch paths arrive already normalised from `fetch_patch_deletes`;
        // the live manifest below deliberately spells its copy with `\`.
        let patch = vec![
            "stale/patch.dat".to_string(),
            "shared.dat".to_string(),
            "game/kept.dat".to_string(),
        ];
        let per_manifest = vec![
            (
                "game".to_string(),
                vec![live("game\\kept.dat"), live("live.dat")],
            ),
            ("en-us".to_string(), vec![live("en-us/old.dat")]),
        ];

        let stale = build_stale_list(deprecated.into(), patch, &per_manifest);

        assert_eq!(
            &stale[..],
            ["old/legacy.dll", "shared.dat", "stale/patch.dat"],
            "both lists contribute, live paths are kept, first sighting wins"
        );
    }

    /// A stale entry that differs from a live path only in case names the same
    /// file where the filesystem folds case, so it must be exempt — and two
    /// stale spellings of one file must be attempted once. On a case-sensitive
    /// host the variants are distinct paths and each survives on its own.
    #[test]
    fn a_case_variant_of_a_live_path_is_exempt_and_deduped() {
        fn live(rel: &str) -> SophonChunkFile {
            SophonChunkFile {
                file: rel.to_string(),
                ..Default::default()
            }
        }

        let deprecated: Vec<String> = vec!["GAME/FOO.DAT".to_string()];
        let patch = vec!["dup.dat".to_string(), "DUP.DAT".to_string()];
        let per_manifest = vec![("game".to_string(), vec![live("game/foo.dat")])];

        let stale = build_stale_list(deprecated.into(), patch, &per_manifest);

        if cfg!(windows) {
            assert_eq!(
                &stale[..],
                ["dup.dat"],
                "the case-variant live path is exempt and the duplicate is attempted once"
            );
        } else {
            assert_eq!(
                &stale[..],
                ["GAME/FOO.DAT", "dup.dat", "DUP.DAT"],
                "on a case-sensitive host each spelling is a distinct path"
            );
        }
    }

    /// A failed `create_dir_all` is a write-path failure (exit 3), not a bad
    /// request. The refusal carries the path and the underlying OS error so
    /// the caller can tell a full disk or a permissions problem from a typo.
    #[test]
    fn a_failed_game_dir_creation_is_a_write_failure_naming_the_path() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_repair", "mkdir_fail");
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"not a directory").expect("a regular file, not a directory");
        let game_dir = blocker.join("child");

        let ctx = crate::test_support::ctx_default(game_dir.clone());

        let err = prepare_install(&ctx, game_dir.clone(), false)
            .expect_err("a path under a regular file cannot be created");
        assert_eq!(err.exit_code, RunExit::Write);
        let msg = format!("{err:#}");
        assert!(msg.contains("create game dir"), "{msg}");
        assert!(
            msg.contains(game_dir.to_string_lossy().as_ref()),
            "the refusal names the path: {msg}"
        );
    }
}
