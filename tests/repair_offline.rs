//! Offline integration / e2e tests for `girpr`.
//!
//! Everything runs against a local mock HYP + Sophon server
//! (`mod common`, `127.0.0.1:<ephemeral>`). No external network is touched:
//! every `RunCtx` sets `endpoints.hyp_base_override` / `endpoints.sophon_base_override` to the
//! mock, so a sandbox without internet still passes. Three cases drive the
//! real binary instead, over those same overrides.
//!
//! This file covers the offline repair run and the run-level contract:
//! - the end-to-end repair of missing and corrupt files, and that a failed
//!   audio move is best-effort while the version still advances;
//! - `--dry-run` writes nothing;
//! - a manifest path that escapes the game dir, and a chunk range that
//!   overflows, are refused before any write;
//! - the per-file write counters and the `--repair-mode` group;
//! - the single-writer lock: a second run is refused, a scoped run takes the
//!   same lock, read-only modes skip it, and a pre-existing in-install lock
//!   file survives the cleanup;
//! - the non-chunk download mode is a usage refusal, including when the branch
//!   call also fails;
//! - manifest selection: no local build, build-order selection, an ignored
//!   category, and an unserved extra manifest.
//!
//! The scope, ceiling, plan-output, write-stop, read-only, and endpoint-override
//! cases live in their own integration files (`tests/repair_scope.rs`,
//! `tests/repair_limits.rs`, `tests/repair_plan.rs`, and so on).

// Tests assert with `unwrap`/`expect`; the lint is for code a user runs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{
    BranchFailure, ChunkSpec, ExtraManifestSpec, FileSpec, FixtureLatestManifest, FixtureSpec,
    GameFixture, LATEST_TAG, LOCAL_TAG, Lies, MockOpts, MockPatchBuild, MockPatchDiff, MockServer,
    assert_done_within_total, build_fixture, build_fixture_spec, ctx_for, field, load_counters,
    logs_of, md5hex, read_game_file, remove_run_lock, run, run_binary, scope, temp_dir,
    write_game_file, zstd_bytes,
};
use girpr::RunExit;
use girpr::test_support::{join_url, summary_record, take_repair_diagnostics};
use girpr_lock::Lock;
use girpr_repair_policy::RepairMode;
use std::sync::atomic::Ordering;

/// The extra latest-build manifest the fixture advertises under `field`.
///
/// Selection is by the field `getBuild` advertises, never by position: a
/// fixture that reorders its extra manifests must not swap the identities a
/// test asserts on.
fn extra_manifest<'a>(fx: &'a GameFixture, field: &str) -> &'a FixtureLatestManifest {
    fx.extra_latest_manifests
        .iter()
        .find(|m| m.matching_field == field)
        .unwrap_or_else(|| panic!("the fixture describes the {field} manifest"))
}

#[tokio::test]
async fn repairs_missing_and_corrupt_files_end_to_end() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("repair_ok");

    // The expected bytes come from the same fixture the mock serves.
    let foo = &fx.files[0];
    let bar = &fx.files[1];

    // bar intact -> skip; foo corrupt (same size, flipped tail) -> repair.
    write_game_file(&dir, &bar.rel, &bar.data);
    let mut bad_foo = foo.data.clone();
    for b in bad_foo.iter_mut().skip(64) {
        *b ^= 0xFF;
    }
    write_game_file(&dir, &foo.rel, &bad_foo);

    let (summary, code) = run(ctx_for(dir.to_path_buf(), &mock, 2))
        .await
        .expect("run must succeed");
    assert_eq!(code, RunExit::Success, "repair exit");
    assert_eq!(summary.total, 2);
    assert_eq!(summary.plan_file_count, 2);
    assert_done_within_total(&summary);
    let (skipped, repaired, failed, dl, _del) = load_counters(&summary);
    assert_eq!((skipped, repaired, failed), (1, 1, 0));
    assert!(dl > 0, "must have downloaded the bad chunk");

    // Bytes on disk now match the manifest; no `.tmp` leftovers.
    assert_eq!(read_game_file(&dir, &foo.rel).unwrap(), foo.data);
    assert_eq!(read_game_file(&dir, &bar.rel).unwrap(), bar.data);
    assert!(
        !dir.join("game").join("foo.dat.tmp").exists(),
        "tmp must be promoted"
    );
    // Version bumped to the mock latest tag.
    let cfg = std::fs::read_to_string(dir.join("config.ini")).expect("config.ini");
    assert!(cfg.contains(&format!("game_version={LATEST_TAG}")), "{cfg}");

    mock.stop();
}

#[tokio::test]
async fn a_failed_audio_move_is_best_effort_and_still_bumps_the_version() {
    // The audio move is housekeeping: a destination that refuses both the
    // rename and the copy must not fail the run, must keep the source, and
    // must not publish a partial file. The post-phase still reaches its
    // `config.ini` bump, because the repair itself completed.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx.clone(),
        MockOpts {
            cache_dir: "Audio/cache".to_string(),
            res_dir: "Audio/res".to_string(),
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("audio_move_failed");
    for f in &fx.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    write_game_file(&dir, "Audio/cache/a.pck", b"cache bytes");
    // A directory at the destination makes both the rename and the copy fail.
    std::fs::create_dir_all(dir.join("Audio/res/a.pck")).unwrap();

    let (_summary, code) = run(ctx_for(dir.to_path_buf(), &mock, 2))
        .await
        .expect("a refused audio move is not a run failure");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        read_game_file(&dir, "Audio/cache/a.pck").unwrap(),
        b"cache bytes",
        "the refused move keeps its source"
    );
    assert!(
        dir.join("Audio/res/a.pck").is_dir(),
        "the destination that refused the publish is untouched"
    );
    let cfg = std::fs::read_to_string(dir.join("config.ini")).expect("config.ini");
    assert!(
        cfg.contains(&format!("game_version={LATEST_TAG}")),
        "the completed repair still advances the version: {cfg}"
    );

    mock.stop();
}

#[tokio::test]
async fn dry_run_writes_nothing() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("dry_run");
    // foo missing entirely, bar intact.
    write_game_file(&dir, &fx.files[1].rel, &fx.files[1].data);

    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 2);
    ctx.dry_run = true;
    let (_summary, code) = run(ctx).await.expect("dry-run runs");
    assert_eq!(code, RunExit::Success);
    assert!(
        read_game_file(&dir, &fx.files[0].rel).is_none(),
        "dry-run must not create the missing file"
    );
    assert!(!dir.join("config.ini").exists());

    mock.stop();
}

#[tokio::test]
async fn a_manifest_path_that_escapes_the_game_dir_is_refused_before_any_write() {
    // The manifest is server data. Every spelling that `Path::join` would use
    // to replace the base — a parent traversal, a drive-relative `C:`, an
    // absolute POSIX path — must fail the plan (metadata, exit 2) before a
    // directory is created or a byte is written.
    for bad in ["../outside.dat", "C:evil.dat", "/abs/evil.dat"] {
        let fx = build_fixture_spec(&FixtureSpec::new(vec![FileSpec::new(
            bad,
            vec![ChunkSpec::new("chunk_evil", vec![0x45u8; 16], 0)],
        )]));
        let mock = MockServer::start(fx, MockOpts::default()).await;
        let dir = temp_dir("escape_manifest");
        let game = dir.join("install");

        let err = run(ctx_for(game.clone(), &mock, 1))
            .await
            .expect_err("an escaping manifest path is metadata");
        assert_eq!(err.exit_code, RunExit::Metadata, "{bad}");
        assert!(!game.exists(), "{bad}: the game dir must not be created");
        assert!(!dir.join("outside.dat").exists(), "{bad}: escaped write");
        assert!(!dir.join("evil.dat").exists(), "{bad}: escaped write");

        mock.stop();
    }
}

#[tokio::test]
async fn a_manifest_offset_overflow_refuses_the_plan_instead_of_panicking() {
    // A malformed range is a **plan** error (metadata, exit `2`) before any
    // mode runs, so there is no unrunnable plan to print and no file task to
    // panic or seek to `i64::MAX`.
    let fx = build_fixture_spec(
        &FixtureSpec::new(vec![FileSpec::new(
            "game/foo.dat",
            vec![ChunkSpec::new("chunk_foo0", vec![0x41u8; 64], 0)],
        )])
        .with_lies(Lies {
            huge_offset: vec!["chunk_foo0".into()],
            ..Default::default()
        }),
    );
    let mock = MockServer::start(fx, MockOpts::default()).await;
    let dir = temp_dir("huge_offset");
    let game = dir.join("install");
    let game_arg = game.to_string_lossy().into_owned();

    let (code, stdout, stderr) = run_binary(
        &[
            "--game-path",
            &game_arg,
            "--biz",
            "hk4e_global",
            "--jobs",
            "1",
            "--print-plan",
            "--hyp-base",
            &mock.hyp_base,
            "--sophon-base",
            &mock.sophon_base,
        ],
        &[],
    )
    .await;
    assert_eq!(code, 2, "a corrupt chunk range is metadata: {stderr}");
    assert!(
        !game.exists(),
        "the plan refusal must not create the game dir"
    );
    assert!(
        !dir.join("config.ini").exists(),
        "the version must not be bumped for a refused plan"
    );
    assert!(
        !stdout.contains("PLAN "),
        "an unrunnable plan must not be printed: {stdout}"
    );

    mock.stop();
}

#[tokio::test]
async fn the_run_counts_the_paths_it_used() {
    // The disk claim of the run, in two numbers: how many files were written
    // where they lie, and how many went through a `.tmp`.
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("mode_counts");
    write_game_file(&dir, &fx.files[1].rel, &fx.files[1].data);
    let mut half_bad = fx.files[0].data.clone();
    for b in half_bad.iter_mut().skip(64) {
        *b ^= 0xFF;
    }
    write_game_file(&dir, &fx.files[0].rel, &half_bad);

    // The default: in place.
    let (summary, code) = run(ctx_for(dir.to_path_buf(), &mock, 1))
        .await
        .expect("run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.files_inplace.load(Ordering::Relaxed), 1);
    assert_eq!(summary.files_temp.load(Ordering::Relaxed), 0);

    // The same file, forced through the temp path.
    let dir2 = temp_dir("mode_counts_temp");
    write_game_file(&dir2, &fx.files[1].rel, &fx.files[1].data);
    write_game_file(&dir2, &fx.files[0].rel, &half_bad);
    let mut ctx = ctx_for(dir2.to_path_buf(), &mock, 1);
    ctx.repair_mode = RepairMode::Temp;
    let (summary, code) = run(ctx).await.expect("temp run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.files_inplace.load(Ordering::Relaxed), 0);
    assert_eq!(summary.files_temp.load(Ordering::Relaxed), 1);
    // The temp path wrote the whole file; the in-place path wrote one chunk.
    assert_eq!(summary.write.settled(), 128);

    mock.stop();
}

#[tokio::test]
async fn the_repair_mode_group_is_emitted_only_when_the_flag_was_passed() {
    // The disk claim, on the data plane. The four keys travel together and
    // appear only when `--repair-mode` was passed, and `peak_mem_budget_bytes=`
    // only when a RAM budget was (`--max-global-mem-budget-bytes` or
    // `--max-job-mem-budget-bytes`): an unflagged run's line stays
    // byte-identical.
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("mode_group");
    write_game_file(&dir, &fx.files[1].rel, &fx.files[1].data);
    let mut half_bad = fx.files[0].data.clone();
    for b in half_bad.iter_mut().skip(64) {
        *b ^= 0xFF;
    }
    write_game_file(&dir, &fx.files[0].rel, &half_bad);

    // Unflagged: nothing.
    let (summary, code) = run(ctx_for(dir.to_path_buf(), &mock, 1))
        .await
        .expect("run");
    assert_eq!(code, RunExit::Success);
    let line = summary_record(&summary, code.code()).text();
    for k in [
        "repair_mode",
        "inplace",
        "temp",
        "kept_bytes",
        "peak_mem_budget_bytes",
    ] {
        assert!(
            !line.contains(k),
            "{k} must be absent when unflagged: {line}"
        );
    }

    // Flagged: the mode, the paths it used, and the bytes it kept.
    let dir2 = temp_dir("mode_group_flagged");
    write_game_file(&dir2, &fx.files[1].rel, &fx.files[1].data);
    write_game_file(&dir2, &fx.files[0].rel, &half_bad);
    let mut ctx = ctx_for(dir2.to_path_buf(), &mock, 1);
    ctx.repair_mode = RepairMode::Auto;
    ctx.repair_mode_explicit = true;
    let (summary, code) = run(ctx).await.expect("run");
    assert_eq!(code, RunExit::Success);
    let line = summary_record(&summary, code.code()).text();
    assert!(line.contains("repair_mode=auto"), "{line}");
    assert!(line.contains("inplace=1"), "{line}");
    assert!(line.contains("temp=0"), "{line}");
    // The file is 128 bytes and 64 of them were written: the other 64 were
    // already correct and were left alone.
    assert!(line.contains("kept_bytes=64"), "{line}");
    assert!(!line.contains("peak_mem_budget_bytes"), "{line}");

    // The RAM peak, with a RAM budget asked for: one case per flag. The
    // global pool is the compatibility pin (a zero pool still stages
    // nothing, S§R7); the per-job budget is the other flag and emits the
    // same key.
    for (tag, global) in [("mode_group_global", true), ("mode_group_job", false)] {
        let dir3 = temp_dir(tag);
        write_game_file(&dir3, &fx.files[1].rel, &fx.files[1].data);
        write_game_file(&dir3, &fx.files[0].rel, &half_bad);
        let mut ctx = ctx_for(dir3.to_path_buf(), &mock, 1);
        if global {
            ctx.limits.global_mem_budget_bytes = Some(0);
        } else {
            ctx.limits.job_mem_budget_bytes = Some(0);
        }
        let (summary, code) = run(ctx).await.expect("run");
        assert_eq!(code, RunExit::Success, "{tag}");
        let line = summary_record(&summary, code.code()).text();
        assert!(line.contains("peak_mem_budget_bytes=0"), "{tag}: {line}");
    }

    mock.stop();
}

#[tokio::test]
async fn a_second_run_against_the_same_install_is_refused() {
    // Two runs against one install can write conflicting bytes into the same
    // file. The lock is what stops the second one — and it stops it
    // loudly, by naming the file and the pid that holds it.
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("lock");
    write_game_file(&dir, &fx.files[1].rel, &fx.files[1].data);
    // Hold the lock, as a first run would.
    let _lock = Lock::acquire(&dir).expect("the lock is taken");
    let lock_path = _lock.path().to_path_buf();

    let err = run(ctx_for(dir.to_path_buf(), &mock, 1))
        .await
        .expect_err("the second run is refused");
    assert_eq!(
        err.exit_code,
        RunExit::Write,
        "a live lock is a write-path refusal"
    );
    let msg = format!("{:#}", err.source);
    assert!(
        msg.contains(lock_path.to_string_lossy().as_ref()),
        "the refusal names the file: {msg}"
    );
    // An exclusive OS lock can hide the body from another process; either
    // the pid or that fact is named.
    assert!(
        msg.contains(&std::process::id().to_string()) || msg.contains("body is unreadable"),
        "{msg}"
    );

    // A **scoped** run takes the same lock even though the lock file is
    // outside its include list; otherwise it could write beside the first run.
    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 1);
    ctx.path_scope = scope(&["game/foo.dat"], &[]);
    let err = run(ctx).await.expect_err("a scoped run is refused too");
    assert_eq!(
        err.exit_code,
        RunExit::Write,
        "a live lock is a write-path refusal"
    );

    // The lock is released when the run that holds it ends; the file is left
    // for the next run to reuse rather than unlinked under a racing opener.
    drop(_lock);
    assert!(lock_path.exists(), "the unlocked file stays in place");
    let (summary, code) = run(ctx_for(dir.to_path_buf(), &mock, 1))
        .await
        .expect("the next run is not refused");
    assert_eq!(code, RunExit::Success);
    // foo.dat was missing and is repaired; bar.dat was intact.
    assert_eq!(summary.files_skipped.load(Ordering::Relaxed), 1);
    assert_eq!(summary.files_repaired.load(Ordering::Relaxed), 1);

    mock.stop();
}

#[tokio::test]
async fn read_only_runs_do_not_take_the_lock() {
    // A held lock only refuses a run that mutates the install. Verification,
    // a dry run and a printed plan stay lock-free.
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("lock_readonly");
    for f in &fx.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    let _lock = Lock::acquire(&dir).expect("the lock is taken");

    let mut check = ctx_for(dir.to_path_buf(), &mock, 1);
    check.check_only = true;
    let (_, code) = run(check).await.expect("check-only ignores the lock");
    assert_eq!(code, RunExit::Success);

    let mut dry = ctx_for(dir.to_path_buf(), &mock, 1);
    dry.dry_run = true;
    let (_, code) = run(dry).await.expect("dry-run ignores the lock");
    assert_eq!(code, RunExit::Success);

    let mut plan = ctx_for(dir.to_path_buf(), &mock, 1);
    plan.print_plan = true;
    let (_, code) = run(plan).await.expect("print-plan ignores the lock");
    assert_eq!(code, RunExit::Success);

    drop(_lock);
    remove_run_lock(&dir);
    mock.stop();
}

#[tokio::test]
async fn a_preexisting_in_install_lock_survives_the_cleanup() {
    // The lock file at the game dir's root is the run's own lock, so the
    // files-cleanup must keep it: deleting the held file would let a second
    // run create a fresh one and lock that instead.
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("lock_purge");
    for f in &fx.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    write_game_file(&dir, "stray/orphan.dat", &[0x5Au8; 64]);
    let preexisting = dir.join("girpr.lock");
    std::fs::write(&preexisting, b"pid=1\n").unwrap();

    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 2);
    ctx.purge_after = true;
    // Call the library entry point directly: the harness `run` removes the
    // lock file after a run, which would hide whether the cleanup kept it.
    let (_, code) = girpr::run(ctx).await.expect("the purge runs");
    assert_eq!(code, RunExit::Success);
    // The run took this file as its lock and the cleanup kept that name.
    assert!(
        preexisting.exists(),
        "the in-install lock file is left alone"
    );
    remove_run_lock(&dir);
    assert!(
        read_game_file(&dir, "stray/orphan.dat").is_none(),
        "the orphan is still purged"
    );

    mock.stop();
}

/// The post-metadata-phase invariants shared by the branch-failure and
/// refused-mode cases below: when expected, the branch call was issued, no
/// `getBuild` followed the aborted metadata phase, and `config.ini` was not
/// bumped. Which checks run is per-case — complementary cases pin different
/// subsets (the mode refusals never issue a branch call; the retry cases pin
/// the branch *count* instead of the "issued" flag; the success case expects a
/// `getBuild`), so each caller passes `Some(msg)` only for the checks that were
/// true of it and `None` to omit the rest. `msg` is the original assertion's
/// diagnostic text, so folding these checks never weakens a failure message.
fn assert_metadata_phase_stopped(
    mock: &MockServer,
    dir: &std::path::Path,
    branch_issued_msg: Option<&str>,
    no_build_msg: Option<&str>,
    no_config_bump_msg: Option<&str>,
) {
    if let Some(msg) = branch_issued_msg {
        assert!(mock.first_target_with("getGameBranches").is_some(), "{msg}");
    }
    if let Some(msg) = no_build_msg {
        assert!(mock.first_target_with("getBuild").is_none(), "{msg}");
    }
    if let Some(msg) = no_config_bump_msg {
        assert!(!dir.join("config.ini").exists(), "{msg}");
    }
}

#[tokio::test]
async fn non_chunk_download_mode_is_a_usage_error() {
    // Only DOWNLOAD_MODE_CHUNK is patchable; FILE and LDIFF need the 7z/hdiff
    // paths v1 does not have, so the run must stop with exit 1 (not let getBuild
    // -202 turn it into a metadata error).
    for mode in ["DOWNLOAD_MODE_FILE", "DOWNLOAD_MODE_LDIFF", ""] {
        let fx = build_fixture();
        let mock = MockServer::start(
            fx.clone(),
            MockOpts {
                download_mode: Some(mode.to_string()),
                ..Default::default()
            },
        )
        .await;
        let dir = temp_dir("dlmode");
        for f in &fx.files {
            write_game_file(&dir, &f.rel, &f.data);
        }
        let err = run(ctx_for(dir.to_path_buf(), &mock, 1))
            .await
            .expect_err("non-chunk mode must fail");
        assert_eq!(
            err.exit_code,
            RunExit::Usage,
            "mode {mode:?} must be a usage error"
        );
        assert!(
            err.source.to_string().contains("not chunk mode"),
            "mode {mode:?}: {err}"
        );
        // No manifests were fetched and nothing was written. This refusal
        // never issues a branch call, so only the last two checks apply.
        let msg = format!("mode {mode:?}");
        assert_metadata_phase_stopped(&mock, &dir, None, Some(&msg), Some(&msg));
        mock.stop();
    }
}

#[tokio::test]
async fn non_chunk_mode_wins_over_a_failed_branch_call() {
    // The first wave issues both calls. A branch endpoint that fails must not
    // turn the authoritative mode refusal into a metadata error: the mode
    // check runs after the config answer but before the branch result is used,
    // and a failed branch call is dropped, so exit 1 wins over exit 2. This
    // holds for both a `500` (transient, retried to the cap; its non-JSON body
    // is never parsed) and a terminal retcode (final on the first attempt);
    // only the failure answer varies across the cases below.
    //
    // Holding the config answer until the branch answer is chosen pins the
    // branch as issued and failed, rather than leaving that to which request
    // the selector happens to poll first.
    struct Case {
        name: &'static str,
        failure: BranchFailure,
        // A terminal answer is a complete error with its own text; a non-JSON
        // answer never parses into one. The terminal case checks that its
        // branch error does not leak into / replace the mode refusal.
        expect_no_branch_endpoint_in_text: bool,
    }
    let cases = [
        Case {
            name: "dlmode_branch",
            failure: BranchFailure::NonJson,
            expect_no_branch_endpoint_in_text: false,
        },
        Case {
            name: "dlmode_branch_terminal",
            failure: BranchFailure::terminal(-1001),
            expect_no_branch_endpoint_in_text: true,
        },
    ];
    for case in &cases {
        let fx = build_fixture();
        let mock = MockServer::start(
            fx.clone(),
            MockOpts {
                download_mode: Some("DOWNLOAD_MODE_FILE".to_string()),
                branch_failure: case.failure,
                config_after_branches: true,
                ..Default::default()
            },
        )
        .await;
        let dir = temp_dir(case.name);
        let err = run(ctx_for(dir.to_path_buf(), &mock, 1))
            .await
            .expect_err("non-chunk mode must fail");
        assert_eq!(
            err.exit_code,
            RunExit::Usage,
            "{}: the mode refusal wins: {err:#}",
            case.name
        );
        assert!(
            err.source.to_string().contains("not chunk mode"),
            "{}: the refusal is the mode one, not the branch one: {err:#}",
            case.name
        );
        if case.expect_no_branch_endpoint_in_text {
            assert!(
                !err.source.to_string().contains("getGameBranches"),
                "{}: the terminal branch error must not replace the mode refusal: {err:#}",
                case.name
            );
        }
        // This case pins the branch as issued-and-discarded plus no build;
        // config bump is not part of this whole-fixture refusal case.
        assert_metadata_phase_stopped(
            &mock,
            &dir,
            Some(&format!(
                "{}: the branch call was issued and then discarded",
                case.name
            )),
            Some(&format!(
                "{}: no build call may follow a refused mode",
                case.name
            )),
            None,
        );

        mock.stop();
    }
}

#[tokio::test]
async fn a_non_json_branch_body_is_metadata_under_chunk_mode() {
    // Under the mode this tool implements, a failing branch answer is a
    // metadata failure that names the branch call. The fixture answers `500`:
    // the status gate reads it before the body, and the shared classifier calls
    // it transient, so the call is retried to the five-attempt cap and the
    // non-JSON body is never parsed. The run must still stop before any build
    // or write.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx.clone(),
        MockOpts {
            branch_failure: BranchFailure::NonJson,
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("branch_fatal_metadata");
    for f in &fx.files {
        write_game_file(&dir, &f.rel, &f.data);
    }

    let err = run(ctx_for(dir.to_path_buf(), &mock, 1))
        .await
        .expect_err("a fatal branch failure must stop the run");
    assert_eq!(
        err.exit_code,
        RunExit::Metadata,
        "a refused branch call is metadata: {err:#}"
    );
    let text = format!("{:#}", err);
    assert!(text.contains("getGameBranches"), "{text}");
    assert!(
        !text.contains("getGameConfigs"),
        "the config call succeeded, so it must not be blamed: {text}"
    );
    assert_metadata_phase_stopped(
        &mock,
        &dir,
        None,
        Some("no build call may follow a failed branch call"),
        Some("the version must not be bumped for a failed metadata phase"),
    );
    let branch_requests = mock
        .request_targets()
        .iter()
        .filter(|target| target.contains("getGameBranches"))
        .count();
    assert_eq!(
        branch_requests, 5,
        "a 500 is transient, so the call is bounded by the five-attempt cap"
    );
    assert!(
        text.contains("after 5 attempts"),
        "the exhausted retries are reported, not hidden: {text}"
    );

    mock.stop();
}

#[tokio::test]
async fn a_200_non_json_branch_body_is_parse_fatal_on_the_first_attempt() {
    // `BranchFailure::NonJson` is a transient `500` whose non-JSON body the
    // status gate discards before parsing. Its complement answers `200` with a
    // genuinely non-JSON body: the status gate passes, the body is parsed, and
    // a parse failure is fatal on the first attempt. This keeps that behaviour
    // directly testable. The run must still stop before any build or write.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx.clone(),
        MockOpts {
            branch_failure: BranchFailure::NonJson200,
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("branch_parse_fatal");
    for f in &fx.files {
        write_game_file(&dir, &f.rel, &f.data);
    }

    let err = run(ctx_for(dir.to_path_buf(), &mock, 1))
        .await
        .expect_err("a parse-fatal branch body must stop the run");
    assert_eq!(
        err.exit_code,
        RunExit::Metadata,
        "a refused branch call is metadata: {err:#}"
    );
    let text = format!("{:#}", err);
    assert!(
        text.contains("getGameBranches") && text.contains("parse hyp wrapper"),
        "the parse error must name the branch call: {text}"
    );
    assert!(
        !text.contains("getGameConfigs"),
        "the config call succeeded, so it must not be blamed: {text}"
    );
    assert_metadata_phase_stopped(
        &mock,
        &dir,
        Some("the branch call was issued"),
        Some("no build call may follow a failed branch call"),
        Some("the version must not be bumped for a failed metadata phase"),
    );
    let branch_requests = mock
        .request_targets()
        .iter()
        .filter(|target| target.contains("getGameBranches"))
        .count();
    assert_eq!(
        branch_requests, 1,
        "a parse failure is fatal on the first attempt, not retried"
    );
    assert!(
        !text.contains("after 5 attempts"),
        "no retry budget is spent on a deterministic parse failure: {text}"
    );

    mock.stop();
}

#[tokio::test]
async fn a_retryable_branch_failure_is_retried_then_succeeds() {
    // A JSON wrapper with a non-terminal retcode is transient: the client
    // retries it and takes the next (successful) answer, so the run proceeds.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx.clone(),
        MockOpts {
            branch_failure: BranchFailure::Retryable { calls: 2 },
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("branch_retry_succeeds");

    let (_, code) = run(ctx_for(dir.to_path_buf(), &mock, 1))
        .await
        .expect("the third branch answer succeeds");
    assert_eq!(code, RunExit::Success);

    let branch_requests = mock
        .request_targets()
        .iter()
        .filter(|target| target.contains("getGameBranches"))
        .count();
    assert_eq!(
        branch_requests, 3,
        "two retryable answers and then the successful one"
    );
    assert!(
        mock.first_target_with("getBuild").is_some(),
        "the run must proceed once the branch answers"
    );

    mock.stop();
}

#[tokio::test]
async fn a_retryable_branch_failure_exhausts_the_retry_budget() {
    // The same retryable body on every attempt: the client gives up after its
    // five attempts and the run reports a metadata failure naming the branch
    // call, before any build request or write.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx.clone(),
        MockOpts {
            branch_failure: BranchFailure::Retryable { calls: 5 },
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("branch_retry_exhausted");

    let err = run(ctx_for(dir.to_path_buf(), &mock, 1))
        .await
        .expect_err("a persistently retryable branch answer must stop the run");
    assert_eq!(err.exit_code, RunExit::Metadata);
    let text = format!("{:#}", err);
    assert!(text.contains("getGameBranches"), "{text}");
    assert!(text.contains("after 5 attempts"), "{text}");
    assert!(text.contains("-1"), "the last retcode is reported: {text}");

    let branch_requests = mock
        .request_targets()
        .iter()
        .filter(|target| target.contains("getGameBranches"))
        .count();
    assert_eq!(
        branch_requests, 5,
        "the client's whole retry budget is used"
    );
    assert_metadata_phase_stopped(
        &mock,
        &dir,
        None,
        Some("no build call may follow a failed branch call"),
        Some("the version must not be bumped for a failed metadata phase"),
    );

    mock.stop();
}

#[tokio::test]
async fn a_retried_config_call_after_the_branch_still_answers() {
    // The branch answer is a fact that stays true, not a one-shot permit. A
    // config call that is retried after the branch was already served must
    // answer instead of waiting for another branch response that never comes.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx.clone(),
        MockOpts {
            config_after_branches: true,
            ..Default::default()
        },
    )
    .await;
    let client = reqwest::Client::new();
    let branch = client
        .get(format!("{}/getGameBranches", mock.hyp_base))
        .send()
        .await
        .expect("branch answers");
    assert!(branch.status().is_success(), "{:?}", branch.status());

    let config_url = format!("{}/getGameConfigs", mock.hyp_base);
    for attempt in 0..2 {
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            client.get(&config_url).send(),
        )
        .await
        .unwrap_or_else(|_| panic!("config attempt {attempt} hung"));
        let response = response.expect("config answers");
        assert!(
            response.status().is_success(),
            "attempt {attempt}: {:?}",
            response.status()
        );
    }

    mock.stop();
}

#[tokio::test]
async fn a_run_without_a_local_version_issues_only_the_latest_build() {
    // A fresh install has no `config.ini`, so there is no local tag to ask
    // for: the second build call is not merely allowed to fail, it must not
    // be issued at all.
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("no_local_build");
    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 1);
    ctx.print_plan = true;
    let (summary, code) = run(ctx).await.expect("print-plan runs");
    assert_eq!(code, RunExit::Success);
    let builds = mock
        .request_targets()
        .into_iter()
        .filter(|t| t.contains("getBuild"))
        .collect::<Vec<_>>();
    assert_eq!(
        builds.len(),
        1,
        "only the latest build is fetched: {builds:?}"
    );
    assert!(
        !builds[0].contains("tag="),
        "the one build request is the latest (tag omitted): {builds:?}"
    );
    assert!(
        summary.flags.local_manifest.is_none(),
        "no local version means no lookup to report"
    );

    mock.stop();
}

#[tokio::test]
async fn an_up_to_date_install_fetches_the_manifest_only_once() {
    // config.ini at `latest` means the local version already equals the
    // requested tag. The local build would describe that same build, so its
    // manifest is redundant: one fan-out must serve both the plan and the
    // reuse map. The estimate still has to be exact (an up-to-date plan needs
    // no download), which is why the reuse information is rebuilt from the
    // already-fetched latest manifests instead of dropped.
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("current_install_manifest_once");
    for f in &fx.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    std::fs::write(
        dir.join("config.ini"),
        format!("[General]\ngame_version={LATEST_TAG}\n"),
    )
    .unwrap();
    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 1);
    ctx.print_plan = true;
    ctx.limits.download_bytes = Some(1);
    let (summary, code) = run(ctx).await.expect("print-plan runs");
    assert_eq!(code, RunExit::Success);
    let manifests = mock
        .request_targets()
        .into_iter()
        .filter(|t| t.contains("/manifests/"))
        .collect::<Vec<_>>();
    assert_eq!(
        manifests.len(),
        1,
        "only the latest manifest fan-out is issued: {manifests:?}"
    );
    assert_eq!(
        summary.flags.plan_download_bytes,
        Some(0),
        "the reuse map is still complete, so the estimate stays exact"
    );

    mock.stop();
}

#[tokio::test]
async fn several_latest_manifests_are_selected_in_build_order() {
    // The build advertises four manifests: the primary `game`, an unselected
    // audio field, and two ordinary fields that describe the same path. Every
    // selected manifest contributes its own files, but when two describe the
    // same path the earlier selection wins — and an unselected audio field is
    // never fetched at all.
    let fx = build_fixture_spec(
        &FixtureSpec::new(vec![FileSpec::new(
            "game/base.dat",
            vec![ChunkSpec::new("chunk_base", vec![0x41u8; 32], 0)],
        )])
        .with_extra_manifest(ExtraManifestSpec::new(
            "en-us",
            vec![FileSpec::new(
                "audio/english.dat",
                vec![ChunkSpec::new("chunk_en", vec![0x45u8; 16], 0)],
            )],
        ))
        .with_extra_manifest(ExtraManifestSpec::new(
            "alpha",
            vec![FileSpec::new(
                "game/shared.dat",
                vec![ChunkSpec::new("chunk_alpha_shared", vec![0xAAu8; 48], 0)],
            )],
        ))
        .with_extra_manifest(ExtraManifestSpec::new(
            "beta",
            vec![
                FileSpec::new(
                    "game/shared.dat",
                    vec![ChunkSpec::new("chunk_beta_shared", vec![0xBBu8; 48], 0)],
                ),
                FileSpec::new(
                    "game/beta_only.dat",
                    vec![ChunkSpec::new("chunk_beta_only", vec![0xCCu8; 16], 0)],
                ),
            ],
        )),
    );
    let en_id = extra_manifest(&fx, "en-us").id.clone();
    let alpha_id = extra_manifest(&fx, "alpha").id.clone();
    let beta_id = extra_manifest(&fx, "beta").id.clone();
    let mock = MockServer::start(fx, MockOpts::default()).await;
    let dir = temp_dir("multi_manifest_order");

    // Explicit `--audio none` makes the audio manifest's exclusion a fact of
    // the fixture rather than of the absent scan file's default.
    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 1);
    ctx.audio_explicit = true;
    ctx.audio.clear();
    let (summary, code) = run(ctx).await.expect("the multi-manifest run succeeds");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.total, 3, "base + shared + beta_only");
    assert_eq!(summary.plan_file_count, 3);
    assert_done_within_total(&summary);
    assert_eq!(summary.files_repaired.load(Ordering::Relaxed), 3);

    // Both selected manifests contributed, and the earlier selection's claim
    // about the shared path is the one that was written.
    assert_eq!(
        read_game_file(&dir, "game/base.dat").unwrap(),
        vec![0x41u8; 32]
    );
    assert_eq!(
        read_game_file(&dir, "game/shared.dat").unwrap(),
        vec![0xAAu8; 48],
        "alpha is selected before beta, so alpha's shared path wins"
    );
    assert_eq!(
        read_game_file(&dir, "game/beta_only.dat").unwrap(),
        vec![0xCCu8; 16]
    );
    assert!(
        read_game_file(&dir, "audio/english.dat").is_none(),
        "an unselected audio manifest must not contribute files"
    );

    // Only the selected manifests were requested, and only the chunks of the
    // files the plan kept were downloaded.
    let targets = mock.request_targets();
    assert!(
        targets.iter().any(|t| t.ends_with(&alpha_id)),
        "{targets:?}"
    );
    assert!(targets.iter().any(|t| t.ends_with(&beta_id)), "{targets:?}");
    assert!(
        !targets.iter().any(|t| t.ends_with(&en_id)),
        "the unselected audio manifest was fetched: {targets:?}"
    );
    let hits = mock.chunk_hits();
    assert!(hits.iter().any(|id| id == "chunk_alpha_shared"), "{hits:?}");
    assert!(hits.iter().any(|id| id == "chunk_beta_only"), "{hits:?}");
    assert!(
        !hits.iter().any(|id| id == "chunk_beta_shared"),
        "the duplicate path from the later manifest was dropped: {hits:?}"
    );
    assert!(
        !hits.iter().any(|id| id == "chunk_en"),
        "the unselected audio chunk was fetched: {hits:?}"
    );

    mock.stop();
}

#[tokio::test]
async fn a_failed_selected_manifest_fails_the_binary_without_a_fallback() {
    // The build advertises the primary `game` manifest and a second selected
    // field whose body is gone. The run must fail as metadata (exit 2) instead
    // of quietly planning only the manifest that did answer.
    let fx = build_fixture_spec(
        &FixtureSpec::new(vec![FileSpec::new(
            "game/base.dat",
            vec![ChunkSpec::new("chunk_base", vec![0x41u8; 32], 0)],
        )])
        .with_extra_manifest(
            ExtraManifestSpec::new(
                "extra",
                vec![FileSpec::new(
                    "game/extra.dat",
                    vec![ChunkSpec::new("chunk_extra", vec![0x5Au8; 16], 0)],
                )],
            )
            .not_served(),
        ),
    );
    let game_id = fx.manifest_id.clone();
    let extra_id = extra_manifest(&fx, "extra").id.clone();
    let mock = MockServer::start(fx, MockOpts::default()).await;
    let dir = temp_dir("manifest_fallback");
    let game = dir.join("install");
    let game_arg = game.to_string_lossy().into_owned();

    let (code, stdout, stderr) = run_binary(
        &[
            "--game-path",
            &game_arg,
            "--biz",
            "hk4e_global",
            "--jobs",
            "1",
            "--hyp-base",
            &mock.hyp_base,
            "--sophon-base",
            &mock.sophon_base,
        ],
        &[],
    )
    .await;

    assert_eq!(
        code, 2,
        "a selected manifest that is gone is metadata: {stderr}"
    );
    assert!(
        stderr.contains("manifest extra"),
        "the failing manifest is named: {stderr}"
    );
    assert!(
        stderr.contains("404"),
        "the failure is the missing body: {stderr}"
    );
    let fatal = stderr
        .lines()
        .find(|line| line.starts_with("FATAL"))
        .unwrap_or_else(|| panic!("a fatal error line: {stderr}"));
    assert!(
        !fatal.contains("manifest game"),
        "the successful manifest must not be blamed: {fatal}"
    );
    assert!(
        !stdout.contains("SUMMARY"),
        "a failed plan must not emit a success summary: {stdout}"
    );
    assert!(!game.exists(), "the plan failed before any write");
    assert!(
        !dir.join("config.ini").exists(),
        "the version was not bumped"
    );
    assert!(
        read_game_file(&dir, "game/extra.dat").is_none(),
        "nothing from the failed manifest was written"
    );

    // Both selected manifests were requested: the run did not skip the failing
    // one, and did not fall back to the one that succeeded.
    let targets = mock.request_targets();
    assert!(targets.iter().any(|t| t.ends_with(&game_id)), "{targets:?}");
    assert!(
        targets.iter().any(|t| t.ends_with(&extra_id)),
        "{targets:?}"
    );

    mock.stop();
}

#[tokio::test]
async fn an_ignored_manifest_category_is_not_planned_by_the_binary() {
    // The `res_category_dir` ignore list drops a manifest by its
    // `category_id` as well as by its `matching_field`. This fixture advertises
    // the category under a field the ignore file does not name, so only the
    // category id can be what excludes it.
    let fx = build_fixture_spec(
        &FixtureSpec::new(vec![FileSpec::new(
            "game/base.dat",
            vec![ChunkSpec::new("chunk_base", vec![0x41u8; 32], 0)],
        )])
        .with_extra_manifest(
            ExtraManifestSpec::new(
                "extra",
                vec![FileSpec::new(
                    "game/skipped.dat",
                    vec![ChunkSpec::new("chunk_skipped", vec![0x5Au8; 16], 0)],
                )],
            )
            .with_category_id("10302"),
        ),
    );
    let extra_id = extra_manifest(&fx, "extra").id.clone();
    let mock = MockServer::start(
        fx,
        MockOpts {
            res_category_dir: "res_category.txt".to_string(),
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("ignored_manifest");
    write_game_file(
        &dir,
        "res_category.txt",
        br#"{"category":"10302","is_delete":true}"#,
    );
    let game_arg = dir.to_string_lossy().into_owned();

    let (code, stdout, stderr) = run_binary(
        &[
            "--game-path",
            &game_arg,
            "--biz",
            "hk4e_global",
            "--jobs",
            "1",
            "--hyp-base",
            &mock.hyp_base,
            "--sophon-base",
            &mock.sophon_base,
        ],
        &[],
    )
    .await;
    assert_eq!(
        code, 0,
        "an ignored manifest is not an error: {stderr}\n{stdout}"
    );

    let summary = stdout
        .lines()
        .find(|line| line.starts_with("SUMMARY "))
        .unwrap_or_else(|| panic!("the run ends with a SUMMARY: {stdout}"));
    assert_eq!(
        field(summary, "total"),
        1,
        "only game/base.dat is planned: {summary}"
    );
    assert_eq!(field(summary, "repaired"), 1, "{summary}");
    assert_eq!(field(summary, "failed"), 0, "{summary}");

    assert_eq!(
        read_game_file(&dir, "game/base.dat").unwrap(),
        vec![0x41u8; 32]
    );
    assert!(
        read_game_file(&dir, "game/skipped.dat").is_none(),
        "the ignored manifest contributes no files"
    );

    let targets = mock.request_targets();
    assert!(
        !targets.iter().any(|t| t.ends_with(&extra_id)),
        "the ignored manifest was fetched: {targets:?}"
    );
    assert!(
        !mock.chunk_hits().iter().any(|id| id == "chunk_skipped"),
        "the ignored manifest's chunk was fetched"
    );

    mock.stop();
}

#[tokio::test]
async fn an_unserved_extra_manifest_contributes_no_chunk_bytes() {
    // A manifest that `getBuild` advertises but the origin does not serve is
    // a `404` for its body, so nothing can ever reference its chunks. Its
    // manifest body is still built (it is advertised), but the chunk route
    // must not publish bytes no reachable manifest names — including when it
    // names an id the served side already uses with different bytes.
    let fx = build_fixture_spec(
        &FixtureSpec::new(vec![FileSpec::new(
            "game/base.dat",
            vec![ChunkSpec::new("chunk_shared", vec![0x41u8; 16], 0)],
        )])
        .with_extra_manifest(
            ExtraManifestSpec::new(
                "gone",
                vec![FileSpec::new(
                    "game/gone.dat",
                    vec![
                        // The same id as the served manifest, with different
                        // bytes: merging the absent manifest's chunks would
                        // replace the bytes the served manifest published.
                        ChunkSpec::new("chunk_shared", vec![0x47u8; 16], 0),
                        ChunkSpec::new("chunk_gone", vec![0x47u8; 16], 16),
                    ],
                )],
            )
            .not_served(),
        )
        .with_extra_manifest(ExtraManifestSpec::new(
            "kept",
            vec![FileSpec::new(
                "game/kept.dat",
                vec![ChunkSpec::new("chunk_kept", vec![0x4Bu8; 16], 0)],
            )],
        )),
    );
    let gone_id = extra_manifest(&fx, "gone").id.clone();
    let kept_id = extra_manifest(&fx, "kept").id.clone();
    // The mock serves this body for the kept manifest's route, so the `200`
    // below can be checked against the bytes the fixture published rather than
    // against the status alone.
    let kept_bytes = extra_manifest(&fx, "kept").zstd.clone();

    // The store is what the mock serves: the shared id must still hold the
    // served manifest's bytes, not the absent one's, and the absent-only id
    // must not be published at all.
    let served = fx
        .chunk_store
        .get("chunk_shared")
        .expect("the served manifest publishes its chunk");
    let served = zstd::stream::decode_all(std::io::Cursor::new(served.clone()))
        .expect("the served chunk is a zstd frame");
    assert_eq!(
        served,
        vec![0x41u8; 16],
        "the unserved manifest must not overwrite a served chunk"
    );
    assert!(fx.chunk_store.contains_key("chunk_kept"));
    assert!(
        !fx.chunk_store.contains_key("chunk_gone"),
        "an absent manifest's chunks are unreachable"
    );
    assert!(!fx.corrupt_chunk_store.contains_key("chunk_gone"));

    // The advertisement is the mock's own `getBuild` answer, not a restatement
    // of the fixture description: both extras are present under the identities
    // the build publishes.
    let mock = MockServer::start(fx, MockOpts::default()).await;
    let client = reqwest::Client::new();
    let response = client
        .get(format!("{}/getBuild", mock.sophon_base))
        .send()
        .await
        .expect("getBuild answers");
    let body_bytes = response.bytes().await.expect("getBuild body");
    let body: serde_json::Value = serde_json::from_slice(&body_bytes).expect("getBuild is JSON");
    let manifests = body["data"]["manifests"]
        .as_array()
        .expect("a manifests array");
    let advertised: Vec<(&str, &str)> = manifests
        .iter()
        .map(|m| {
            (
                m["matching_field"]
                    .as_str()
                    .expect("a matching_field per manifest"),
                m["manifest"]["id"].as_str().expect("an id per manifest"),
            )
        })
        .collect();
    assert!(
        advertised.contains(&("gone", gone_id.as_str())),
        "the absent manifest is still advertised: {advertised:?}"
    );
    assert!(
        advertised.contains(&("kept", kept_id.as_str())),
        "the served extra manifest is advertised: {advertised:?}"
    );

    // Servability follows the advertisement: asking the URL the build
    // publishes for each manifest gets the body the origin has, so the absent
    // one is a `404` and the kept one is a `200` carrying the fixture's bytes.
    // The URL is production's join of a manifest prefix and id.
    let body_url = |field: &str| {
        let manifest = manifests
            .iter()
            .find(|m| m["matching_field"].as_str() == Some(field))
            .unwrap_or_else(|| panic!("the build advertises {field}: {advertised:?}"));
        let prefix = manifest["manifest_download"]["url_prefix"]
            .as_str()
            .expect("a manifest url_prefix per manifest");
        let id = manifest["manifest"]["id"]
            .as_str()
            .expect("an id per manifest");
        join_url(prefix, id).expect("manifest blob url")
    };
    let kept_body = client
        .get(body_url("kept"))
        .send()
        .await
        .expect("the kept manifest route answers");
    assert_eq!(
        kept_body.status(),
        reqwest::StatusCode::OK,
        "the advertised kept manifest is served"
    );
    let kept_body = kept_body
        .bytes()
        .await
        .expect("the kept manifest body is readable");
    assert_eq!(
        kept_body.as_ref(),
        kept_bytes.as_slice(),
        "the kept route serves the fixture's manifest bytes"
    );
    let gone_body = client
        .get(body_url("gone"))
        .send()
        .await
        .expect("the gone manifest route answers");
    assert_eq!(
        gone_body.status(),
        reqwest::StatusCode::NOT_FOUND,
        "the advertised gone manifest is not served"
    );

    mock.stop();
}

// ---------------------------------------------------------------------------
// Patch executor wiring: candidates derived in the plan, bundles fetched
// in the execute half, slices applied by the executor (fallback to chunk
// writing on every refusal). Each case scripts its patch build on the
// mock and names the local tag in the branch's `diff_tags`. The slices
// are hand-encoded by the test-local encoder below (mirroring the
// hdiffpatch crate's vector encoder); the wire spelling itself is
// pinned against real `hdiffz` output by that crate's oracle vectors
// (`app/hdiffpatch/tests/vectors.rs`), so a shared misunderstanding
// between this encoder and the applier cannot pass both suites.
// ---------------------------------------------------------------------------

/// Pack one tagged varint the upstream way (mirrors the hdiffpatch crate's
/// vector encoder): 7-bit groups big-endian, first byte carrying
/// `7 - tag_bits` value bits plus a continuation bit, tag in the top bits.
fn pack_varint(out: &mut Vec<u8>, mut value: u64, tag: u64, tag_bits: u32) {
    let value_bits = 7 - tag_bits;
    let first_max = (1u64 << value_bits) - 1;
    let mut rest: Vec<u8> = Vec::new();
    while value > first_max {
        rest.push((value & 0x7f) as u8);
        value >>= 7;
    }
    let mut first = value as u8;
    if !rest.is_empty() {
        first |= 1u8 << value_bits;
    }
    if tag_bits > 0 {
        first |= (tag as u8) << (8 - tag_bits);
    }
    out.push(first);
    let n = rest.len();
    for (i, group) in rest.iter().rev().enumerate() {
        let mut byte = *group;
        if i + 1 < n {
            byte |= 0x80;
        }
        out.push(byte);
    }
}

fn pack_plain(out: &mut Vec<u8>, value: u64) {
    pack_varint(out, value, 0, 0);
}

fn pack_signed(out: &mut Vec<u8>, delta: i128) {
    let (sign, magnitude) = if delta < 0 {
        (1u64, (-delta) as u64)
    } else {
        (0u64, delta as u64)
    };
    pack_varint(out, magnitude, sign, 1);
}

/// One cover in a scripted slice: signed old-position delta, literal
/// prefix bytes, then `cover_len` bytes of old-plus-delta output.
struct CoverSpec {
    delta: i128,
    literals: Vec<u8>,
    cover_len: usize,
}

/// One RLE run in a scripted slice, tiling the output positions.
enum RunSpec {
    FillZero(usize),
    FillByte { byte: u8, len: usize },
}

impl RunSpec {
    fn len(&self) -> usize {
        match self {
            RunSpec::FillZero(len) | RunSpec::FillByte { len, .. } => *len,
        }
    }
    fn tag(&self) -> u64 {
        match self {
            RunSpec::FillZero(_) => 0,
            RunSpec::FillByte { .. } => 2,
        }
    }
}

/// Encode one raw HDIFF13 slice from a script. The script must be coherent:
/// runs tile the output, covers plus tail produce it.
fn encode_slice(old_size: usize, covers: &[CoverSpec], runs: &[RunSpec], tail: &[u8]) -> Vec<u8> {
    let new_size: usize = covers
        .iter()
        .map(|c| c.literals.len() + c.cover_len)
        .sum::<usize>()
        + tail.len();
    assert_eq!(runs.iter().map(RunSpec::len).sum::<usize>(), new_size);
    let mut covers_bytes: Vec<u8> = Vec::new();
    let mut data_bytes: Vec<u8> = Vec::new();
    for cover in covers {
        pack_signed(&mut covers_bytes, cover.delta);
        pack_plain(&mut covers_bytes, cover.literals.len() as u64);
        pack_plain(&mut covers_bytes, cover.cover_len as u64);
        data_bytes.extend_from_slice(&cover.literals);
    }
    data_bytes.extend_from_slice(tail);
    let mut ctrl_bytes: Vec<u8> = Vec::new();
    let mut code_bytes: Vec<u8> = Vec::new();
    for run in runs {
        pack_varint(&mut ctrl_bytes, run.len() as u64 - 1, run.tag(), 2);
        if let RunSpec::FillByte { byte, .. } = run {
            code_bytes.push(*byte);
        }
    }
    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"HDIFF13&\0");
    pack_plain(&mut out, new_size as u64);
    pack_plain(&mut out, old_size as u64);
    pack_plain(&mut out, covers.len() as u64);
    for section_len in [
        covers_bytes.len(),
        ctrl_bytes.len(),
        code_bytes.len(),
        data_bytes.len(),
    ] {
        pack_plain(&mut out, section_len as u64);
        pack_plain(&mut out, 0);
    }
    out.extend_from_slice(&covers_bytes);
    out.extend_from_slice(&ctrl_bytes);
    out.extend_from_slice(&code_bytes);
    out.extend_from_slice(&data_bytes);
    out
}

/// Deterministic incompressible bytes (xorshift64*), so a chunk carrying
/// them costs roughly its own length on the wire and a short diff slice
/// clearly beats the chunk estimate.
fn random_bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8
        })
        .collect()
}

/// Write a minimal `config.ini` naming `version` as the local version.
fn write_patch_config(game: &std::path::Path, version: &str) {
    std::fs::create_dir_all(game).expect("the game dir");
    std::fs::write(
        game.join("config.ini"),
        format!("[General]\ngame_version={version}\n"),
    )
    .expect("config.ini writes");
}

/// The one-file patch fixture: `game/new.dat` is one 512-byte chunk of
/// incompressible bytes; the diff slice adds `0x37` to every old byte, so
/// the old file on disk (or at the rename source) patches into the new
/// content. No local build is served, so no chunk is locally reusable and
/// the estimate is the chunk's full wire cost.
fn patch_case_fixture() -> (GameFixture, Vec<u8>, Vec<u8>, Vec<u8>) {
    let old = random_bytes(0x0dd1_5eed, 512);
    let new: Vec<u8> = old.iter().map(|b| b.wrapping_add(0x37)).collect();
    let slice = encode_slice(
        old.len(),
        &[CoverSpec {
            delta: 0,
            literals: Vec::new(),
            cover_len: old.len(),
        }],
        &[RunSpec::FillByte {
            byte: 0x37,
            len: old.len(),
        }],
        &[],
    );
    let fx = build_fixture_spec(&FixtureSpec::new(vec![FileSpec::new(
        "game/new.dat",
        vec![ChunkSpec::new("chunk_new", new.clone(), 0)],
    )]));
    (fx, old, new, slice)
}

/// A patch-eligible run context over [`ctx_for`]: `--patch` on, an
/// explicit `--repair-mode temp`, and a per-test staging store (its
/// guard rides along so the store tree outlives the run and is removed
/// with the test). Every existing patch e2e case drives through here;
/// the gating-matrix cases that must be ineligible vary one conjunct
/// from this baseline instead.
fn patch_ctx_for(
    game_dir: std::path::PathBuf,
    mock: &MockServer,
) -> (girpr::RunCtx, girpr_tempdir::TempDir) {
    let store = temp_dir("patch_store");
    let mut ctx = ctx_for(game_dir, mock, 1);
    ctx.patch_enabled = true;
    ctx.repair_mode = RepairMode::Temp;
    ctx.repair_mode_explicit = true;
    ctx.staging_dir = Some(store.to_path_buf());
    (ctx, store)
}

/// The mock opts scripting one patch build: `diff_tags` names the local
/// tag (eligibility), one diff for the case's file under `bundle_id`.
fn patch_opts(build: MockPatchBuild) -> MockOpts {
    MockOpts {
        diff_tags: vec![LOCAL_TAG.to_string()],
        patch_build: Some(build),
        ..Default::default()
    }
}

/// The applied-patch run: the local tag is in `diff_tags`, the candidate
/// beats the chunk estimate, the source verifies -- the file is patched
/// from its bundle and the chunk route is never touched for it.
#[tokio::test]
async fn patch_applies_end_to_end_and_never_touches_the_chunk_route() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx.clone(), patch_opts(MockPatchBuild::new(2, vec![diff]))).await;
    let dir = temp_dir("patch_applied");
    write_patch_config(&dir, LOCAL_TAG);
    // The planned path itself holds the old bytes: the source gate reads it.
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();

    let (ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    let (_summary, code) = run(ctx).await.expect("the patch run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        read_game_file(&dir, "game/new.dat").unwrap(),
        new,
        "the patched bytes land"
    );
    assert_eq!(
        fx.files[0].md5,
        md5hex(&read_game_file(&dir, "game/new.dat").unwrap()),
        "and they are the planned file's bytes"
    );
    assert_eq!(
        mock.chunk_hits(),
        vec!["chunk_new".to_string()],
        "the one chunk hit is the pre-stage pass populating the store \
         (staging is configured); the window consumed no chunk -- \
         patch_applied below is the executor-route proof"
    );
    assert_eq!(mock.bundle_hits(), vec!["bundle_a".to_string()]);
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 1);
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();
}

/// The renamed-source run: the diff applies from `original_file_name`
/// onto the planned path, and the executor does not delete the old path
/// (delete ordering is unchanged; no sweep names it here).
#[tokio::test]
async fn patch_from_a_renamed_source_leaves_the_old_path_in_place() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    let diff = diff.with_original("game/old.dat", old.len() as i64, &md5hex(&old));
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;
    let dir = temp_dir("patch_renamed");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/old.dat", &old);
    let _ = take_repair_diagnostics();

    let (ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    let (_summary, code) = run(ctx).await.expect("the renamed patch run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert_eq!(
        read_game_file(&dir, "game/old.dat").unwrap(),
        old,
        "the renamed-away source is not deleted by the executor"
    );
    assert_eq!(
        mock.chunk_hits(),
        vec!["chunk_new".to_string()],
        "patched, not chunked: the one hit is the pre-stage pass"
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 1);
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();
}

/// A corrupt source refuses before any download: the pre-filter's
/// source verification fails, the bundle is never fetched, and the
/// file falls back to chunk writing with the correct bytes.
#[tokio::test]
async fn patch_with_a_corrupt_source_falls_back_to_chunk_bytes() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    let diff = diff.with_original("game/old.dat", old.len() as i64, &md5hex(&old));
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;
    let dir = temp_dir("patch_corrupt_source");
    write_patch_config(&dir, LOCAL_TAG);
    let mut corrupt = old.clone();
    corrupt[0] ^= 0xFF;
    write_game_file(&dir, "game/old.dat", &corrupt);
    let _ = take_repair_diagnostics();

    let (ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    let (_summary, code) = run(ctx).await.expect("the fallback run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        read_game_file(&dir, "game/new.dat").unwrap(),
        new,
        "the chunk writer's bytes land"
    );
    assert_eq!(
        mock.chunk_hits(),
        vec!["chunk_new".to_string()],
        "the chunk route supplies the file"
    );
    assert!(
        mock.bundle_hits().is_empty(),
        "validate-before-download: the corrupt source refuses the bundle \
         fetch itself: {:?}",
        mock.bundle_hits()
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(
        diag.patch_fallbacks, 1,
        "no slice was cut, so the executor's no-slice arm is the fallback"
    );
    mock.stop();
}

/// Mode 0: the slice is the file (a literal CopyOver) and publishes it
/// without any chunk fetch.
#[tokio::test]
async fn patch_mode0_literal_copyover_applies() {
    let first = random_bytes(0x5eed_0001, 512);
    let second = random_bytes(0x5eed_0002, 512);
    let mut new = first.clone();
    new.extend_from_slice(&second);
    // The literal slice must beat the chunk estimate to be attempted.
    let estimate = zstd_bytes(&first).len() + zstd_bytes(&second).len();
    assert!(
        new.len() < estimate,
        "fixture drift: literal {} must beat the chunk estimate {estimate}",
        new.len()
    );
    let fx = build_fixture_spec(&FixtureSpec::new(vec![FileSpec::new(
        "game/new.dat",
        vec![
            ChunkSpec::new("chunk_a", first, 0),
            ChunkSpec::new("chunk_b", second, 512),
        ],
    )]));
    let diff = MockPatchDiff::new(
        "game/new.dat",
        LOCAL_TAG,
        "bundle_literal",
        new.clone(),
        0,
        new.len() as i64,
    );
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(0, vec![diff]))).await;
    let dir = temp_dir("patch_mode0");
    write_patch_config(&dir, LOCAL_TAG);
    let _ = take_repair_diagnostics();

    let (ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    let (_summary, code) = run(ctx).await.expect("the mode-0 run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert_eq!(
        mock.chunk_hits(),
        vec!["chunk_a".to_string(), "chunk_b".to_string()],
        "both hits are the pre-stage pass populating the store; \
         the literal slice, not the chunk route, produced the file"
    );
    assert_eq!(mock.bundle_hits(), vec!["bundle_literal".to_string()]);
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 1);
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();
}

/// An encryption-declared build is ineligible at derivation: no bundle is
/// fetched, no patch is attempted (no counters move), and the chunk
/// writer repairs the file exactly as an unpatched run.
#[tokio::test]
async fn patch_encryption_gated_build_runs_chunks_with_no_patch_counters() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let build = MockPatchBuild::new(2, vec![diff]).with_encryption(serde_json::json!(1));
    let mock = MockServer::start(fx, patch_opts(build)).await;
    let dir = temp_dir("patch_encrypted");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();

    let (ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    let (_summary, code) = run(ctx).await.expect("the encrypted-build run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert_eq!(mock.chunk_hits(), vec!["chunk_new".to_string()]);
    assert!(
        mock.bundle_hits().is_empty(),
        "an ineligible build fetches no bundle: {:?}",
        mock.bundle_hits()
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 0, "no candidate, no attempt");
    mock.stop();
}

/// `--update` trust: a trusted file is filtered out of the units before
/// candidates are derived, so it is never patched (its corrupt bytes
/// stand, its bundle is never fetched), while a changed sibling in the
/// same run patches normally.
#[tokio::test]
async fn patch_never_touches_an_update_trusted_file() {
    let unchanged_new_a = random_bytes(0x7a57_0001, 512);
    let unchanged_new_b = random_bytes(0x7a57_0002, 512);
    let mut unchanged_new = unchanged_new_a.clone();
    unchanged_new.extend_from_slice(&unchanged_new_b);
    let changed_old_a = random_bytes(0x7a57_0003, 512);
    let changed_old_b = random_bytes(0x7a57_0004, 512);
    let changed_new_b: Vec<u8> = changed_old_b.iter().map(|b| b.wrapping_add(0x37)).collect();
    let mut changed_new = changed_old_a.clone();
    changed_new.extend_from_slice(&changed_new_b);

    let fx = build_fixture_spec(
        &FixtureSpec::new(vec![
            FileSpec::new(
                "game/unchanged.dat",
                vec![
                    ChunkSpec::new("upd_u0", unchanged_new_a.clone(), 0),
                    ChunkSpec::new("upd_u1", unchanged_new_b.clone(), 512),
                ],
            ),
            FileSpec::new(
                "game/changed.dat",
                vec![
                    ChunkSpec::new("upd_c0", changed_old_a.clone(), 0),
                    ChunkSpec::new("upd_c1", changed_new_b.clone(), 512),
                ],
            ),
        ])
        .with_old(vec![
            FileSpec::new(
                "game/unchanged.dat",
                vec![
                    ChunkSpec::new("old_u0", unchanged_new_a, 0),
                    ChunkSpec::new("old_u1", unchanged_new_b, 512),
                ],
            ),
            FileSpec::new(
                "game/changed.dat",
                vec![
                    ChunkSpec::new("old_c0", changed_old_a.clone(), 0),
                    ChunkSpec::new("old_c1", changed_old_b.clone(), 512),
                ],
            ),
        ]),
    );

    // The trusted file's diff would repair it from its own (corrupt on
    // disk) bytes via a copy cover; derivation must never reach it.
    let trusted_slice = encode_slice(
        unchanged_new.len(),
        &[CoverSpec {
            delta: 0,
            literals: Vec::new(),
            cover_len: unchanged_new.len(),
        }],
        &[RunSpec::FillZero(unchanged_new.len())],
        &[],
    );
    let mut trusted_diff = MockPatchDiff::new(
        "game/unchanged.dat",
        LOCAL_TAG,
        "bundle_trusted",
        trusted_slice,
        0,
        0,
    );
    trusted_diff.length = trusted_diff.bundle.len() as i64;
    trusted_diff.original_file_size = unchanged_new.len() as i64;
    trusted_diff.original_file_md5 = md5hex(&unchanged_new);

    // The changed file patches from its old bytes: copy the first chunk,
    // delta-add the second.
    let changed_slice = encode_slice(
        changed_old_a.len() + changed_old_b.len(),
        &[
            CoverSpec {
                delta: 0,
                literals: Vec::new(),
                cover_len: 512,
            },
            CoverSpec {
                delta: 0,
                literals: Vec::new(),
                cover_len: 512,
            },
        ],
        &[
            RunSpec::FillZero(512),
            RunSpec::FillByte {
                byte: 0x37,
                len: 512,
            },
        ],
        &[],
    );
    let mut changed_diff = MockPatchDiff::new(
        "game/changed.dat",
        LOCAL_TAG,
        "bundle_changed",
        changed_slice,
        0,
        0,
    );
    changed_diff.length = changed_diff.bundle.len() as i64;
    changed_diff.original_file_size = changed_new.len() as i64;
    changed_diff.original_file_md5 = md5hex(&{
        let mut old_both = changed_old_a.clone();
        old_both.extend_from_slice(&changed_old_b);
        old_both
    });

    let mock = MockServer::start(
        fx,
        patch_opts(MockPatchBuild::new(2, vec![trusted_diff, changed_diff])),
    )
    .await;
    let dir = temp_dir("patch_update_trusted");
    write_patch_config(&dir, LOCAL_TAG);
    let mut corrupt_unchanged = unchanged_new.clone();
    corrupt_unchanged[0] ^= 0xFF;
    write_game_file(&dir, "game/unchanged.dat", &corrupt_unchanged);
    let mut changed_old = changed_old_a.clone();
    changed_old.extend_from_slice(&changed_old_b);
    write_game_file(&dir, "game/changed.dat", &changed_old);
    let _ = take_repair_diagnostics();

    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.update_trusted = true;
    let (summary, code) = run(ctx).await.expect("the update run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        summary.flags.trusted,
        Some(1),
        "the unchanged file is trusted"
    );
    assert_eq!(
        read_game_file(&dir, "game/unchanged.dat").unwrap(),
        corrupt_unchanged,
        "trusted means unread: the corrupt bytes stand, patch never touches them"
    );
    assert_eq!(
        read_game_file(&dir, "game/changed.dat").unwrap(),
        changed_new,
        "the changed sibling patches normally"
    );
    assert_eq!(
        mock.bundle_hits(),
        vec!["bundle_changed".to_string()],
        "the trusted file's bundle is never fetched"
    );
    assert!(
        !mock.chunk_hits().iter().any(|id| id.starts_with("upd_u")),
        "the trusted file's chunks are never fetched either: {:?}",
        mock.chunk_hits()
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 1, "only the changed sibling patches");
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();
}

/// Read-only runs derive no candidates and fetch no bundle: `--check-only`
/// reports the damage and `--dry-run` lists the work, with the install
/// untouched and no patch counter moving, though a patch build is on
/// offer for exactly this local tag.
#[tokio::test]
async fn patch_read_only_runs_fetch_no_bundle_and_patch_nothing() {
    let (fx, old, _new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;

    // --check-only first.
    let dir = temp_dir("patch_check_only");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();
    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.check_only = true;
    let (_summary, code) = run(ctx).await.expect("the check-only run");
    assert_eq!(code, RunExit::CheckFailed);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), old);
    assert!(
        mock.bundle_hits().is_empty(),
        "check-only fetches no bundle"
    );
    assert!(mock.chunk_hits().is_empty(), "check-only fetches no chunk");

    // Then --dry-run on a fresh tree.
    let dir = temp_dir("patch_dry_run");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.dry_run = true;
    let (_summary, code) = run(ctx).await.expect("the dry run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), old);
    assert!(
        mock.bundle_hits().is_empty(),
        "a dry run fetches no bundle: {:?}",
        mock.bundle_hits()
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 0);

    // Then --print-plan on a fresh tree: no bundle crosses the wire.
    let dir = temp_dir("patch_print_plan");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();
    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.print_plan = true;
    let (_summary, code) = run(ctx).await.expect("the print-plan run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), old);
    assert!(
        mock.bundle_hits().is_empty(),
        "print-plan fetches no bundle: {:?}",
        mock.bundle_hits()
    );

    // Then --purge-only on a fresh tree: the cleanup runs, the bundle
    // does not, and the planned file is kept untouched.
    let dir = temp_dir("patch_purge_only");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();
    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.purge_only = true;
    let (_summary, code) = run(ctx).await.expect("the purge-only run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), old);
    assert!(
        mock.bundle_hits().is_empty(),
        "purge-only fetches no bundle: {:?}",
        mock.bundle_hits()
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();
}

/// `--stage-only` stages chunks only: a patch build on offer changes
/// nothing -- no bundle crosses the wire and the file is never patched.
#[tokio::test]
async fn patch_stage_only_run_fetches_no_bundle() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice.clone(), 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;
    let dir = temp_dir("patch_stage_only");
    let game = dir.join("install");
    let store = dir.join("store");
    write_patch_config(&game, LOCAL_TAG);
    write_game_file(&game, "game/new.dat", &old);
    let _ = take_repair_diagnostics();

    let mut ctx = ctx_for(game.clone(), &mock, 1);
    ctx.staging_dir = Some(store.clone());
    ctx.stage_only = true;
    // `--patch` + explicit temp are on, yet stage-only still derives
    // and fetches nothing: the mode gates precede the conjunction.
    ctx.patch_enabled = true;
    ctx.repair_mode = RepairMode::Temp;
    ctx.repair_mode_explicit = true;
    let (summary, code) = run(ctx).await.expect("the stage-only run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        summary.flags.staged_bytes,
        Some(zstd_bytes(&new).len() as u64)
    );
    assert_eq!(mock.chunk_hits(), vec!["chunk_new".to_string()]);
    assert!(
        mock.bundle_hits().is_empty(),
        "stage-only fetches no patch bundle: {:?}",
        mock.bundle_hits()
    );
    assert_eq!(
        read_game_file(&game, "game/new.dat").unwrap(),
        old,
        "stage-only patches nothing"
    );
    // Stage-only populates chunk blobs only: no bundle blob is
    // published under the bundle's store identity, even with `--patch`
    // and explicit temp on.
    let bundle_md5 = md5hex(&slice);
    let bundle_blob = store
        .join("blobs")
        .join(&bundle_md5[..2])
        .join(format!("{bundle_md5}_{}.zst", slice.len()));
    assert!(
        !bundle_blob.exists(),
        "stage-only publishes no patch bundle: {bundle_blob:?}"
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();
}

/// The bundle-fetch download reserve: when the declared whole-bundle size
/// does not fit the `--max-download-bytes` ceiling, the reserve refuses
/// before any byte is fetched and the run stops (exit 5,
/// `stopped=--max-download-bytes`) instead of falling back to chunk
/// writing against a tripped meter. The bundle is padded past the
/// slice so its declared size trips the reserve while the one-file
/// chunk estimate still passes the plan-phase ceiling gate.
#[tokio::test]
async fn patch_bundle_download_ceiling_stops_the_run_before_any_fetch() {
    let (fx, old, _new, slice) = patch_case_fixture();
    let mut bundle = slice.clone();
    bundle.resize(64 * 1024, 0);
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_pad", bundle, 0, 0);
    diff.length = slice.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;
    let dir = temp_dir("patch_bundle_ceiling");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();

    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    // Above the plan estimate (one ~512-byte chunk), below the declared
    // 64 KiB bundle the reserve is charged on.
    ctx.limits.download_bytes = Some(4096);
    let (summary, code) = run(ctx).await.expect("the ceiling run");
    assert_eq!(code, RunExit::Limit, "a tripped download ceiling is exit 5");
    assert_eq!(
        summary.flags.stopped,
        Some("--max-download-bytes"),
        "the download ceiling is the stop that bound"
    );
    assert!(
        summary.files_repaired.load(Ordering::Relaxed) == 0,
        "nothing was repaired against the tripped ceiling"
    );
    assert!(
        mock.bundle_hits().is_empty(),
        "the reserve refuses before the fetch: {:?}",
        mock.bundle_hits()
    );
    assert_eq!(
        mock.chunk_hits(),
        vec!["chunk_new".to_string()],
        "the one hit is the pre-stage pass (its reserve fits the ceiling); \
         no chunk fallback spends against the tripped meter"
    );
    assert_eq!(
        read_game_file(&dir, "game/new.dat").unwrap(),
        old,
        "the stopped run leaves the file exactly as found"
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 0, "a ceiling stop is not a fallback");
    mock.stop();
}

/// Flag off (the default): derivation is skipped entirely -- no
/// candidate, no bundle fetch, no warning -- and the chunk route
/// repairs the file exactly as an unpatched run does, though a patch
/// build is on offer for this local tag and the source would verify.
#[tokio::test]
async fn patch_flag_off_never_patches_and_fetches_no_bundle() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;
    let dir = temp_dir("patch_flag_off");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();

    let ctx = ctx_for(dir.to_path_buf(), &mock, 1);
    assert!(!ctx.patch_enabled, "the fixture is the unflagged default");
    let (result, logs) = logs_of(run(ctx)).await;
    let (_summary, code) = result.expect("the flag-off run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert!(
        mock.bundle_hits().is_empty(),
        "flag-off fetches no bundle: {:?}",
        mock.bundle_hits()
    );
    assert_eq!(mock.chunk_hits(), vec!["chunk_new".to_string()]);
    assert!(
        !logs.contains("patching requires"),
        "a flag-off run is completely silent about patching:\n{logs}"
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 0, "no candidate, no attempt");
    mock.stop();
}

/// Flag on but the mode conjunct fails: `auto` and `inplace` never
/// patch (explicit temp only). Each run warns exactly once naming the
/// repair-mode conjunct, fetches no bundle, and repairs by chunks --
/// in place, with no temp-sibling semantics.
#[tokio::test]
async fn patch_flag_on_wrong_mode_warns_once_and_chunks() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;

    for (label, mode) in [("auto", RepairMode::Auto), ("inplace", RepairMode::Inplace)] {
        let dir_name = format!("patch_wrong_mode_{label}");
        let dir = temp_dir(&dir_name);
        write_patch_config(&dir, LOCAL_TAG);
        write_game_file(&dir, "game/new.dat", &old);
        let _ = take_repair_diagnostics();
        let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
        ctx.repair_mode = mode;
        let (result, logs) = logs_of(run(ctx)).await;
        let (summary, code) = result.expect("the wrong-mode run");
        assert_eq!(code, RunExit::Success, "{label}");
        assert_eq!(
            read_game_file(&dir, "game/new.dat").unwrap(),
            new,
            "{label}: the chunk route repairs the file"
        );
        assert!(
            mock.bundle_hits().is_empty(),
            "{label}: a wrong-mode run fetches no bundle: {:?}",
            mock.bundle_hits()
        );
        assert_eq!(
            logs.matches("patching requires --repair-mode temp").count(),
            1,
            "{label}: exactly one warn names the repair-mode conjunct:\n{logs}"
        );
        assert_eq!(
            summary.flags.files_inplace,
            Some(1),
            "{label}: the file was written in place, never through a temp sibling"
        );
        assert!(
            !dir.join("game/new.dat.tmp").exists(),
            "{label}: no .tmp sibling was created"
        );
        let diag = take_repair_diagnostics();
        assert_eq!(diag.patch_applied, 0, "{label}");
        assert_eq!(diag.patch_fallbacks, 0, "{label}: no candidate, no attempt");
    }
    mock.stop();
}

/// Flag on, explicit temp, but no `--staging-dir`: the staging
/// conjunct fails -- one warn naming it, no bundle fetch, and the
/// chunk route repairs the file.
#[tokio::test]
async fn patch_flag_on_temp_without_staging_dir_chunks_and_warns() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;
    let dir = temp_dir("patch_no_staging");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();

    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.staging_dir = None;
    let (result, logs) = logs_of(run(ctx)).await;
    let (_summary, code) = result.expect("the staging-less run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert!(
        mock.bundle_hits().is_empty(),
        "a staging-less run fetches no bundle: {:?}",
        mock.bundle_hits()
    );
    assert_eq!(mock.chunk_hits(), vec!["chunk_new".to_string()]);
    assert_eq!(
        logs.matches("patching requires --staging-dir").count(),
        1,
        "exactly one warn names the staging-dir conjunct:\n{logs}"
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 0, "no candidate, no attempt");
    mock.stop();
}

/// The mode/staging warning means "patching was on offer and the
/// conjunct refused it": it stays silent when derivation would
/// return empty for an earlier reason -- a read-only run (no chunk
/// writing to fall back to), a run offered no patch build at all,
/// and a run whose local version is in no `diff_tags` list. Each
/// scenario passes `--patch` with the wrong mode and asserts the
/// absence of the conjunct warning (the companion pin,
/// `patch_flag_on_wrong_mode_warns_once_and_chunks`, covers the
/// on-offer cell).
#[tokio::test]
async fn patch_wrong_mode_warns_only_when_a_build_is_on_offer() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;

    // Read-only (check-only) run: nothing falls back to chunk writing.
    let dir = temp_dir("patch_wrong_mode_check_only_silent");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();
    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.repair_mode = RepairMode::Auto;
    ctx.check_only = true;
    let (result, logs) = logs_of(run(ctx)).await;
    let (_summary, code) = result.expect("the check-only run");
    assert_eq!(code, RunExit::CheckFailed);
    assert!(
        !logs.contains("patching requires"),
        "a read-only run derives nothing silently:\n{logs}"
    );
    assert!(mock.bundle_hits().is_empty(), "no bundle is fetched");

    // Local version in no diff_tags list: no build is on offer for
    // this install, whatever the mode.
    let dir = temp_dir("patch_wrong_mode_unknown_version_silent");
    write_patch_config(&dir, "9.9.9-unknown");
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();
    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.repair_mode = RepairMode::Auto;
    let (result, logs) = logs_of(run(ctx)).await;
    let (_summary, code) = result.expect("the unknown-version run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert!(
        !logs.contains("patching requires"),
        "an unknown-version run derives nothing silently:\n{logs}"
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();

    // No patch build on offer at all (the mock's default answer).
    let (fx, old, new, _slice) = patch_case_fixture();
    let mock = MockServer::start(fx, MockOpts::default()).await;
    let dir = temp_dir("patch_wrong_mode_no_build_silent");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();
    let (mut ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.repair_mode = RepairMode::Auto;
    let (result, logs) = logs_of(run(ctx)).await;
    let (_summary, code) = result.expect("the no-build run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert!(
        !logs.contains("patching requires"),
        "a run with no patch build on offer derives nothing silently:\n{logs}"
    );
    assert!(mock.bundle_hits().is_empty(), "no bundle is fetched");
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();
}

/// An absent rename source is the validate-before-download case's
/// other half (the corrupt-source pin is
/// `patch_with_a_corrupt_source_falls_back_to_chunk_bytes`): the
/// pre-filter cannot open the source, so zero bundle bytes cross
/// the wire and the chunk route supplies the file.
#[tokio::test]
async fn patch_absent_source_downloads_no_bundle_and_chunks() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice, 0, 0);
    diff.length = diff.bundle.len() as i64;
    let diff = diff.with_original("game/old.dat", old.len() as i64, &md5hex(&old));
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;
    let dir = temp_dir("patch_absent_source");
    write_patch_config(&dir, LOCAL_TAG);
    // Deliberately no `game/old.dat`: the declared source is absent.
    let _ = take_repair_diagnostics();

    let (ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    let (_summary, code) = run(ctx).await.expect("the absent-source run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert!(
        mock.bundle_hits().is_empty(),
        "an absent source downloads no bundle: {:?}",
        mock.bundle_hits()
    );
    assert_eq!(mock.chunk_hits(), vec!["chunk_new".to_string()]);
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 0);
    assert_eq!(diag.patch_fallbacks, 1);
    mock.stop();
}

/// Mode 0 needs no source read at all: with no old file anywhere on
/// disk (the planned path itself is absent) the bundle is still
/// download-worthy, downloads, and applies.
#[tokio::test]
async fn patch_mode0_absent_source_still_downloads_and_applies() {
    let first = random_bytes(0x5eed_0001, 512);
    let second = random_bytes(0x5eed_0002, 512);
    let mut new = first.clone();
    new.extend_from_slice(&second);
    let estimate = zstd_bytes(&first).len() + zstd_bytes(&second).len();
    assert!(
        new.len() < estimate,
        "fixture drift: literal {} must beat the chunk estimate {estimate}",
        new.len()
    );
    let fx = build_fixture_spec(&FixtureSpec::new(vec![FileSpec::new(
        "game/new.dat",
        vec![
            ChunkSpec::new("chunk_a", first, 0),
            ChunkSpec::new("chunk_b", second, 512),
        ],
    )]));
    let diff = MockPatchDiff::new(
        "game/new.dat",
        LOCAL_TAG,
        "bundle_literal",
        new.clone(),
        0,
        new.len() as i64,
    );
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(0, vec![diff]))).await;
    let dir = temp_dir("patch_mode0_absent_source");
    write_patch_config(&dir, LOCAL_TAG);
    assert!(
        !dir.join("game/new.dat").exists(),
        "no source file exists anywhere for this run"
    );
    let _ = take_repair_diagnostics();

    let (ctx, _store) = patch_ctx_for(dir.to_path_buf(), &mock);
    let (_summary, code) = run(ctx).await.expect("the mode-0 absent-source run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert_eq!(
        mock.bundle_hits(),
        vec!["bundle_literal".to_string()],
        "mode 0 downloads its bundle with no source to validate"
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 1);
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();
}

/// Store reuse: run 1 downloads the bundle once and publishes it
/// into the staging store, where it persists after the run (no
/// run-scoped temp is deleted at window end); run 2 over a fresh
/// install tree with the same store patches from the stored blob
/// with zero bundle downloads and zero chunk downloads.
#[tokio::test]
async fn patch_store_hit_second_run_downloads_nothing() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice.clone(), 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;

    // Run 1: downloads once, publishes into the store.
    let dir1 = temp_dir("patch_store_run1");
    write_patch_config(&dir1, LOCAL_TAG);
    write_game_file(&dir1, "game/new.dat", &old);
    let _ = take_repair_diagnostics();
    let (ctx1, store) = patch_ctx_for(dir1.to_path_buf(), &mock);
    let (_summary, code) = run(ctx1).await.expect("the first store run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir1, "game/new.dat").unwrap(), new);
    assert_eq!(mock.bundle_hits(), vec!["bundle_a".to_string()]);
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 1);

    // The published bundle persists after the run, under the store's
    // blob grammar, holding the exact bundle bytes.
    let bundle_md5 = md5hex(&slice);
    let blob = store
        .join("blobs")
        .join(&bundle_md5[..2])
        .join(format!("{bundle_md5}_{}.zst", slice.len()));
    assert!(
        blob.is_file(),
        "the published bundle persists in the store after the run: {blob:?}"
    );
    assert_eq!(
        std::fs::read(&blob).expect("the stored bundle reads back"),
        slice,
        "the stored bytes are the downloaded bundle, verbatim"
    );
    let bundle_before = mock.bundle_hits();
    let chunk_before = mock.chunk_hits();

    // Run 2: fresh install tree, same store, source restored.
    let dir2 = temp_dir("patch_store_run2");
    write_patch_config(&dir2, LOCAL_TAG);
    write_game_file(&dir2, "game/new.dat", &old);
    let _ = take_repair_diagnostics();
    let (mut ctx2, _unused_store) = patch_ctx_for(dir2.to_path_buf(), &mock);
    ctx2.staging_dir = Some(store.to_path_buf());
    let (_summary, code) = run(ctx2).await.expect("the second store run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir2, "game/new.dat").unwrap(), new);
    assert_eq!(
        mock.bundle_hits(),
        bundle_before,
        "a store-hit run downloads no bundle"
    );
    assert_eq!(
        mock.chunk_hits(),
        chunk_before,
        "a store-hit run downloads no chunk (run 1's pre-stage staged them)"
    );
    assert!(
        !dir2.join("game/new.dat.tmp").exists(),
        "the promoted patch temp is consumed"
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 1, "run 2 patches from the stored blob");
    assert_eq!(diag.patch_fallbacks, 0);
    mock.stop();
}

/// A poisoned store-hit blob -- right length, wrong bytes, as local
/// rot or a chunk frame at the bundle's key would plant -- is
/// verified at fetch, unlinked, and re-downloaded in the same pass:
/// the run still patches, the bundle crosses the wire once, and the
/// store heals to the exact bundle bytes instead of short-circuiting
/// every later run at the executor's digest gate.
#[tokio::test]
async fn patch_poisoned_store_blob_is_unlinked_and_redownloaded() {
    let (fx, old, new, slice) = patch_case_fixture();
    let mut diff = MockPatchDiff::new("game/new.dat", LOCAL_TAG, "bundle_a", slice.clone(), 0, 0);
    diff.length = diff.bundle.len() as i64;
    diff.original_file_size = old.len() as i64;
    diff.original_file_md5 = md5hex(&old);
    let mock = MockServer::start(fx, patch_opts(MockPatchBuild::new(2, vec![diff]))).await;

    // Seed the store at the bundle identity with same-length garbage.
    let store = temp_dir("patch_poisoned_store");
    let bundle_md5 = md5hex(&slice);
    let blob = store
        .join("blobs")
        .join(&bundle_md5[..2])
        .join(format!("{bundle_md5}_{}.zst", slice.len()));
    std::fs::create_dir_all(blob.parent().expect("the shard dir")).expect("the shard");
    std::fs::write(&blob, vec![0xff_u8; slice.len()]).expect("the poisoned blob");
    // The store marker a published-into store carries, so the seeded
    // tree is a store and not a foreign directory.
    std::fs::write(store.join("girpr-staging.json"), r#"{"format":1}"#).expect("the store marker");
    assert_ne!(
        md5hex(&vec![0xff_u8; slice.len()]),
        bundle_md5,
        "fixture drift: the poison must fail the identity digest"
    );

    let dir = temp_dir("patch_poisoned_run");
    write_patch_config(&dir, LOCAL_TAG);
    write_game_file(&dir, "game/new.dat", &old);
    let _ = take_repair_diagnostics();
    let (mut ctx, _unused_store) = patch_ctx_for(dir.to_path_buf(), &mock);
    ctx.staging_dir = Some(store.to_path_buf());
    let (_summary, code) = run(ctx).await.expect("the poisoned-blob run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(read_game_file(&dir, "game/new.dat").unwrap(), new);
    assert_eq!(
        mock.bundle_hits(),
        vec!["bundle_a".to_string()],
        "the poisoned hit falls through to one bundle download"
    );
    let diag = take_repair_diagnostics();
    assert_eq!(diag.patch_applied, 1, "the healed bundle patches");
    assert_eq!(diag.patch_fallbacks, 0);
    assert_eq!(
        std::fs::read(&blob).expect("the healed blob reads back"),
        slice,
        "the store heals to the exact bundle bytes"
    );
    mock.stop();
}
