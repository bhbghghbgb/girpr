//! The post-repair purge pass and its blocking-pool spawns.

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;

use super::PostOutcome;
use crate::config::{RunCtx, RunFailure};
use crate::repair::purge;
use crate::repair::spawn_blocking_traced;
use crate::report::Summary;
use girpr_repair_plan::{PurgeKeys, PurgePlan};

/// Raise the run's purge walk facts to include one walk's counts.
///
/// The initial plan records its own `purge_errors`/`purge_hidden`; this
/// post-repair re-plan is a second walk whose failures would otherwise
/// never reach `SUMMARY`. Each fact takes the larger of the recorded and
/// the fresh count: a failure only the later walk meets is reported, a
/// failure both walks met (the same unreadable path, in a `--purge-only`
/// run) is reported once at its per-walk count rather than twice, and a
/// clean later walk never erases an earlier walk's failure.
fn refresh_purge_facts(summary: &mut Summary, plan: &PurgePlan) {
    if plan.errors > 0 {
        let recorded = summary.flags.purge_errors.unwrap_or(0).max(plan.errors);
        summary.flags.purge_errors = Some(recorded);
    }
    if plan.hidden > 0 {
        let recorded = summary.flags.purge_hidden.unwrap_or(0).max(plan.hidden);
        summary.flags.purge_hidden = Some(recorded);
    }
}

/// The post-repair files-cleanup, when `--purge-after` or `--purge-only`
/// asked for it.
///
/// Returns `Some` only when the pass ends the phase: a tripped delete ceiling.
/// A completed pass returns `None` and leaves `config.ini` handling to the
/// caller.
pub(super) async fn purge_after_pass(
    ctx: &RunCtx,
    game_dir: &Path,
    purge_keys: Option<Arc<PurgeKeys>>,
    before_purge: Option<&PurgePlan>,
    summary: &mut Summary,
) -> Result<Option<PostOutcome>, RunFailure> {
    if !(ctx.purge_after || ctx.purge_only) {
        return Ok(None);
    }
    let dry = ctx.dry_run;
    // The plan-derived keep inputs were folded once in the plan phase; only the
    // walked candidates are recomputed here.
    let keys = purge_keys.ok_or_else(|| {
        RunFailure::write(anyhow::anyhow!(
            "purge planning task started without the run's keyed keep sets"
        ))
    })?;
    let purge_game_dir = game_dir.to_path_buf();
    let purge_scope = ctx.path_scope.clone();
    let purge_plan =
        spawn_purge_plan(move || purge::plan_purge(&purge_game_dir, &keys, &purge_scope)).await?;
    // Record this walk's facts before any ceiling refusal: a walk failure
    // that only the post-repair pass meets must reach `SUMMARY`, not vanish
    // because the initial plan walked clean.
    refresh_purge_facts(summary, &purge_plan);
    // The post-repair re-plan is the only purge pass whose candidates were not
    // computed at assert time, so `--max-delete-bytes` is checked against it
    // again here. A successful repair promotes every `*_tmp` it creates (a
    // run that leaves one behind has already failed (`3`) or stopped (`5`),
    // both of which skip this phase), so the re-plan is usually smaller —
    // but bytes can also appear during the run, so growth past the up-front
    // total is warned about below rather than assumed away. The check is
    // here rather than assumed either way: deletion is the one irreversible
    // act in the tool, and with no ceiling set the re-check bounds nothing.
    // The same check refuses
    // an incomplete plan (`purge.errors > 0`) when a ceiling is set, because
    // its byte total is only a lower bound.
    if let Some(hit) = ctx.limits.check_delete(&purge_plan) {
        tracing::error!("limit exceeded: {hit}");
        // A dry run stops on the same bound as a real run: it cannot list an
        // after-pass it is not allowed to perform. The outcome keeps the
        // ceiling visible in `SUMMARY`, and the exit is the limit class in both
        // modes.
        return Ok(Some(PostOutcome::DeleteCeiling));
    }
    // Past the ceiling check, two shapes still deserve a warning rather than
    // a silent delete. A re-plan that grew past the up-front total deletes
    // bytes the pre-flight ceiling never bounded (the re-check above only
    // bounds them when a ceiling was asked for). And with no ceiling set, an
    // incomplete re-plan deletes against a lower-bound list — the refreshed
    // `purge_errors` fact above is what keeps that from ever being silent.
    if let Some(before) = before_purge
        && purge_plan.total_bytes > before.total_bytes
    {
        tracing::warn!(
            before_bytes = before.total_bytes,
            after_bytes = purge_plan.total_bytes,
            "post-repair purge candidates exceed the up-front plan total; \
             deleting against the post-repair list"
        );
    }
    if purge_plan.errors > 0 && ctx.limits.delete_bytes.is_none() {
        tracing::warn!(
            errors = purge_plan.errors,
            "post-repair purge plan is incomplete, so its byte total is only a \
             lower bound; deleting against it because no delete ceiling is set"
        );
    }
    // In a dry run nothing was deleted by the before pass, so its candidates
    // are still on disk and the after walk would name them a second time. Only
    // the *additional* candidates belong to the after pass; a real run has
    // already removed them and is unaffected. A candidate that appears between
    // the passes is still listed.
    //
    // The operator contract this produces: each candidate is named once per
    // run, and `apply_purge`'s "purge dry-run: N bytes would be freed" line is
    // per pass - emitted once for each pass that reaches the delete step,
    // including a pass with no candidates (a `0`-byte line). The zero line is
    // deliberate, not noise: it is the only evidence that the pass reached the
    // delete step and found nothing, as opposed to returning early like the
    // dedup path below. With both flags the before line covers what was
    // present before the repair; when every after-pass candidate was already
    // listed, the after pass returns before `apply_purge` and emits no second
    // byte line. Summing the per-pass byte lines therefore gives the run's
    // listing total, while the candidate lines are the exactly-once record.
    let mut all_already_listed = false;
    let mut purge_plan = purge_plan;
    if dry
        && ctx.purge_before
        && let Some(before) = before_purge
    {
        let listed: std::collections::HashSet<&Path> =
            before.files.iter().map(|c| c.path.as_path()).collect();
        let before_len = purge_plan.files.len();
        purge_plan
            .files
            .retain(|c| !listed.contains(c.path.as_path()));
        if purge_plan.files.len() != before_len {
            purge_plan.total_bytes = purge_plan
                .files
                .iter()
                .fold(0u64, |n, c| n.saturating_add(c.bytes));
            all_already_listed = purge_plan.files.is_empty();
        }
    }
    if all_already_listed {
        tracing::debug!(
            "purge dry-run: every after-pass candidate was already listed before the repair"
        );
        return Ok(None);
    }
    let bytes = spawn_apply_purge(purge_plan, dry).await?;
    // A dry run lists the candidates; nothing is deleted, so nothing may be
    // counted as freed space. `apply_purge` returns 0 in dry-run today, and the
    // gate keeps that invariant local to the counter as well.
    if !dry {
        summary.add_deleted_bytes(bytes);
    }
    Ok(None)
}

/// Run the blocking purge delete on the blocking pool. The plan is moved, not
/// cloned, so the worker threads only pay for the filesystem work.
async fn spawn_apply_purge(plan: PurgePlan, dry_run: bool) -> Result<u64, RunFailure> {
    run_purge_delete(move || purge::apply_purge(&plan, dry_run)).await
}

/// Run the blocking purge delete on its task and give its join failure the
/// run's write class.
///
/// Split from [`spawn_apply_purge`] so the exit-class decision is testable
/// without a filesystem that can make the delete panic, the same split
/// [`spawn_purge_plan`] already had.
async fn run_purge_delete(
    delete: impl FnOnce() -> Result<u64> + Send + 'static,
) -> Result<u64, RunFailure> {
    let wording =
        girpr_async_join::Wording::new("cleanup delete", girpr_async_join::DEFAULT_FALLBACK);
    spawn_blocking_traced(delete)
        .await
        .map_err(|e| {
            RunFailure::write(anyhow::anyhow!(
                "cleanup delete task failed during the post-repair cleanup: {}",
                girpr_async_join::join_failure(e, &wording)
            ))
        })?
        .map_err(RunFailure::write)
}

/// Run the blocking purge planner on its own task and give its join failure
/// the run's write class.
///
/// The split out of [`purge_after_pass`] keeps the exit-class decision testable
/// without a filesystem that can make the planner panic.
async fn spawn_purge_plan(
    planning: impl FnOnce() -> PurgePlan + Send + 'static,
) -> Result<PurgePlan, RunFailure> {
    let wording =
        girpr_async_join::Wording::new("purge planning", girpr_async_join::DEFAULT_FALLBACK);
    spawn_blocking_traced(planning).await.map_err(|e| {
        RunFailure::write(anyhow::anyhow!(
            "purge planning task failed before the post-repair cleanup: {}",
            girpr_async_join::join_failure(e, &wording)
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{purge_ctx, purge_keys};
    use super::*;
    use std::sync::atomic::Ordering;

    use girpr_repair_plan::PathScope;

    /// The post-repair re-plan's walk facts reach the flags the initial plan
    /// set: a later walk's larger failure count replaces the recorded one,
    /// a clean later walk erases nothing, and a fresh summary takes the
    /// later walk's counts verbatim.
    #[test]
    fn purge_facts_refresh_raises_recorded_counts_to_the_later_walk() {
        let mut summary = Summary::default();
        summary.flags.purge_errors = Some(2);
        summary.flags.purge_hidden = Some(3);

        refresh_purge_facts(
            &mut summary,
            &PurgePlan {
                errors: 5,
                hidden: 1,
                ..Default::default()
            },
        );
        assert_eq!(summary.flags.purge_errors, Some(5));
        assert_eq!(
            summary.flags.purge_hidden,
            Some(3),
            "a clean-er later walk does not erase the earlier hidden count"
        );

        refresh_purge_facts(&mut summary, &PurgePlan::default());
        assert_eq!(summary.flags.purge_errors, Some(5));
        assert_eq!(summary.flags.purge_hidden, Some(3));

        let mut fresh = Summary::default();
        refresh_purge_facts(
            &mut fresh,
            &PurgePlan {
                errors: 2,
                hidden: 4,
                ..Default::default()
            },
        );
        assert_eq!(fresh.flags.purge_errors, Some(2));
        assert_eq!(fresh.flags.purge_hidden, Some(4));
    }

    /// A dry run with both purge flags names each candidate once: the before
    /// pass lists what is on disk, and the after pass adds only what changed
    /// since. Nothing is deleted, so the before candidates are still there.
    #[tokio::test(flavor = "current_thread")]
    async fn a_dry_run_after_pass_lists_only_candidates_the_before_pass_did_not() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_post", "dry_purge_once");
        let base = &*dir;
        std::fs::write(base.join("orphan_before.dat"), b"a").unwrap();
        let keys = purge_keys();
        let before = purge::plan_purge(base, &keys, &PathScope::default());

        let (outcome, logs) = girpr_log::test_support::logs_of_async(async {
            purge::apply_purge(&before, true).unwrap();
            std::fs::write(base.join("orphan_after.dat"), b"bb").unwrap();
            let mut ctx = purge_ctx(base.to_path_buf());
            ctx.dry_run = true;
            ctx.purge_before = true;
            ctx.purge_after = true;
            let mut summary = Summary::new();
            purge_after_pass(
                &ctx,
                base,
                Some(Arc::clone(&keys)),
                Some(&before),
                &mut summary,
            )
            .await
            .unwrap()
        })
        .await;
        assert_eq!(outcome, None, "the pass completed without a ceiling");

        assert_eq!(
            logs.matches("would purge extra").count(),
            2,
            "each candidate is named once: {logs}"
        );
        assert_eq!(
            logs.matches("orphan_before.dat").count(),
            1,
            "the before candidate is not listed again: {logs}"
        );
        assert_eq!(
            logs.matches("orphan_after.dat").count(),
            1,
            "the candidate that appeared between passes is listed: {logs}"
        );
        assert!(base.join("orphan_before.dat").exists());
        assert!(base.join("orphan_after.dat").exists());
    }

    /// A dry run stops on the post-repair delete ceiling with the same limit
    /// class as a real run. It does not log an error and then exit clean.
    #[tokio::test]
    async fn a_dry_run_post_delete_ceiling_is_a_limit() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_post", "dry_delete_ceiling");
        let base = &*dir;
        std::fs::write(base.join("orphan.dat"), b"12345").unwrap();
        let mut ctx = purge_ctx(base.to_path_buf());
        ctx.dry_run = true;
        ctx.purge_after = true;
        ctx.limits.delete_bytes = Some(1);
        let mut summary = Summary::new();

        let outcome = purge_after_pass(&ctx, base, Some(purge_keys()), None, &mut summary)
            .await
            .unwrap();

        assert_eq!(
            outcome,
            Some(PostOutcome::DeleteCeiling),
            "a tripped ceiling is not a successful dry run"
        );
        assert!(
            base.join("orphan.dat").exists(),
            "the dry run deleted nothing"
        );
        assert_eq!(summary.deleted_extra_bytes.load(Ordering::Relaxed), 0);
    }

    /// A post-repair re-plan that cannot complete is the same write-class
    /// failure in a dry run as in a real one; the dry run did not cause it.
    /// The panicking task's own payload is the reason reported, under this
    /// site's label and prefix.
    #[tokio::test]
    async fn a_failed_post_purge_plan_is_a_write_failure_for_a_dry_run() {
        let failure = spawn_purge_plan(|| panic!("injected purge planning failure"))
            .await
            .expect_err("a panicked planning task is a failure");
        assert_eq!(failure.exit_code, crate::config::RunExit::Write);
        let text = failure.source.to_string();
        assert!(
            text.contains("post-repair cleanup"),
            "the failure names the pass: {failure}"
        );
        assert!(
            text.starts_with(
                "purge planning task failed before the post-repair cleanup: \
                 the purge planning task panicked:"
            ),
            "the failure keeps its prefix and label: {text}"
        );
        assert!(
            text.contains("injected purge planning failure"),
            "the payload is kept, not the generic task label: {text}"
        );
    }

    /// A planning task that panics with a non-string payload is marked with
    /// the fallback and its payload type, never silently the bare fallback.
    #[tokio::test]
    async fn a_non_string_post_purge_plan_panic_is_marked() {
        let failure = spawn_purge_plan(|| std::panic::panic_any(42u32))
            .await
            .expect_err("a panicked planning task is a failure");
        assert_eq!(failure.exit_code, crate::config::RunExit::Write);
        let text = failure.source.to_string();
        assert!(
            text.starts_with("purge planning task failed before the post-repair cleanup:"),
            "the failure keeps its prefix: {text}"
        );
        assert!(
            text.contains("the purge planning task panicked:"),
            "the failure keeps its label: {text}"
        );
        assert!(
            text.contains(girpr_async_join::DEFAULT_FALLBACK),
            "the non-string payload is marked with the fallback: {text}"
        );
        assert!(
            text.contains("TypeId"),
            "the payload type is marked: {text}"
        );
    }

    /// A cleanup delete task that panics is the same write-class failure,
    /// with the payload kept under this site's label and prefix.
    #[tokio::test]
    async fn a_failed_cleanup_delete_is_a_write_failure_keeping_its_payload() {
        let failure = run_purge_delete(|| panic!("injected cleanup delete failure"))
            .await
            .expect_err("a panicked delete task is a failure");
        assert_eq!(failure.exit_code, crate::config::RunExit::Write);
        let text = failure.source.to_string();
        assert!(
            text.starts_with(
                "cleanup delete task failed during the post-repair cleanup: \
                 the cleanup delete task panicked:"
            ),
            "the failure keeps its prefix and label: {text}"
        );
        assert!(
            text.contains("injected cleanup delete failure"),
            "the payload is kept, not the generic task label: {text}"
        );

        let failure = run_purge_delete(|| std::panic::panic_any(42u32))
            .await
            .expect_err("a panicked delete task is a failure");
        assert_eq!(failure.exit_code, crate::config::RunExit::Write);
        let text = failure.source.to_string();
        assert!(
            text.contains(girpr_async_join::DEFAULT_FALLBACK) && text.contains("TypeId"),
            "a non-string payload is marked, not silently the fallback: {text}"
        );
    }
}
