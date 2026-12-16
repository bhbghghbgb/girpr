//! Offline integration coverage for fast resume (`docs/girpr/fast-resume.md`).
//!
//! Every case runs against the shared local HYP + Sophon mock (`mod common`);
//! no external network is touched. Scratch trees come from the one
//! `temp_dir` helper and therefore live under `<temp>/girpr-test/`.
//!
//! The product's own unit tests already cover the leaf gates, the field-by-field
//! fingerprint/target comparisons and the stat-guard helpers. This root pins
//! the *process-level* behaviour: what a run writes, what a later run skips,
//! which warning a discard emits, and that the record stays inside the
//! single-writer lock for its whole lifetime. Most in-process runs here
//! commit without syncing (see `relaxed_ctx`); the spawned-binary cases
//! and the marked durable witnesses commit at production durability.

// Tests assert with `unwrap`/`expect`; the lint is for code a user runs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use common::{
    BranchFailure, ChunkSpec, ExtraManifestSpec, FileSpec, FixtureSpec, LATEST_TAG, LOCAL_TAG,
    Lies, MockOpts, MockServer, PLAN_SCAN_BYTES_KEY, build_fixture, build_fixture_spec,
    build_fixture_with_lies, field, logs_of, read_game_file, run, run_binary, set_mtime, stamp_ago,
    temp_dir, write_game_file,
};
use girpr::test_support::{
    DispatchInfo, ManifestKind, persistent_dispatch, persistent_override, summary_record,
};
use girpr::{RunCtx, RunExit};
use girpr_fast_resume::{
    CONFIG_REVISION, MetaRows, STATE_VERSION, StateDb, VerifiedRow, lock_sidecar_path, state_path,
};
use girpr_lock::Lock;
use girpr_loopback_mock::{Reply, ScriptedServer};

const HOTFIX_REL: &str = "GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/11111111.blk";

// ---------------------------------------------------------------------------
// small shared fixtures
// ---------------------------------------------------------------------------

fn state(dir: &Path) -> PathBuf {
    state_path(dir)
}

fn sidecar(dir: &Path) -> PathBuf {
    lock_sidecar_path(&state(dir))
}

/// A stamp safely older than the two-second coarse-tick guard. An intact file
/// written with this stamp can be recorded and still survive an immediate
/// second run without a sleep.
fn old_stamp() -> SystemTime {
    stamp_ago(Duration::from_secs(10)).expect("a representable old stamp")
}

fn write_old(dir: &Path, rel: &str, bytes: &[u8]) {
    write_game_file(dir, rel, bytes);
    set_mtime(&dir.join(rel), old_stamp());
}

/// Edit one (or several) meta rows in place through the leaf's public write
/// API. The record's file rows and its sidecar are untouched.
fn edit_meta(dir: &Path, edit: impl FnOnce(&mut MetaRows)) {
    let mut db = StateDb::open_create(dir).expect("open the record for a meta edit");
    let mut meta = db.read_meta().expect("read the meta rows");
    edit(&mut meta);
    let mut w = db.begin_write_fixture().expect("a write handle");
    w.put_meta_schema(meta.schema).unwrap();
    w.put_meta_config_revision(meta.config_revision).unwrap();
    w.put_meta_fingerprint(&meta.fingerprint).unwrap();
    w.put_meta_target(&meta.target).unwrap();
    w.put_meta_session_end_ns(meta.session_end_ns).unwrap();
    w.commit().unwrap();
}

/// Move the recorded session end forward so rows captured moments ago are no
/// longer inside the coarse-tick window on the next run. This stands in for a
/// session that really ran for two seconds after its last file gate.
fn age_session(dir: &Path) {
    edit_meta(dir, |m| m.session_end_ns += 120_000_000_000);
}

/// A run context whose fast-resume commits are not durable. The record
/// is rebuilt on every run and no case here exercises a crash, so the
/// sync each commit would otherwise pay buys nothing; the rows, the
/// batching and the pinned store are exactly as production writes them.
/// Spawned-binary cases inherit none of this — the binary always
/// commits durably — and the cases that must keep proving the durable
/// path in-process build their contexts with `common::ctx_for` instead
/// and say so where they do.
fn relaxed_ctx(game_dir: PathBuf, mock: &MockServer, jobs: usize) -> RunCtx {
    let mut ctx = common::ctx_for(game_dir, mock, jobs);
    ctx.fast_resume_durability_relaxed = true;
    ctx
}

fn recorded_rows(dir: &Path) -> Vec<(String, VerifiedRow)> {
    let db = StateDb::open_existing(dir).expect("the record exists and validates");
    let mut rows = db.snapshot_files().expect("read the file rows");
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows
}

fn row_rels(dir: &Path) -> Vec<String> {
    recorded_rows(dir).into_iter().map(|(rel, _)| rel).collect()
}

fn summary_line(stdout: &str) -> &str {
    stdout
        .lines()
        .find(|line| line.starts_with("SUMMARY "))
        .unwrap_or_else(|| panic!("the run emits a SUMMARY: {stdout}"))
}

fn plan_line(stdout: &str) -> &str {
    stdout
        .lines()
        .find(|line| line.starts_with("PLAN "))
        .unwrap_or_else(|| panic!("the run emits a PLAN: {stdout}"))
}

fn plan_args<'a>(game: &'a str, mock: &'a MockServer) -> Vec<&'a str> {
    vec![
        "--game-path",
        game,
        "--biz",
        "hk4e_global",
        "--jobs",
        "1",
        "--scan",
        "--print-plan",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ]
}

// ---------------------------------------------------------------------------
// write, reuse and skip
// ---------------------------------------------------------------------------

#[tokio::test]
async fn first_run_records_and_a_second_run_skips_the_verified_files() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("fr_skip");
    let game = dir.to_string_lossy().into_owned();

    // Damaged files make the first run fetch and verify both of them, so the
    // absence of chunk reads on the second run is evidence of a real skip.
    for f in &fx.files {
        let mut bad = f.data.clone();
        for b in bad.iter_mut() {
            *b ^= 0xFF;
        }
        write_game_file(&dir, &f.rel, &bad);
    }

    let base = vec![
        "--game-path",
        &game,
        "--jobs",
        "1",
        "--scan",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ];
    let mut first = base.clone();
    first.extend(["--fast-resume", "--biz", "hk4e_global"]);
    let (code, _, err) = run_binary(&first, &[]).await;
    assert_eq!(code, 0, "the recording run succeeds: {err}");
    assert!(state(&dir).is_file(), "the first run writes the .redb");
    assert!(sidecar(&dir).is_file(), "and its -lock sidecar");
    assert_eq!(row_rels(&dir).len(), 2, "both verified files are recorded");
    for f in &fx.files {
        assert_eq!(read_game_file(&dir, &f.rel).unwrap(), f.data);
    }
    let first_hits = mock.chunk_hits();
    assert!(!first_hits.is_empty(), "the damaged files were repaired");

    // A freshly repaired file's mtime sits inside one coarse tick of the
    // session end. Move that recorded guard forward so an unchanged row really
    // survives the stat guard instead of being conservatively re-read.
    age_session(&dir);
    let hits_before = mock.chunk_hits();

    let mut second = base.clone();
    second.extend(["--fast-resume", "--biz", "hk4e_global"]);
    let (code, out, err) = run_binary(&second, &[]).await;
    assert_eq!(code, 0, "the reuse run succeeds: {err}");
    let line = summary_line(&out);
    assert!(
        field(line, "resume_skipped") > 0,
        "verified files were skipped: {line}"
    );
    assert!(
        line.contains("resume_state=reused") || line.contains("resume_state=updated"),
        "the record was reused: {line}"
    );
    assert_eq!(
        mock.chunk_hits(),
        hits_before,
        "no chunk was read for a verified file"
    );
    for f in &fx.files {
        assert_eq!(
            read_game_file(&dir, &f.rel).unwrap(),
            f.data,
            "the skipped files' bytes still match the fixture"
        );
    }
    mock.stop();
}

/// `scan_bytes` is a `PLAN` key, and a `PLAN` line is emitted only under
/// `--print-plan`. Since --print-plan never stores a record, seed one with an
/// ordinary --fast-resume run and flip the recorded print_plan bit through the
/// leaf's public write API. A reused session must scan fewer bytes than a
/// fresh one because its verified files never reach the scan.
#[tokio::test]
async fn a_reused_session_scans_fewer_bytes_than_a_fresh_one() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let fresh = temp_dir("fr_scan_fresh");
    let reuse = temp_dir("fr_scan_reuse");
    for dir in [&fresh, &reuse] {
        for f in &fx.files {
            write_game_file(dir, &f.rel, &f.data);
        }
    }

    let fresh_game = fresh.to_string_lossy().into_owned();
    let reuse_game = reuse.to_string_lossy().into_owned();
    let (code, out, err) = run_binary(&plan_args(&fresh_game, &mock), &[]).await;
    assert_eq!(code, 0, "the fresh plan prints: {err}");
    let fresh_scan = field(plan_line(&out), PLAN_SCAN_BYTES_KEY);
    assert!(fresh_scan > 0);

    let mut seed = relaxed_ctx(reuse.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    seed.scan = true;
    let (_, code) = run(seed).await.expect("seed");
    assert_eq!(code, RunExit::Success);
    age_session(&reuse);
    edit_meta(&reuse, |m| m.fingerprint.print_plan = true);

    let mut reuse_args = plan_args(&reuse_game, &mock);
    reuse_args.push("--fast-resume");
    // `--print-plan` is already in plan_args; --fast-resume is a recorder flag.
    let (code, out, err) = run_binary(&reuse_args, &[]).await;
    assert_eq!(code, 0, "the reused plan prints: {err}");
    let reused_scan = field(plan_line(&out), PLAN_SCAN_BYTES_KEY);
    assert!(
        reused_scan < fresh_scan,
        "the verified files were not scanned again: {reused_scan} < {fresh_scan}"
    );
    mock.stop();
}

// ---------------------------------------------------------------------------
// unflagged discard is non-breaking
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_unflagged_run_discards_the_record_and_keeps_the_summary_line() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let with_record = temp_dir("fr_discard_with");
    let without_record = temp_dir("fr_discard_without");
    for dir in [&with_record, &without_record] {
        for f in &fx.files {
            write_old(dir, &f.rel, &f.data);
        }
        // The seed run bumps config.ini; give the no-record install the same
        // local version so the two otherwise-identical SUMMARY lines agree.
        std::fs::write(
            dir.join("config.ini"),
            format!("[General]\ngame_version={LATEST_TAG}\n"),
        )
        .unwrap();
    }

    let mut seed = relaxed_ctx(with_record.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("the seed run records");
    assert_eq!(code, RunExit::Success);
    assert!(state(&with_record).is_file());
    assert!(sidecar(&with_record).is_file());

    let (result, logs) = logs_of(run(relaxed_ctx(with_record.to_path_buf(), &mock, 1))).await;
    let (s1, c1) = result.expect("an unflagged run still succeeds");
    assert_eq!(c1, RunExit::Success);
    assert!(
        logs.contains("discarded the fast-resume record"),
        "the discard warns on stderr/log: {logs}"
    );
    assert!(!state(&with_record).exists(), "the .redb is gone");
    assert!(!sidecar(&with_record).exists(), "and so is the sidecar");
    assert!(s1.flags.resume_state.is_none());
    assert!(s1.flags.resume_skipped.is_none());

    let (s2, c2) = run(relaxed_ctx(without_record.to_path_buf(), &mock, 1))
        .await
        .expect("the same run without a prior record");
    assert_eq!(c2, RunExit::Success);
    assert_eq!(
        summary_record(&s1, c1.code()).text(),
        summary_record(&s2, c2.code()).text(),
        "the unflagged SUMMARY line is byte-identical"
    );

    mock.stop();
}

// ---------------------------------------------------------------------------
// a plain run discards only after it succeeds
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_plain_run_keeps_the_record_on_a_fatal_error_and_deletes_it_on_success() {
    let fx = build_fixture();
    let dir = temp_dir("fr_plain_deferred");

    let seed_mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }
    let mut seed = relaxed_ctx(dir.to_path_buf(), &seed_mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("the seed run records");
    assert_eq!(code, RunExit::Success);
    let before = std::fs::read(state(&dir)).expect("record bytes");
    seed_mock.stop();

    // A terminal metadata failure is a fatal Err. Prepare may warn, but the
    // deferred delete must not run: the record stays for inspection.
    let failing = MockServer::start(
        fx.clone(),
        MockOpts {
            branch_failure: BranchFailure::NonJson200,
            ..Default::default()
        },
    )
    .await;
    let err = run(relaxed_ctx(dir.to_path_buf(), &failing, 1))
        .await
        .expect_err("a failed metadata phase is fatal");
    assert_eq!(err.exit_code, RunExit::Metadata);
    assert_eq!(
        std::fs::read(state(&dir)).unwrap(),
        before,
        "a fatal Err leaves the record byte for byte intact"
    );
    failing.stop();

    // A successful plain run performs the pending discard and warns.
    let ok_mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let (result, logs) = logs_of(run(relaxed_ctx(dir.to_path_buf(), &ok_mock, 1))).await;
    let (_, code) = result.expect("a plain run still succeeds");
    assert_eq!(code, RunExit::Success);
    assert!(logs.contains("discarded the fast-resume record"), "{logs}");
    assert!(!state(&dir).exists(), "the .redb is gone on success");
    assert!(!sidecar(&dir).exists(), "and so is the sidecar");
    ok_mock.stop();
}

// ---------------------------------------------------------------------------
// mismatches and rolled targets
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_config_mismatch_exits_one_and_keeps_the_record_bytes() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("fr_config_mismatch");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }

    // Durable witness: this seed keeps the context default (no
    // relaxation), so the fresh file's table creation and the pinned
    // store both commit at production durability, as a shipped run's do.
    let mut seed = common::ctx_for(dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("the seed run records");
    assert_eq!(code, RunExit::Success);
    let before = std::fs::read(state(&dir)).expect("record bytes");

    let mut mismatched = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    mismatched.fast_resume = true;
    mismatched.limits.files = Some(1);
    mismatched.scan = true;
    let err = run(mismatched)
        .await
        .expect_err("a fingerprint mismatch is a usage error");
    assert_eq!(err.exit_code, RunExit::Usage);
    let text = format!("{err:#}");
    assert!(
        text.contains("max_files"),
        "a differing field is named: {text}"
    );
    assert!(
        text.contains("scan"),
        "both differing fields are named: {text}"
    );
    assert_eq!(
        std::fs::read(state(&dir)).unwrap(),
        before,
        "the record is kept byte for byte"
    );
    assert!(sidecar(&dir).exists());

    mock.stop();
}

/// The RAM budgets are environmental (P6): a resume with a different budget
/// must not reject the record, because neither budget is part of it.
#[tokio::test]
async fn a_resume_with_a_different_mem_budget_reuses_the_record() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("fr_mem_budget");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }
    let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    seed.limits.global_mem_budget_bytes = Some(1024);
    seed.limits.job_mem_budget_bytes = Some(512);
    let (_, code) = run(seed).await.expect("the seed run records");
    assert_eq!(code, RunExit::Success);
    age_session(&dir);

    let mut resumed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    resumed.resume = true;
    resumed.limits.global_mem_budget_bytes = Some(4096);
    resumed.limits.job_mem_budget_bytes = Some(2048);
    let (summary, code) = run(resumed)
        .await
        .expect("a RAM budget is environmental, not part of the record");
    assert_eq!(code, RunExit::Success);
    assert!(
        matches!(summary.flags.resume_state, Some("reused") | Some("updated")),
        "the record was reused: {:?}",
        summary.flags.resume_state
    );
    mock.stop();
}

#[tokio::test]
async fn bumped_state_or_config_revision_discards_with_a_warning() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;

    for (tag, bump_schema) in [("state_version", true), ("config_revision", false)] {
        let dir = temp_dir(&format!("fr_bump_{tag}"));
        for f in &fx.files {
            write_old(&dir, &f.rel, &f.data);
        }
        let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
        seed.fast_resume = true;
        let (_, code) = run(seed).await.expect("seed");
        assert_eq!(code, RunExit::Success);

        edit_meta(&dir, |m| {
            if bump_schema {
                m.schema = STATE_VERSION + 1;
            } else {
                m.config_revision = CONFIG_REVISION + 1;
            }
        });

        let mut resumed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
        resumed.fast_resume = true;
        let (result, logs) = logs_of(run(resumed)).await;
        let (summary, code) = result.expect("the bump runs fresh");
        assert_eq!(code, RunExit::Success);
        let expected = if bump_schema {
            "unsupported state version"
        } else {
            "incompatible config revision"
        };
        assert!(logs.contains(expected), "{tag}: {logs}");
        assert_eq!(summary.flags.resume_state, Some("written"), "{tag}");
        assert!(
            summary.flags.resume_skipped.unwrap_or(0) == 0,
            "no row from the bumped record was reused: {tag}"
        );
        assert!(state(&dir).is_file(), "a fresh record is written: {tag}");
        let db = StateDb::open_existing(&dir).expect("the new record is valid");
        let meta = db.read_meta().unwrap();
        assert_eq!(meta.schema, STATE_VERSION);
        assert_eq!(meta.config_revision, CONFIG_REVISION);
        drop(db);
    }

    mock.stop();
}

/// A whole record overwritten with garbage is not a database at all.
/// `--fast-resume` warns, discards it and writes a fresh record;
/// `--resume` keeps the documented usage error and keeps the bytes.
#[tokio::test]
async fn a_garbage_record_discards_under_fast_resume_and_errors_under_resume() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;

    let fast_dir = temp_dir("fr_garbage_fast");
    for f in &fx.files {
        write_old(&fast_dir, &f.rel, &f.data);
    }
    let mut seed = relaxed_ctx(fast_dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("seed");
    assert_eq!(code, RunExit::Success);
    std::fs::write(state(&fast_dir), b"not a database").unwrap();

    let game = fast_dir.to_string_lossy().into_owned();
    let args = vec![
        "--game-path",
        &game,
        "--biz",
        "hk4e_global",
        "--fast-resume",
        "--jobs",
        "1",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ];
    let (code, out, err) = run_binary(&args, &[]).await;
    assert_eq!(code, 0, "the garbage record starts fresh: {err}");
    assert!(
        summary_line(&out).contains("resume_state=written"),
        "a fresh record is written: {}",
        summary_line(&out)
    );
    let db = StateDb::open_existing(&fast_dir).expect("the fresh record is valid");
    assert_eq!(db.read_meta().unwrap().schema, STATE_VERSION);

    let resume_dir = temp_dir("fr_garbage_resume");
    for f in &fx.files {
        write_old(&resume_dir, &f.rel, &f.data);
    }
    let mut seed = relaxed_ctx(resume_dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("seed");
    assert_eq!(code, RunExit::Success);
    std::fs::write(state(&resume_dir), b"not a database").unwrap();

    let game = resume_dir.to_string_lossy().into_owned();
    let args = vec![
        "--game-path",
        &game,
        "--resume",
        "--jobs",
        "1",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ];
    let (code, _, err) = run_binary(&args, &[]).await;
    assert_eq!(code, 1, "--resume keeps its usage error: {err}");
    assert_eq!(
        std::fs::read(state(&resume_dir)).unwrap(),
        b"not a database",
        "the garbage record is kept for inspection"
    );
    mock.stop();
}

/// A `--check-only --fast-resume` run writes nothing — including the
/// sidecar a read-only probe used to create when none was present.
#[tokio::test]
async fn a_check_only_probe_creates_no_sidecar() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("fr_check_only_sidecar");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }
    let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("seed");
    assert_eq!(code, RunExit::Success);
    // A check-only run never stores a record, so seed the recorded
    // check_only bit the way the plan-scan case flips print_plan.
    edit_meta(&dir, |m| m.fingerprint.check_only = true);
    std::fs::remove_file(sidecar(&dir)).unwrap();

    let game = dir.to_string_lossy().into_owned();
    let args = vec![
        "--game-path",
        &game,
        "--biz",
        "hk4e_global",
        "--fast-resume",
        "--check-only",
        "--jobs",
        "1",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ];
    let (code, _, err) = run_binary(&args, &[]).await;
    assert_eq!(code, 0, "the check-only probe succeeds: {err}");
    assert!(!sidecar(&dir).exists(), "the probe created no sidecar");
    mock.stop();
}

#[derive(Clone, Copy)]
enum OptIn {
    Fast,
    Resume,
}

#[derive(Clone, Copy)]
enum Roll {
    Tag,
    BuildId,
}

#[tokio::test]
async fn a_rolled_live_target_discards_and_repatches_under_both_opt_ins() {
    let base = build_fixture();
    for mode in [OptIn::Fast, OptIn::Resume] {
        for roll in [Roll::Tag, Roll::BuildId] {
            let tag = match (mode, roll) {
                (OptIn::Fast, Roll::Tag) => "fr_roll_fast_tag",
                (OptIn::Fast, Roll::BuildId) => "fr_roll_fast_build",
                (OptIn::Resume, Roll::Tag) => "fr_roll_resume_tag",
                (OptIn::Resume, Roll::BuildId) => "fr_roll_resume_build",
            };
            let dir = temp_dir(tag);

            let mock1 = MockServer::start(base.clone(), MockOpts::default()).await;
            let mut seed = relaxed_ctx(dir.to_path_buf(), &mock1, 1);
            seed.fast_resume = true;
            let (_, code) = run(seed).await.expect("the seed run patches and records");
            assert_eq!(code, RunExit::Success);
            assert_eq!(row_rels(&dir).len(), 2, "both files were verified");
            mock1.stop();

            // Remove the verified bytes so the fresh run against the rolled
            // target has to patch them again instead of finding them intact.
            for f in &base.files {
                std::fs::remove_file(dir.join(&f.rel)).unwrap();
            }

            let changed_fx = match roll {
                Roll::Tag => {
                    let mut fx = base.clone();
                    fx.latest_tag = "9.9.10-rolled".to_string();
                    fx
                }
                Roll::BuildId => base.clone(),
            };
            let opts = match roll {
                Roll::BuildId => MockOpts {
                    build_id: Some("build_test_rolled".to_string()),
                    ..Default::default()
                },
                Roll::Tag => MockOpts::default(),
            };
            let mock2 = MockServer::start(changed_fx, opts).await;

            let mut ctx = relaxed_ctx(dir.to_path_buf(), &mock2, 1);
            match mode {
                OptIn::Fast => ctx.fast_resume = true,
                OptIn::Resume => ctx.resume = true,
            }
            let (result, logs) = logs_of(run(ctx)).await;
            let (summary, code) = result.expect("a roll is a normal run, not a failure");
            assert_eq!(code, RunExit::Success, "{tag}");
            match roll {
                Roll::Tag => {
                    // A changed latest_tag still rolls the WHOLE record.
                    assert!(
                        logs.contains("live target rolled"),
                        "{tag}: the warning is emitted: {logs}"
                    );
                    assert_eq!(
                        summary.flags.resume_state,
                        Some("discarded"),
                        "{tag}: a roll is reported even though the run patched normally"
                    );
                }
                Roll::BuildId => {
                    // The build id is now a no-row `chunk:build` identity: the
                    // record and its config stay, so this is a scoped roll and
                    // the warning names the manifest identity instead.
                    assert!(
                        logs.contains("manifest identities changed")
                            && logs.contains("chunk:build"),
                        "{tag}: the scoped-roll warning names the identity: {logs}"
                    );
                    assert!(
                        !logs.contains("live target rolled"),
                        "{tag}: no whole-record discard: {logs}"
                    );
                    assert!(
                        matches!(summary.flags.resume_state, Some("updated") | Some("reused")),
                        "{tag}: a scoped roll keeps the record: {:?}",
                        summary.flags.resume_state
                    );
                }
            }
            // The verified files were deleted before this run, so the stat
            // guard legitimately re-verifies them under either rule; do not
            // force a whole-record roll to explain the zero skips.
            assert_eq!(
                summary.flags.resume_skipped,
                Some(0),
                "{tag}: every recorded row was dropped by the stat guard"
            );
            assert!(
                !mock2.chunk_hits().is_empty(),
                "{tag}: the unverified files are patched from scratch"
            );
            for f in &base.files {
                assert_eq!(read_game_file(&dir, &f.rel).unwrap(), f.data, "{tag}");
            }

            match mode {
                OptIn::Fast => {
                    // A whole roll deletes the old record but `--fast-resume`
                    // then writes a fresh one; a scoped roll keeps it and
                    // updates its manifest identities in place. Either way a
                    // record for the NEW target exists under the lock.
                    assert!(state(&dir).is_file(), "{tag}: a record is written");
                    let rolled = match roll {
                        Roll::Tag => "9.9.10-rolled",
                        Roll::BuildId => LATEST_TAG,
                    };
                    let target = StateDb::open_existing(&dir)
                        .unwrap()
                        .read_meta()
                        .unwrap()
                        .target;
                    assert_eq!(
                        target.latest_tag, rolled,
                        "{tag}: the new target is recorded"
                    );
                    age_session(&dir);
                    let mut again = relaxed_ctx(dir.to_path_buf(), &mock2, 1);
                    again.fast_resume = true;
                    let (summary, code) = run(again).await.expect("the fresh record is reusable");
                    assert_eq!(code, RunExit::Success, "{tag}");
                    assert!(
                        matches!(summary.flags.resume_state, Some("reused") | Some("updated")),
                        "{tag}: the next run reuses the fresh record: {:?}",
                        summary.flags.resume_state
                    );
                    assert!(
                        summary.flags.resume_skipped.unwrap_or(0) > 0,
                        "{tag}: verified files were skipped on the next run"
                    );
                }
                OptIn::Resume => match roll {
                    Roll::Tag => {
                        // The whole-record roll loses the record along with its
                        // config, so a later invocation re-supplies the flags.
                        assert!(
                            !state(&dir).exists(),
                            "{tag}: no record is written after a --resume roll"
                        );
                        let game = dir.to_string_lossy().into_owned();
                        let args = vec![
                            "--game-path",
                            &game,
                            "--resume",
                            "--jobs",
                            "1",
                            "--hyp-base",
                            &mock2.hyp_base,
                            "--sophon-base",
                            &mock2.sophon_base,
                        ];
                        let (code, _, err) = run_binary(&args, &[]).await;
                        assert_eq!(code, 1, "{tag}: --resume needs a record: {err}");
                    }
                    Roll::BuildId => {
                        // The scoped roll keeps the record AND its config, so
                        // a later bare --resume still works.
                        assert!(state(&dir).exists(), "{tag}: the record survives");
                        age_session(&dir);
                        let game = dir.to_string_lossy().into_owned();
                        let args = vec![
                            "--game-path",
                            &game,
                            "--resume",
                            "--jobs",
                            "1",
                            "--hyp-base",
                            &mock2.hyp_base,
                            "--sophon-base",
                            &mock2.sophon_base,
                        ];
                        let (code, out, err) = run_binary(&args, &[]).await;
                        assert_eq!(code, 0, "{tag}: the record's config is still usable: {err}");
                        let line = summary_line(&out);
                        assert!(
                            line.contains("resume_state=reused")
                                || line.contains("resume_state=updated"),
                            "{tag}: the kept record is reused: {line}"
                        );
                        assert!(
                            field(line, "resume_skipped") > 0,
                            "{tag}: the re-patched files are skipped: {line}"
                        );
                    }
                },
            }
            mock2.stop();
        }
    }
}

// ---------------------------------------------------------------------------
// per-manifest invalidation at process level
// ---------------------------------------------------------------------------

/// A changed chunk-manifest identity drops only the rows that manifest proved.
///
/// The fixture seam is the smallest possible one: changing `GameFixture::manifest_id`
/// changes the advertised manifest id (and therefore the `chunk:game` digest)
/// while the served zstd body, its checksum and every chunk byte stay identical.
/// A second subsystem (`chunk:en-us`) is added so surviving rows are observable.
#[tokio::test]
async fn a_chunk_manifest_identity_change_drops_only_its_own_rows() {
    let vo = vec![0x45u8; 32];
    let base = build_fixture_spec(
        &FixtureSpec::new(vec![FileSpec::new(
            "game/foo.dat",
            vec![ChunkSpec::new("chunk_foo0", vec![0x41u8; 64], 0)],
        )])
        .with_extra_manifest(ExtraManifestSpec::new(
            "en-us",
            vec![FileSpec::new(
                "game/vo_en.pkg",
                vec![ChunkSpec::new("chunk_vo0", vo.clone(), 0)],
            )],
        )),
    );
    let dir = temp_dir("fr_scoped_chunk");
    for f in &base.files {
        write_old(&dir, &f.rel, &f.data);
    }
    write_old(&dir, "game/vo_en.pkg", &vo);

    let mock1 = MockServer::start(base.clone(), MockOpts::default()).await;
    // Durable witness: both runs in this case keep the context default
    // (no relaxation), so the seed's fresh-file creation and pinned
    // store, and the resumed run's pinned update of the existing
    // record, commit at production durability.
    let mut seed = common::ctx_for(dir.to_path_buf(), &mock1, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("the seed run records three rows");
    assert_eq!(code, RunExit::Success);
    let before = recorded_rows(&dir);
    assert_eq!(before.len(), 2, "both manifests proved a row: {before:?}");
    assert_eq!(
        before
            .iter()
            .find(|(rel, _)| rel == "game/foo.dat")
            .unwrap()
            .1
            .subsystem,
        "chunk:game"
    );
    assert_eq!(
        before
            .iter()
            .find(|(rel, _)| rel == "game/vo_en.pkg")
            .unwrap()
            .1
            .subsystem,
        "chunk:en-us"
    );
    mock1.stop();
    age_session(&dir);

    // Same bytes, different `chunk:game` identity: a scoped roll, not a
    // whole-record discard. A bare --resume proves the config survives too.
    let mut rolled = base.clone();
    rolled.manifest_id = "manifest_test_game_rolled".to_string();
    let mock2 = MockServer::start(rolled, MockOpts::default()).await;
    // Still the durable witness above: no relaxation on this run either.
    let mut second = common::ctx_for(dir.to_path_buf(), &mock2, 1);
    second.resume = true;
    let (result, logs) = logs_of(run(second)).await;
    let (summary, code) = result.expect("a scoped roll is not a failure");
    assert_eq!(code, RunExit::Success);
    assert!(
        logs.contains("manifest identities changed") && logs.contains("chunk:game"),
        "the warning names the rolled subsystem: {logs}"
    );
    assert!(
        !logs.contains("live target rolled"),
        "the record was not discarded: {logs}"
    );
    assert_eq!(
        summary.flags.resume_state,
        Some("updated"),
        "an identity-only change is an update"
    );
    assert_eq!(
        summary.flags.resume_skipped,
        Some(1),
        "only the untouched subsystem's row survived"
    );
    assert!(state(&dir).is_file(), "the record is kept");
    let after = recorded_rows(&dir);
    assert_eq!(after.len(), 2, "the dropped row is re-proved, not lost");
    assert_eq!(
        after
            .iter()
            .find(|(rel, _)| rel == "game/foo.dat")
            .unwrap()
            .1
            .subsystem,
        "chunk:game"
    );
    assert_eq!(
        after
            .iter()
            .find(|(rel, _)| rel == "game/vo_en.pkg")
            .unwrap()
            .1
            .subsystem,
        "chunk:en-us"
    );

    // Bare --resume (no --biz) still works: the rolled run kept the config.
    age_session(&dir);
    let game = dir.to_string_lossy().into_owned();
    let args = vec![
        "--game-path",
        &game,
        "--resume",
        "--jobs",
        "1",
        "--hyp-base",
        &mock2.hyp_base,
        "--sophon-base",
        &mock2.sophon_base,
    ];
    let (code, out, err) = run_binary(&args, &[]).await;
    assert_eq!(code, 0, "the kept config is reusable: {err}");
    let line = summary_line(&out);
    assert!(
        line.contains("resume_state=reused") || line.contains("resume_state=updated"),
        "the identities now match: {line}"
    );
    assert_eq!(field(line, "resume_skipped"), 2, "{line}");
    mock2.stop();
}

// ---------------------------------------------------------------------------
// --resume with no config flags
// ---------------------------------------------------------------------------

#[tokio::test]
async fn resume_with_no_config_flags_reaches_the_live_apis() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("fr_resume_binary");
    let game = dir.to_string_lossy().into_owned();
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }

    let first = vec![
        "--game-path",
        &game,
        "--biz",
        "hk4e_global",
        "--fast-resume",
        "--repair-mode",
        "temp",
        "--jobs",
        "1",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ];
    let (code, out, err) = run_binary(&first, &[]).await;
    assert_eq!(code, 0, "the recording run succeeds: {err}");
    assert!(summary_line(&out).contains("repair_mode=temp"));

    // No --biz and no --repair-mode: both come from the recorded fingerprint,
    // while the endpoint overrides and jobs remain settable.
    let second = vec![
        "--game-path",
        &game,
        "--resume",
        "--jobs",
        "1",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ];
    let (code, out, err) = run_binary(&second, &[]).await;
    assert_eq!(code, 0, "clap accepts a bare --resume: {err}");
    assert!(!err.contains("error:"), "there is no clap error: {err}");
    let line = summary_line(&out);
    assert!(
        line.contains("repair_mode=temp"),
        "the recorded config was used: {line}"
    );

    let targets = mock.request_targets();
    for api in ["getGameBranches", "getGameConfigs", "getBuild"] {
        assert!(
            targets.iter().any(|target| target.contains(api)),
            "the resumed run still queried {api}: {targets:?}"
        );
    }
    assert!(field(line, "resume_skipped") > 0, "{line}");
    mock.stop();
}

// ---------------------------------------------------------------------------
// partial runs
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_failed_file_leaves_a_partial_record_that_resume_finishes() {
    let fx = build_fixture_with_lies(Lies {
        wrong_file_md5: vec!["game/bar.dat".to_string()],
        ..Default::default()
    });
    let mock1 = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("fr_partial_failed");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }

    let mut first = relaxed_ctx(dir.to_path_buf(), &mock1, 1);
    first.fast_resume = true;
    let (_, code) = run(first).await.expect("a failed file is an exit code");
    assert_eq!(code, RunExit::Write, "one file failed its final gate");
    assert_eq!(row_rels(&dir), vec!["game/foo.dat".to_string()]);
    mock1.stop();

    age_session(&dir);

    // The second run uses a clean origin; only the file that never passed its
    // gate is fetched and repaired, while foo's verified row is a skip.
    // The clean origin's chunk-manifest checksum differs from the lying
    // fixture's, so `chunk:game` is legitimately invalidated under the new
    // scoped rule and foo is re-verified rather than skipped by the stat guard.
    let clean = build_fixture();
    let mock2 = MockServer::start(clean.clone(), MockOpts::default()).await;
    let mut second = relaxed_ctx(dir.to_path_buf(), &mock2, 1);
    second.resume = true;
    let (summary, code) = run(second).await.expect("the partial run resumes");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.flags.resume_skipped, Some(0));
    assert_eq!(summary.files_repaired.load(Ordering::Relaxed), 0);
    assert_eq!(summary.files_failed.load(Ordering::Relaxed), 0);
    assert_eq!(
        row_rels(&dir),
        vec!["game/bar.dat".to_string(), "game/foo.dat".to_string()]
    );
    assert!(
        mock2.chunk_hits().is_empty(),
        "the already-correct file passed the whole-file gate without a chunk download"
    );
    for f in &clean.files {
        assert_eq!(read_game_file(&dir, &f.rel).unwrap(), f.data);
    }
    mock2.stop();
}

#[tokio::test]
async fn a_runtime_ceiling_leaves_a_partial_record_that_resume_finishes() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("fr_partial_limit");

    // foo is 128 bytes (two 64-byte chunks), bar is 48. A 128-byte write
    // ceiling lets foo be repaired and recorded, then stops bar before its
    // first write. Neither write is pre-flight checked, so this is a runtime
    // exit 5 rather than a plan refusal.
    let mut first = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    first.fast_resume = true;
    first.limits.write_bytes = Some(128);
    let (summary, code) = run(first).await.expect("a ceiling is an exit code");
    assert_eq!(code, RunExit::Limit);
    assert_eq!(summary.flags.stopped, Some("--max-write-bytes"));
    // Both file tasks race for the same window, so either one can be the file
    // that fits under the ceiling. Exactly one gate passed and earned a row.
    let partial = row_rels(&dir);
    assert_eq!(
        partial.len(),
        1,
        "only the repaired file was recorded: {partial:?}"
    );
    let (done, pending) = if partial[0] == fx.files[0].rel {
        (&fx.files[0], &fx.files[1])
    } else {
        (&fx.files[1], &fx.files[0])
    };
    assert_eq!(read_game_file(&dir, &done.rel).unwrap(), done.data);
    assert_ne!(
        read_game_file(&dir, &pending.rel).unwrap(),
        pending.data,
        "the stopped file was not fully repaired"
    );

    age_session(&dir);

    // --resume takes the ceiling from the record: the same limit now fits the
    // one remaining file because the recorded one is skipped without a write.
    let mut second = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    second.resume = true;
    second.limits.write_bytes = Some(128);
    let (summary, code) = run(second).await.expect("the partial run resumes");
    assert_eq!(code, RunExit::Success, "the second run finishes the work");
    assert_eq!(summary.flags.resume_skipped, Some(1));
    assert_eq!(summary.files_repaired.load(Ordering::Relaxed), 1);
    assert_eq!(row_rels(&dir).len(), 2);
    for f in &fx.files {
        assert_eq!(read_game_file(&dir, &f.rel).unwrap(), f.data);
    }
    mock.stop();
}

// ---------------------------------------------------------------------------
// persistent assets
// ---------------------------------------------------------------------------

const HOTFIX_A: &[u8] = include_bytes!("fixtures/persistent_inputs/samples/fixtures/hotfix_a.blk");

fn single_manifest() -> Vec<u8> {
    b"{\"remoteName\":\"blocks/00/11111111.blk\",\
      \"md5\":\"b2d3f56bc197fd985d5965079b5e7148\",\
      \"hash\":\"f7c67301db6713f0\",\"fileSize\":64}\n"
        .to_vec()
}

fn manifest_server_for(body: &[u8]) -> ScriptedServer {
    ScriptedServer::start(vec![
        Reply::new(200, body),
        Reply::new(200, body),
        Reply::new(200, body),
    ])
}

fn single_asset_dispatch(manifest_server: &ScriptedServer, hotfix_base: &str) -> DispatchInfo {
    let body = single_manifest();
    let mut info = persistent_dispatch(
        manifest_server.base(),
        "GenshinImpact",
        [
            (ManifestKind::Res, "res.ndjson", &body),
            (ManifestKind::Data, "data.ndjson", &body),
            (ManifestKind::Silence, "silence.ndjson", &body),
        ],
    );
    info.client_game_res_url = format!("{hotfix_base}/game_res");
    info.client_audio_assets_url = format!("{hotfix_base}/audio_assets");
    info.client_design_data_url = format!("{hotfix_base}/design_data");
    info.client_silence_data_url = format!("{hotfix_base}/silence_data");
    info
}

#[tokio::test]
async fn with_persistent_record_round_trips_and_skips_the_hotfix() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let manifests = manifest_server_for(&single_manifest());
    let hotfix = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
    let dir = temp_dir("fr_persistent");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }
    write_old(&dir, HOTFIX_REL, HOTFIX_A);

    let info = single_asset_dispatch(&manifests, hotfix.base());
    let mut first = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    first.with_persistent = true;
    first.persistent_dispatch_override = Some(persistent_override(info.clone()));
    first.fast_resume = true;
    let (summary, code) = run(first).await.expect("the persistent run succeeds");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.flags.persistent_files, Some(1));
    let rows = recorded_rows(&dir);
    assert!(
        rows.iter().any(|(rel, _)| rel == HOTFIX_REL),
        "an intact hotfix earns a verified row: {rows:?}"
    );

    age_session(&dir);

    let mut second = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    second.with_persistent = true;
    second.persistent_dispatch_override = Some(persistent_override(info));
    second.resume = true;
    let (summary, code) = run(second).await.expect("the partial run resumes");
    assert_eq!(code, RunExit::Success);
    assert!(
        summary.flags.resume_skipped.unwrap_or(0) >= 1,
        "a recorded file was skipped without being re-read"
    );
    assert_eq!(hotfix.hits(), 0, "the hotfix was not downloaded again");
    assert_eq!(summary.flags.persistent_files, Some(1));
    assert!(
        recorded_rows(&dir).iter().any(|(rel, _)| rel == HOTFIX_REL),
        "the hotfix row round-tripped"
    );
    mock.stop();
}

/// A dispatcher revision change rolls `persistent:res` only: its hotfix row is
/// invalidated, while the two base (`chunk:game`) rows stay skipped. The manifest
/// body and its MD5 gate are unchanged, so the intact hotfix needs no download.
#[tokio::test]
async fn a_persistent_identity_change_drops_only_persistent_rows() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let manifests = manifest_server_for(&single_manifest());
    let hotfix = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
    let dir = temp_dir("fr_scoped_persistent");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }
    write_old(&dir, HOTFIX_REL, HOTFIX_A);

    let info = single_asset_dispatch(&manifests, hotfix.base());
    let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    seed.with_persistent = true;
    seed.persistent_dispatch_override = Some(persistent_override(info.clone()));
    seed.fast_resume = true;
    let (_, code) = run(seed)
        .await
        .expect("the seed run records all three rows");
    assert_eq!(code, RunExit::Success);
    assert_eq!(row_rels(&dir).len(), 3);
    assert_eq!(
        recorded_rows(&dir)
            .iter()
            .find(|(rel, _)| rel == HOTFIX_REL)
            .unwrap()
            .1
            .subsystem,
        "persistent:res"
    );
    age_session(&dir);

    let mut rolled_info = info.clone();
    rolled_info.res_revision += 1; // identity only: same served NDJSON and MD5
    let mut second = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    second.with_persistent = true;
    second.persistent_dispatch_override = Some(persistent_override(rolled_info));
    second.resume = true;
    let (result, logs) = logs_of(run(second)).await;
    let (summary, code) = result.expect("a scoped roll is not a failure");
    assert_eq!(code, RunExit::Success);
    assert!(
        logs.contains("manifest identities changed") && logs.contains("persistent:res"),
        "the warning names the persistent subsystem: {logs}"
    );
    assert!(
        !logs.contains("live target rolled"),
        "the record was not discarded: {logs}"
    );
    assert_eq!(summary.flags.resume_state, Some("updated"));
    assert_eq!(
        summary.flags.resume_skipped,
        Some(2),
        "the base rows survive; only the hotfix row is re-verified"
    );
    assert_eq!(
        hotfix.hits(),
        0,
        "the intact hotfix was not downloaded again"
    );
    assert_eq!(row_rels(&dir).len(), 3, "all rows are re-proved");
    assert!(state(&dir).is_file(), "the record is kept");
    mock.stop();
}

// ---------------------------------------------------------------------------
// purge keeps and a concurrent run
// ---------------------------------------------------------------------------

#[tokio::test]
async fn purge_flags_keep_the_database_and_its_lock_sidecar() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;

    for (tag, before, after) in [
        ("fr_purge_before", true, false),
        ("fr_purge_after", false, true),
    ] {
        let dir = temp_dir(tag);
        for f in &fx.files {
            write_old(&dir, &f.rel, &f.data);
        }
        let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
        seed.fast_resume = true;
        seed.purge_before = before;
        seed.purge_after = after;
        let (_, code) = run(seed).await.expect("seed");
        assert_eq!(code, RunExit::Success);

        write_game_file(&dir, "stray/orphan.dat", &[0x5Au8; 64]);
        let mut purge = relaxed_ctx(dir.to_path_buf(), &mock, 1);
        purge.fast_resume = true;
        purge.purge_before = before;
        purge.purge_after = after;
        let (summary, code) = run(purge).await.expect("the purge run");
        assert_eq!(code, RunExit::Success);
        assert!(
            read_game_file(&dir, "stray/orphan.dat").is_none(),
            "{tag}: the purge still removed the orphan"
        );
        assert!(
            summary.deleted_extra_bytes.load(Ordering::Relaxed) > 0,
            "{tag}: a delete really happened"
        );
        assert!(state(&dir).is_file(), "{tag}: the .redb survived the purge");
        assert!(
            sidecar(&dir).is_file(),
            "{tag}: the -lock sidecar survived the purge"
        );
    }

    // --purge-only never stores a record, so seed one with a plain fast-resume
    // run and flip the recorded fingerprint's purge_only bit through the leaf's
    // public write API. The keep set is what must protect the files below.
    let dir = temp_dir("fr_purge_only");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }
    let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("seed");
    assert_eq!(code, RunExit::Success);
    edit_meta(&dir, |m| m.fingerprint.purge_only = true);
    write_game_file(&dir, "stray/orphan.dat", &[0x5Bu8; 64]);

    let mut purge = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    purge.fast_resume = true;
    purge.purge_only = true;
    let (summary, code) = run(purge).await.expect("the purge-only run");
    assert_eq!(code, RunExit::Success);
    assert!(
        read_game_file(&dir, "stray/orphan.dat").is_none(),
        "purge-only removed the orphan"
    );
    assert!(summary.flags.config_bumped_zero);
    assert!(state(&dir).is_file(), "the .redb survived --purge-only");
    assert!(
        sidecar(&dir).is_file(),
        "the -lock sidecar survived --purge-only"
    );

    mock.stop();
}

#[tokio::test]
async fn a_run_while_the_install_lock_is_held_refuses_without_consuming_the_record() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;
    let dir = temp_dir("fr_held_lock");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }

    let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("seed");
    assert_eq!(code, RunExit::Success);
    let before = std::fs::read(state(&dir)).expect("record bytes before");

    // Hold the install lock as a first run would. The state sidecar is a
    // different lock, so prepare() can still read the record — the refusal has
    // to come from execute_phase, with the store never reached.
    let held = Lock::acquire(&dir).expect("the test holds the install lock");
    let mut second = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    second.fast_resume = true;
    let err = run(second).await.expect_err("a second run is refused");
    assert_eq!(
        err.exit_code,
        RunExit::Write,
        "the live lock is a write refusal"
    );
    assert_eq!(
        std::fs::read(state(&dir)).unwrap(),
        before,
        "the prior record is not touched by the refused run"
    );
    assert!(sidecar(&dir).is_file());
    drop(held);

    mock.stop();
}

// ---------------------------------------------------------------------------
// the stat guard drops stale rows
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_stat_guard_drops_rows_for_changed_size_changed_mtime_and_missing_files() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;

    for case in ["size", "mtime", "missing"] {
        let dir = temp_dir(&format!("fr_stat_{case}"));
        for f in &fx.files {
            write_old(&dir, &f.rel, &f.data);
        }
        let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
        seed.fast_resume = true;
        let (_, code) = run(seed).await.expect("seed");
        assert_eq!(code, RunExit::Success);
        age_session(&dir);
        let before = recorded_rows(&dir);
        let original_mtime = before
            .iter()
            .find(|(rel, _)| rel == "game/foo.dat")
            .unwrap()
            .1
            .rec
            .mtime_ns;

        let foo = dir.join("game/foo.dat");
        match case {
            "size" => {
                let mut grown = fx.files[0].data.clone();
                grown.push(0x5A);
                write_old(&dir, "game/foo.dat", &grown);
            }
            "mtime" => set_mtime(
                &foo,
                stamp_ago(Duration::from_secs(30)).expect("an older stamp"),
            ),
            "missing" => std::fs::remove_file(&foo).unwrap(),
            other => panic!("unknown case {other}"),
        }

        let mut second = relaxed_ctx(dir.to_path_buf(), &mock, 1);
        second.fast_resume = true;
        let (summary, code) = run(second)
            .await
            .expect("the guard re-verifies the changed file");
        assert_eq!(code, RunExit::Success, "{case}");
        assert_eq!(summary.flags.resume_skipped, Some(1), "{case}");
        let after = recorded_rows(&dir);
        assert_eq!(after.len(), 2, "{case}: the row is re-proved, not lost");
        let new_mtime = after
            .iter()
            .find(|(rel, _)| rel == "game/foo.dat")
            .unwrap()
            .1
            .rec
            .mtime_ns;
        assert_ne!(new_mtime, original_mtime, "{case}: the row was re-read");
        assert_eq!(
            read_game_file(&dir, "game/foo.dat").unwrap(),
            fx.files[0].data,
            "{case}: the repaired bytes still match"
        );
        if case == "missing" {
            assert!(
                !mock.chunk_hits().is_empty(),
                "{case}: the unverified file was downloaded again"
            );
        }
    }

    mock.stop();
}

// ---------------------------------------------------------------------------
// CLI exclusivity
// ---------------------------------------------------------------------------

#[tokio::test]
async fn resume_rejects_output_flags_and_the_fast_resume_mode_at_the_process_level() {
    let dir = temp_dir("fr_cli_conflict");
    let game = dir.to_string_lossy().into_owned();
    let base = [
        "--hyp-base",
        "http://127.0.0.1:1",
        "--sophon-base",
        "http://127.0.0.1:1",
    ];

    let mut with_biz = vec!["--game-path", &game, "--resume", "--biz", "hk4e_global"];
    with_biz.extend(base);
    let (code, _, err) = run_binary(&with_biz, &[]).await;
    assert_eq!(code, 1, "an output flag conflicts with --resume: {err}");
    assert!(err.contains("cannot be used with"), "{err}");

    let mut both = vec!["--game-path", &game, "--resume", "--fast-resume"];
    both.extend(base);
    let (code, _, err) = run_binary(&both, &[]).await;
    assert_eq!(code, 1, "the two opt-ins are exclusive: {err}");
    assert!(err.contains("cannot be used with"), "{err}");
}

// ---------------------------------------------------------------------------
// `--update` trust × fast-resume
// ---------------------------------------------------------------------------

/// The two-version update fixture, mirrored from the repair staging module
/// (this root is a separate test binary): unchanged across versions, and
/// changed in its second chunk.
fn upd_spec() -> FixtureSpec {
    FixtureSpec::new(vec![
        FileSpec::new(
            "game/unchanged.dat",
            vec![
                ChunkSpec::new("upd_u0", vec![b'U'; 64], 0),
                ChunkSpec::new("upd_u1", vec![b'u'; 64], 64),
            ],
        ),
        FileSpec::new(
            "game/changed.dat",
            vec![
                ChunkSpec::new("upd_c0", vec![b'C'; 64], 0),
                ChunkSpec::new("upd_c1", vec![b'N'; 64], 64),
            ],
        ),
    ])
    .with_old(vec![
        FileSpec::new(
            "game/unchanged.dat",
            vec![
                ChunkSpec::new("old_u0", vec![b'U'; 64], 0),
                ChunkSpec::new("old_u1", vec![b'u'; 64], 64),
            ],
        ),
        FileSpec::new(
            "game/changed.dat",
            vec![
                ChunkSpec::new("old_c0", vec![b'C'; 64], 0),
                ChunkSpec::new("old_c1", vec![b'O'; 64], 64),
            ],
        ),
    ])
}

/// Lay out the update tree: old local version, a corrupt unchanged file,
/// and a changed file still holding its old second chunk.
fn upd_write_tree(dir: &Path) {
    std::fs::create_dir_all(dir).expect("the game dir");
    std::fs::write(
        dir.join("config.ini"),
        format!("[General]\ngame_version={LOCAL_TAG}\n"),
    )
    .expect("config.ini writes");
    write_game_file(dir, "game/unchanged.dat", &[0xFFu8; 128]);
    let mut changed_old = vec![b'C'; 64];
    changed_old.extend(vec![b'O'; 64]);
    write_game_file(dir, "game/changed.dat", &changed_old);
}

/// Case 16: `--fast-resume --update` round-trips. Dropping `--update`
/// under `--fast-resume` is a usage error naming `update_trusted` with
/// the record kept byte-for-byte; a bare `--resume` (no `--update` flag)
/// restores the recorded trust and completes over the trusted file.
#[tokio::test]
async fn update_trusted_round_trips_and_resume_restores_it() {
    let mock = MockServer::start(build_fixture_spec(&upd_spec()), MockOpts::default()).await;
    let dir = temp_dir("fr_update_round_trip");
    upd_write_tree(&dir);

    // Durable witness seed (production commit policy), as in
    // `a_config_mismatch_exits_one_and_keeps_the_record_bytes`.
    let mut seed = common::ctx_for(dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    seed.update_trusted = true;
    let (summary, code) = run(seed).await.expect("the recording update run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.flags.trusted, Some(1));
    assert!(state(&dir).is_file(), "the recording run writes the record");
    assert_eq!(
        row_rels(&dir),
        vec!["game/changed.dat".to_string()],
        "only the gate-passed changed file earns a row; the trusted file \
         was never a unit"
    );
    let before = std::fs::read(state(&dir)).expect("record bytes");

    // Dropping --update under --fast-resume: fingerprint mismatch naming
    // the field, record kept.
    let mut dropped = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    dropped.fast_resume = true;
    let err = run(dropped)
        .await
        .expect_err("dropping --update mismatches the recorded fingerprint");
    assert_eq!(err.exit_code, RunExit::Usage);
    let text = format!("{err:#}");
    assert!(
        text.contains("update_trusted"),
        "the field is named: {text}"
    );
    assert_eq!(
        std::fs::read(state(&dir)).unwrap(),
        before,
        "the record is kept byte for byte"
    );

    // Bare --resume restores update_trusted from the record: the run
    // completes with the trusted skip and no --update flag anywhere.
    age_session(&dir);
    let game = dir.to_string_lossy().into_owned();
    let args = vec![
        "--game-path",
        &game,
        "--resume",
        "--jobs",
        "1",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ];
    let (code, out, err) = run_binary(&args, &[]).await;
    assert_eq!(code, 0, "the resumed update run succeeds: {err}");
    let line = summary_line(&out);
    assert_eq!(field(line, "trusted"), 1, "trust was restored: {line}");
    assert_eq!(field(line, "trusted_bytes"), 128, "{line}");
    assert_eq!(
        read_game_file(&dir, "game/unchanged.dat").unwrap(),
        vec![0xFFu8; 128],
        "the resumed trusted skip left the corrupt file unread"
    );
    mock.stop();
}

/// Case 17: a revision-1 record (the pre-`update_trusted` config
/// revision, seeded by editing the stored revision the way the
/// bumped-revision case edits it upward) discards + runs fresh under
/// `--fast-resume` and is a usage refusal under `--resume`, record kept.
#[tokio::test]
async fn a_revision_one_record_discards_under_fast_resume_and_refuses_under_resume() {
    let fx = build_fixture();
    let mock = MockServer::start(fx.clone(), MockOpts::default()).await;

    // --fast-resume: warn, discard, write a fresh current-revision record.
    let dir = temp_dir("fr_revision_one_fast");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }
    let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("seed");
    assert_eq!(code, RunExit::Success);
    edit_meta(&dir, |m| m.config_revision = 1);

    let mut again = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    again.fast_resume = true;
    let (result, logs) = logs_of(run(again)).await;
    let (summary, code) = result.expect("a revision-1 record restarts fresh");
    assert_eq!(code, RunExit::Success);
    assert!(
        logs.contains("incompatible config revision"),
        "the discard warns: {logs}"
    );
    assert_eq!(summary.flags.resume_state, Some("written"));
    assert_eq!(summary.flags.resume_skipped.unwrap_or(0), 0);
    let db = StateDb::open_existing(&dir).expect("the fresh record is valid");
    assert_eq!(db.read_meta().unwrap().config_revision, CONFIG_REVISION);
    drop(db);

    // --resume: exit 1, record bytes kept for inspection.
    let dir = temp_dir("fr_revision_one_resume");
    for f in &fx.files {
        write_old(&dir, &f.rel, &f.data);
    }
    let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    let (_, code) = run(seed).await.expect("seed");
    assert_eq!(code, RunExit::Success);
    edit_meta(&dir, |m| m.config_revision = 1);
    let before = std::fs::read(state(&dir)).expect("record bytes");

    let game = dir.to_string_lossy().into_owned();
    let args = vec![
        "--game-path",
        &game,
        "--resume",
        "--jobs",
        "1",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ];
    let (code, _, err) = run_binary(&args, &[]).await;
    assert_eq!(code, 1, "--resume refuses a revision-1 record: {err}");
    assert!(
        err.contains("config revision 1"),
        "the refusal names the revision: {err}"
    );
    assert_eq!(
        std::fs::read(state(&dir)).unwrap(),
        before,
        "the refused record is kept byte for byte"
    );
    mock.stop();
}

/// Case 18: a trusted file earns no recorder row, so nothing about the
/// `--update --fast-resume` run vouches for it later — a plain
/// `--check-only` still reports the corrupt trusted file damaged.
#[tokio::test]
async fn a_trusted_file_earns_no_row_and_check_only_still_catches_it() {
    let mock = MockServer::start(build_fixture_spec(&upd_spec()), MockOpts::default()).await;
    let dir = temp_dir("fr_update_no_row");
    upd_write_tree(&dir);

    let mut seed = relaxed_ctx(dir.to_path_buf(), &mock, 1);
    seed.fast_resume = true;
    seed.update_trusted = true;
    let (summary, code) = run(seed).await.expect("the update recording run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.flags.trusted, Some(1));
    assert_eq!(
        row_rels(&dir),
        vec!["game/changed.dat".to_string()],
        "the trusted corrupt file earned no recorder row"
    );

    let mut check = common::ctx_for(dir.to_path_buf(), &mock, 1);
    check.check_only = true;
    let (summary, code) = run(check).await.expect("the plain check-only run");
    assert_eq!(code, RunExit::CheckFailed);
    assert_eq!(
        summary.files_failed.load(Ordering::Relaxed),
        1,
        "the corrupt trusted file is still damage to a trusting-nothing check"
    );
    assert_eq!(
        read_game_file(&dir, "game/unchanged.dat").unwrap(),
        vec![0xFFu8; 128],
        "the check read it and left it exactly as corrupt as it found it"
    );
    mock.stop();
}
