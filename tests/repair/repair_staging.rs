//! Staging, `--update` and predownload-target integration cases (the
//! contracts in `docs/girpr/machine-contracts.md`, "Staging store" and
//! "Update operation"; the case numbers are local to this file and its
//! siblings — the fast-resume cases live in `tests/fast_resume.rs` and the
//! CLI-surface cases in `tests/cli_contract.rs`).
//!
//! Every expected byte figure is derived here from the fixture spec's own
//! payloads (the mock serves `zstd(payload)` verbatim, so a chunk's
//! compressed size is that frame's length), never copied from a run's
//! observed SUMMARY. Chunk-hit expectations are set/count equalities over
//! the mock's journal, sliced from a mark taken before the run under test.

// Tests assert with `unwrap`/`expect`; the lint is for code a user runs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use girpr::RunExit;
use girpr::StageTarget;
use girpr_repair_policy::RepairMode;

use crate::common::{
    ChunkSpec, FileSpec, FixtureSpec, LATEST_TAG, LOCAL_TAG, MockOpts, MockServer,
    PRE_DOWNLOAD_TAG, build_fixture_spec, ctx_for, field, load_counters, logs_of, md5hex,
    read_game_file, run, run_binary, scope, temp_dir, write_game_file, zstd_bytes,
};

// ---------------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------------

/// One deterministic payload of `len` copies of `byte`.
fn payload(byte: u8, len: usize) -> Vec<u8> {
    vec![byte; len]
}

/// The compressed size the mock serves for `bytes`: one zstd frame, exactly
/// the frame the fixture builder puts in the chunk store.
fn comp(bytes: &[u8]) -> u64 {
    zstd_bytes(bytes).len() as u64
}

/// Saturating sum of compressed sizes over independent payloads.
fn comp_sum(payloads: &[&[u8]]) -> u64 {
    payloads
        .iter()
        .fold(0u64, |total, p| total.saturating_add(comp(p)))
}

/// The blob path the store leaf spells for one decoded payload:
/// `<store>/blobs/<md5[0..2]>/<md5>_<size>.zst`.
fn blob_path(store: &Path, plain: &[u8]) -> PathBuf {
    let hex = md5hex(plain);
    store
        .join("blobs")
        .join(&hex[..2])
        .join(format!("{hex}_{}.zst", plain.len()))
}

/// Chunk hits since `mark`, in journal order.
fn hits_since(mock: &MockServer, mark: usize) -> Vec<String> {
    mock.chunk_hits()[mark..].to_vec()
}

/// The set of chunk ids in `hits` (duplicates collapsed).
fn hit_set(hits: &[String]) -> BTreeSet<String> {
    hits.iter().cloned().collect()
}

/// How many times `id` appears in `hits`.
fn hit_count(hits: &[String], id: &str) -> usize {
    hits.iter().filter(|hit| *hit == id).count()
}

/// A set of literal ids, for `hit_set` comparisons.
fn id_set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

/// Every regular file under `root`, as relative path -> bytes. Directories
/// themselves are not entries (an empty shard dir is not a file a run could
/// have touched).
fn tree_map(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .expect("a walked path sits under the root")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, std::fs::read(&path).expect("a walked file reads back"));
            }
        }
    }
    out
}

/// Every relative path under `root`, files and directories alike.
fn tree_listing(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .expect("a walked path sits under the root")
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel);
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
    out
}

/// Write a minimal `config.ini` naming `version` as the local version.
fn write_config(game: &Path, version: &str) {
    std::fs::create_dir_all(game).expect("the game dir");
    std::fs::write(
        game.join("config.ini"),
        format!("[General]\ngame_version={version}\n"),
    )
    .expect("config.ini writes");
}

/// Read `config.ini` as text, expecting it to exist.
fn read_config(game: &Path) -> String {
    std::fs::read_to_string(game.join("config.ini")).expect("config.ini reads back")
}

/// A context with the staging store configured at `store`.
fn staging_ctx(game: &Path, mock: &MockServer, store: &Path, jobs: usize) -> girpr::RunCtx {
    let mut ctx = ctx_for(game.to_path_buf(), mock, jobs);
    ctx.staging_dir = Some(store.to_path_buf());
    ctx
}

/// The workhorse staging fixture: `alpha.dat` (A then B) and `beta.dat` (C),
/// three distinct chunk identities, no local build.
fn alpha_beta_spec() -> FixtureSpec {
    FixtureSpec::new(vec![
        FileSpec::new(
            "game/alpha.dat",
            vec![
                ChunkSpec::new("s_alpha0", payload(b'A', 64), 0),
                ChunkSpec::new("s_alpha1", payload(b'B', 64), 64),
            ],
        ),
        FileSpec::new(
            "game/beta.dat",
            vec![ChunkSpec::new("s_beta0", payload(b'C', 48), 0)],
        ),
    ])
}

/// Lay out damaged game files for the alpha/beta fixture: alpha present but
/// every byte wrong (same length), beta absent.
fn damage_alpha_beta(game: &Path) {
    write_game_file(game, "game/alpha.dat", &payload(0xFF, 128));
}

/// The correct alpha/beta bytes, from the spec's own layout.
fn alpha_bytes() -> Vec<u8> {
    let mut bytes = payload(b'A', 64);
    bytes.extend(payload(b'B', 64));
    bytes
}

// ---------------------------------------------------------------------------
// Staging cases 1-9
// ---------------------------------------------------------------------------

/// Case 1: `--stage-only` fetches exactly the distinct missing-blob set —
/// beta's second chunk carries the *same decoded identity* as alpha's
/// second chunk under a different id, so it is fetched zero times — writes
/// no game file, bumps no config, leaves no `predownload=`, and a second
/// run fetches nothing at all.
#[tokio::test]
async fn stage_only_fetches_exactly_the_distinct_missing_blobs_and_touches_nothing() {
    let spec = FixtureSpec::new(vec![
        FileSpec::new(
            "game/alpha.dat",
            vec![
                ChunkSpec::new("s_alpha0", payload(b'A', 64), 0),
                ChunkSpec::new("s_alpha1", payload(b'B', 64), 64),
            ],
        ),
        FileSpec::new(
            "game/beta.dat",
            vec![
                ChunkSpec::new("s_beta0", payload(b'C', 48), 0),
                // Same payload as `s_alpha1`: same IdentityKey, other id.
                ChunkSpec::new("s_shared", payload(b'B', 64), 48),
            ],
        ),
    ]);
    let mock = MockServer::start(build_fixture_spec(&spec), MockOpts::default()).await;
    let root = temp_dir("stage_only_exact");
    let game = root.join("install");
    let store = root.join("store");
    // Damaged alpha, correct beta, and a config naming an unserved local
    // version (no local build, so no chunk is locally reusable).
    write_game_file(&game, "game/alpha.dat", &payload(0xFF, 128));
    let mut beta = payload(b'C', 48);
    beta.extend(payload(b'B', 64));
    write_game_file(&game, "game/beta.dat", &beta);
    write_config(&game, "1.0.0-long-gone");
    let tree_before = tree_map(&game);
    let config_before = read_config(&game);

    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    let (summary, code) = run(ctx).await.expect("the stage-only run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        hit_set(&mock.chunk_hits()),
        id_set(&["s_alpha0", "s_alpha1", "s_beta0"]),
        "exactly the distinct missing identities cross the wire once each; \
         the duplicate-identity chunk `s_shared` is never fetched: {:?}",
        mock.chunk_hits()
    );
    assert_eq!(mock.chunk_hits().len(), 3, "no duplicate fetch at all");
    assert_eq!(
        tree_map(&game),
        tree_before,
        "stage-only writes no game file (tree hash unchanged)"
    );
    assert_eq!(read_config(&game), config_before, "no config bump");
    assert!(
        !read_config(&game).contains("predownload="),
        "stage-only never writes predownload="
    );
    let want_bytes = comp_sum(&[&payload(b'A', 64), &payload(b'B', 64), &payload(b'C', 48)]);
    assert_eq!(
        summary.flags.staged_bytes,
        Some(want_bytes),
        "the stage-only SUMMARY tallies the three fetched blobs' compressed bytes"
    );
    assert_eq!(
        summary.flags.staged_hits, None,
        "stage-only emits staged_bytes only, never staged_hits"
    );
    for plain in [&payload(b'A', 64), &payload(b'B', 64), &payload(b'C', 48)] {
        assert_eq!(
            std::fs::read(blob_path(&store, plain)).expect("the blob is in the store"),
            zstd_bytes(plain),
            "the published blob is the served compressed frame verbatim"
        );
    }

    // Second run: every blob present, so nothing crosses the wire again.
    let mark = mock.chunk_hits().len();
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    let (summary, code) = run(ctx).await.expect("the second stage-only run");
    assert_eq!(code, RunExit::Success);
    assert!(
        hits_since(&mock, mark).is_empty(),
        "all-present blobs short-circuit with zero fetches"
    );
    assert_eq!(
        summary.flags.staged_bytes,
        Some(0),
        "already-present blobs are not stage units at all (the plan-time \
         staged set excludes them from the work list; PLAN's staged_chunks \
         is where their presence is reported)"
    );
    mock.stop();
}

/// Case 2: `--stage-only --dry-run` creates no store and fetches nothing;
/// `--stage-only --print-plan` prints the PLAN staged keys, exits 0 and
/// creates no store either.
#[tokio::test]
async fn stage_only_dry_run_and_print_plan_create_no_store() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("stage_only_readonly");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);

    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    ctx.dry_run = true;
    let (summary, code) = run(ctx).await.expect("the dry stage-only run");
    assert_eq!(code, RunExit::Success);
    assert!(!store.exists(), "a dry run creates no store directory");
    assert!(mock.chunk_hits().is_empty(), "a dry run fetches nothing");
    assert_eq!(summary.flags.staged_bytes, Some(0));

    // Print-plan is a plan-half early return: the staged SUMMARY keys are
    // seeded there (like the trusted pair), so they report 0 — both keys
    // for a consuming run, `staged_bytes` only for a stage-only run.
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.print_plan = true;
    let (summary, code) = run(ctx).await.expect("the print-plan run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.flags.staged_hits, Some(0));
    assert_eq!(summary.flags.staged_bytes, Some(0));
    assert!(
        !store.exists(),
        "a print-plan run creates no store directory"
    );

    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    ctx.print_plan = true;
    let (summary, code) = run(ctx).await.expect("the stage-only print-plan run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        summary.flags.staged_hits, None,
        "a stage-only print-plan reports staged_bytes only"
    );
    assert_eq!(summary.flags.staged_bytes, Some(0));
    assert!(
        !store.exists(),
        "a print-plan run creates no store directory"
    );

    // Print-plan is binary-rendered (the PLAN line has no library seam).
    let game_arg = game.to_string_lossy().into_owned();
    let store_arg = store.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_binary(
        &[
            "--game-path",
            &game_arg,
            "--biz",
            "hk4e_global",
            "--jobs",
            "1",
            "--staging-dir",
            &store_arg,
            "--stage-only",
            "--print-plan",
            "--hyp-base",
            &mock.hyp_base,
            "--sophon-base",
            &mock.sophon_base,
        ],
        &[],
    )
    .await;
    assert_eq!(code, 0, "{stderr}");
    let plan_line = stdout
        .lines()
        .find(|line| line.starts_with("PLAN "))
        .expect("the PLAN line");
    assert_eq!(field(plan_line, "staged_chunks"), 0, "{plan_line}");
    assert_eq!(field(plan_line, "staged_bytes"), 0, "{plan_line}");
    assert!(!store.exists(), "print-plan creates no store directory");
    assert!(mock.chunk_hits().is_empty(), "print-plan fetches no chunk");
    mock.stop();
}

/// Case 3: a repair run consumes a pre-seeded store for the chunks stage
/// run 1 collected, and crosses the network only for the chunk nobody
/// staged (here beta's, fetched by the pre-stage pass and then consumed
/// staged). `staged_hits`/`staged_bytes` are exact and `download_bytes`
/// excludes every staged-supplied chunk — proven both against the
/// independently computed sum and against an unstaged control run.
#[tokio::test]
async fn repair_consumes_the_seeded_store_and_only_the_unstaged_chunk_crosses_the_wire() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("stage_consume");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);

    // Run 1: stage alpha only (scoped), leaving beta's chunk unstaged.
    let mut scope_ctx = staging_ctx(&game, &mock, &store, 1);
    scope_ctx.stage_only = true;
    scope_ctx.path_scope = scope(&["game/alpha.dat"], &[]);
    let (_, code) = run(scope_ctx).await.expect("the scoped stage run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        hit_set(&mock.chunk_hits()),
        id_set(&["s_alpha0", "s_alpha1"]),
        "run 1 staged alpha's two blobs only"
    );

    // Run 2: full repair with the seeded store.
    let mark = mock.chunk_hits().len();
    let (summary, code) = run(staging_ctx(&game, &mock, &store, 1))
        .await
        .expect("the consuming repair");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        hits_since(&mock, mark),
        vec!["s_beta0".to_string()],
        "the only wire fetch is the unstaged chunk (fetched by pre-stage, \
         then supplied staged to the unit)"
    );
    assert_eq!(
        summary.flags.staged_hits,
        Some(3),
        "all three chunks staged"
    );
    assert_eq!(
        summary.flags.staged_bytes,
        Some(comp_sum(&[
            &payload(b'A', 64),
            &payload(b'B', 64),
            &payload(b'C', 48)
        ])),
        "staged bytes are the three compressed frames actually read"
    );
    assert_eq!(
        summary.download.settled(),
        0,
        "the settled download figure counts unit-window downloads only: \
         every chunk this run needed came from the store"
    );
    assert_eq!(
        summary.download.live(),
        comp(&payload(b'C', 48)),
        "the live meter does charge the pre-stage fetch of the one \
         unstaged chunk (that is what the ceiling bounds)"
    );
    assert_eq!(
        read_game_file(&game, "game/alpha.dat").unwrap(),
        alpha_bytes()
    );
    assert_eq!(
        read_game_file(&game, "game/beta.dat").unwrap(),
        payload(b'C', 48)
    );

    // Control: the same damage, no store — every chunk crosses the wire and
    // download_bytes is the full three-frame sum.
    let control_root = temp_dir("stage_consume_control");
    let control_game = control_root.join("install");
    damage_alpha_beta(&control_game);
    let mark = mock.chunk_hits().len();
    let (control, code) = run(ctx_for(control_game.clone(), &mock, 1))
        .await
        .expect("the control repair");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        control.download.settled(),
        comp_sum(&[&payload(b'A', 64), &payload(b'B', 64), &payload(b'C', 48)]),
        "the unstaged control downloads all three frames"
    );
    assert_eq!(
        hit_set(&hits_since(&mock, mark)),
        id_set(&["s_alpha0", "s_alpha1", "s_beta0"])
    );
    assert_eq!(control.flags.staged_hits, None, "no store, no staged keys");
    mock.stop();
}

/// Case 4: a blob corrupted between runs is unlinked by the consume gate,
/// its chunk falls back to the network, and the blob is *not* repopulated
/// by that run — pre-stage computed its work from the plan-time staged set
/// (which still named the corrupt blob), and consume fallback never
/// publishes. A later `--stage-only` re-stages it.
#[tokio::test]
async fn a_corrupt_staged_blob_is_unlinked_refetched_and_restaged_by_a_later_stage_only() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("stage_corrupt_blob");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);

    let mut stage = staging_ctx(&game, &mock, &store, 1);
    stage.stage_only = true;
    let (_, code) = run(stage).await.expect("the seeding stage run");
    assert_eq!(code, RunExit::Success);

    // Corrupt beta-alpha's B blob in place: a well-formed frame of the
    // right decoded length but the wrong bytes, so only the MD5 gate sees it.
    let blob_b = blob_path(&store, &payload(b'B', 64));
    std::fs::write(&blob_b, zstd_bytes(&payload(0xEE, 64))).expect("the corrupt blob lands");

    let mark = mock.chunk_hits().len();
    let (result, logs) = logs_of(run(staging_ctx(&game, &mock, &store, 1))).await;
    let (summary, code) = result.expect("the repair over the corrupt blob");
    assert_eq!(code, RunExit::Success);
    assert!(
        logs.contains("staged blob failed gate -> network"),
        "the consume gate names its fallback: {logs}"
    );
    assert_eq!(
        hits_since(&mock, mark),
        vec!["s_alpha1".to_string()],
        "only the corrupt chunk is refetched from the network"
    );
    assert_eq!(
        summary.flags.staged_hits,
        Some(2),
        "A and C are gate-passed staged hits; the corrupt fallback counts in neither"
    );
    assert_eq!(
        summary.flags.staged_bytes,
        Some(comp_sum(&[&payload(b'A', 64), &payload(b'C', 48)]))
    );
    assert_eq!(
        read_game_file(&game, "game/alpha.dat").unwrap(),
        alpha_bytes()
    );
    assert!(
        !blob_b.exists(),
        "the consume gate unlinked the corrupt blob and nothing repopulated it"
    );
    assert!(blob_path(&store, &payload(b'A', 64)).exists());
    assert!(blob_path(&store, &payload(b'C', 48)).exists());

    // A later stage-only run re-stages exactly the missing blob. The
    // repair bumped config.ini to the live version, and a current install
    // stages nothing (its reuse map is rebuilt from the latest manifests),
    // so the local version is pointed back at an unserved tag — the shape
    // of "stage for a future repair" this case is about.
    write_config(&game, "1.0.0-long-gone");
    let mark = mock.chunk_hits().len();
    let mut restage = staging_ctx(&game, &mock, &store, 1);
    restage.stage_only = true;
    let (_, code) = run(restage).await.expect("the re-stage run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(hits_since(&mock, mark), vec!["s_alpha1".to_string()]);
    assert_eq!(
        std::fs::read(&blob_b).expect("the blob is back"),
        zstd_bytes(&payload(b'B', 64)),
        "re-staged with the served frame"
    );
    mock.stop();
}

/// Case 5 (population half): a repair run against an empty store pre-stages
/// the filtered plan's missing blobs, so a second repair over fresh damage
/// fetches nothing and consumes staged bytes for every chunk.
#[tokio::test]
async fn prestage_populates_the_store_so_the_next_repair_fetches_nothing() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("prestage_populates");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);

    let (summary, code) = run(staging_ctx(&game, &mock, &store, 1))
        .await
        .expect("the populating repair");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        summary.flags.staged_hits,
        Some(3),
        "the pre-stage pass populated, the unit window consumed all three"
    );
    assert_eq!(mock.chunk_hits().len(), 3, "one pre-stage fetch per blob");
    for plain in [&payload(b'A', 64), &payload(b'B', 64), &payload(b'C', 48)] {
        assert!(blob_path(&store, plain).exists(), "pre-staged: {plain:?}");
    }

    damage_alpha_beta(&game);
    // Beta was repaired on run 1 and is intact, so it would be skipped
    // without consuming anything; remove it so run 2 must supply all
    // three chunks again.
    std::fs::remove_file(game.join("game/beta.dat")).expect("beta removed");
    let mark = mock.chunk_hits().len();
    let (summary, code) = run(staging_ctx(&game, &mock, &store, 1))
        .await
        .expect("the second repair");
    assert_eq!(code, RunExit::Success);
    assert!(
        hits_since(&mock, mark).is_empty(),
        "the populated store supplies every chunk"
    );
    assert_eq!(summary.flags.staged_hits, Some(3));
    assert_eq!(
        read_game_file(&game, "game/alpha.dat").unwrap(),
        alpha_bytes()
    );
    mock.stop();
}

/// Case 5 (failure half): a blob whose origin 500s through the whole
/// pre-stage fetch (the fetch crate's five attempts, pinned by journal
/// count) still repairs through the unit window's fresh network fetch —
/// best-effort, exit 0, the failure surfaced by the "prestage failed" log
/// line (the `staging_populate_failures` diagnostics counter is
/// process-internal and has no SUMMARY spelling, so the log line is the
/// assertable surface).
#[tokio::test]
async fn a_prestage_failure_falls_back_to_the_network_and_still_exits_zero() {
    let mock = MockServer::start(
        build_fixture_spec(&alpha_beta_spec()),
        MockOpts {
            // Exactly the fetch crate's attempt cap: pre-stage spends all
            // five on 500s; the unit window's fresh fetch is request six
            // and succeeds first try.
            fail_first_chunks_by_id: vec![("s_alpha1".to_string(), 5)],
            ..Default::default()
        },
    )
    .await;
    let root = temp_dir("prestage_failure");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);

    let (result, logs) = logs_of(run(staging_ctx(&game, &mock, &store, 1))).await;
    let (summary, code) = result.expect("the repair survives its pre-stage failure");
    assert_eq!(code, RunExit::Success);
    let hits = mock.chunk_hits();
    assert_eq!(
        hit_count(&hits, "s_alpha1"),
        6,
        "five failed pre-stage attempts plus one successful unit fetch: {hits:?}"
    );
    assert_eq!(hit_count(&hits, "s_alpha0"), 1, "pre-staged once: {hits:?}");
    assert_eq!(hit_count(&hits, "s_beta0"), 1, "pre-staged once: {hits:?}");
    assert!(
        logs.contains("prestage failed; the unit window falls back to the network"),
        "the populate failure is logged best-effort: {logs}"
    );
    assert_eq!(
        summary.flags.staged_hits,
        Some(2),
        "A and C consumed staged"
    );
    assert_eq!(
        read_game_file(&game, "game/alpha.dat").unwrap(),
        alpha_bytes()
    );
    assert!(
        !blob_path(&store, &payload(b'B', 64)).exists(),
        "the unit window's network fetch does not populate the store"
    );
    assert!(blob_path(&store, &payload(b'A', 64)).exists());
    mock.stop();
}

/// Case 6 (stage-only half): a `--max-download-bytes` below the distinct
/// missing sum refuses at pre-flight with exit 5 — nothing fetched, and
/// the store is never created (the refusal is plan-half).
#[tokio::test]
async fn stage_only_beyond_the_download_ceiling_refuses_at_preflight_without_fetching() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("stage_ceiling_refusal");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);

    let total = comp_sum(&[&payload(b'A', 64), &payload(b'B', 64), &payload(b'C', 48)]);
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    ctx.limits.download_bytes = Some(total - 1);
    let (summary, code) = run(ctx).await.expect("the ceiling refusal is an outcome");
    assert_eq!(code, RunExit::Limit, "pre-flight ceiling exit 5");
    assert!(summary.flags.limited);
    assert_eq!(
        summary.flags.staged_bytes,
        Some(0),
        "a plan-half ceiling refusal still reports the seeded staged key"
    );
    assert_eq!(summary.flags.staged_hits, None);
    assert!(
        mock.chunk_hits().is_empty(),
        "pre-flight spends no chunk fetch"
    );
    assert!(!store.exists(), "a plan-half refusal creates no store");
    mock.stop();
}

/// Case 6 (repair half): with every needed blob already staged, the
/// staged-excluded estimate is zero, so a `--max-download-bytes 0` repair
/// passes pre-flight and consumes staged bytes only.
#[tokio::test]
async fn all_staged_repair_passes_a_zero_download_ceiling_preflight() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("stage_ceiling_zero");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);

    let mut stage = staging_ctx(&game, &mock, &store, 1);
    stage.stage_only = true;
    let (_, code) = run(stage).await.expect("the seeding stage run");
    assert_eq!(code, RunExit::Success);

    let mark = mock.chunk_hits().len();
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.limits.download_bytes = Some(0);
    let (summary, code) = run(ctx).await.expect("the zero-ceiling repair");
    assert_eq!(code, RunExit::Success, "the estimate excludes staged bytes");
    assert!(hits_since(&mock, mark).is_empty());
    assert_eq!(summary.flags.staged_hits, Some(3));
    assert_eq!(summary.download.settled(), 0, "nothing crossed the wire");
    assert_eq!(
        read_game_file(&game, "game/alpha.dat").unwrap(),
        alpha_bytes()
    );
    mock.stop();
}

/// Case 7: staging-path refusals exit 1 (usage) naming `--staging-dir`,
/// before any network spend — overlap in either direction or equality,
/// a foreign directory, and a format-2 marker (whose bytes stay
/// untouched). The stage-only-without-a-store refusal is the execute
/// branch's usage error for a hand-built context (the CLI spelling is
/// pinned in case 19).
#[tokio::test]
async fn staging_refusals_name_the_flag_and_spend_no_network() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;

    let expect_usage = |err: girpr::RunFailure| -> String { format!("{err:#}") };

    // staging == game-path, staging inside game, game inside staging.
    for (tag, pick) in [
        ("equal", 0usize),
        ("inside_game", 1),
        ("game_inside_staging", 2),
    ] {
        let root = temp_dir(&format!("stage_refuse_{tag}"));
        let game = root.join("install");
        damage_alpha_beta(&game);
        let store = match pick {
            0 => game.clone(),
            1 => game.join("store"),
            _ => root.to_path_buf(),
        };
        let targets_before = mock.request_targets().len();
        let mut ctx = staging_ctx(&game, &mock, &store, 1);
        ctx.stage_only = true;
        let err = run(ctx).await.expect_err("the overlap refuses");
        assert_eq!(err.exit_code, RunExit::Usage, "{tag}");
        let text = expect_usage(err);
        assert!(text.contains("--staging-dir"), "{tag}: {text}");
        assert!(text.contains("overlaps"), "{tag}: {text}");
        assert_eq!(
            mock.request_targets().len(),
            targets_before,
            "{tag}: the refusal precedes every network spend"
        );
    }

    // Foreign non-empty directory (no marker).
    let root = temp_dir("stage_refuse_foreign");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);
    std::fs::create_dir_all(&store).expect("the foreign dir");
    std::fs::write(store.join("hello.txt"), b"hello").expect("the foreign file");
    let targets_before = mock.request_targets().len();
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    let err = run(ctx).await.expect_err("the foreign dir refuses");
    assert_eq!(err.exit_code, RunExit::Usage);
    let text = expect_usage(err);
    assert!(text.contains("--staging-dir"), "{text}");
    assert!(text.contains("foreign"), "{text}");
    assert_eq!(mock.request_targets().len(), targets_before);
    assert_eq!(
        std::fs::read(store.join("hello.txt")).expect("the foreign file"),
        b"hello",
        "a refused foreign directory is untouched"
    );

    // Marker format 2: refused, marker bytes untouched.
    let root = temp_dir("stage_refuse_marker");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);
    std::fs::create_dir_all(&store).expect("the store dir");
    std::fs::write(store.join("girpr-staging.json"), b"{\"format\":2}\n")
        .expect("the format-2 marker");
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    let err = run(ctx).await.expect_err("a format-2 marker refuses");
    assert_eq!(err.exit_code, RunExit::Usage);
    let text = expect_usage(err);
    assert!(text.contains("--staging-dir"), "{text}");
    assert_eq!(
        std::fs::read(store.join("girpr-staging.json")).expect("the marker"),
        b"{\"format\":2}\n",
        "the foreign marker is byte-for-byte untouched"
    );

    // Stage-only without a staging dir (hand-built context; the CLI
    // spelling of the same refusal is case 19).
    let root = temp_dir("stage_refuse_nostore");
    let game = root.join("install");
    damage_alpha_beta(&game);
    let mut ctx = ctx_for(game.clone(), &mock, 1);
    ctx.stage_only = true;
    let err = run(ctx).await.expect_err("stage-only needs its store flag");
    assert_eq!(err.exit_code, RunExit::Usage);
    let text = expect_usage(err);
    assert!(
        text.contains("--stage-only requires --staging-dir"),
        "{text}"
    );
    assert!(mock.chunk_hits().is_empty(), "no refusal fetched a chunk");
    mock.stop();
}

/// Case 7 (lock half): a held store lock is the write class (exit 3), not
/// usage, and spends no chunk fetch. The lock is held in-process on the
/// canonical store root, exactly as a concurrent girpr process would.
#[tokio::test]
async fn a_held_store_lock_is_a_write_class_refusal() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("stage_held_lock");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);
    std::fs::create_dir_all(&store).expect("the store dir");
    let canonical = store.canonicalize().expect("the store canonicalizes");
    let _held =
        girpr_lock::Lock::acquire_canonical(&canonical).expect("the test holds the store lock");

    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    let err = run(ctx).await.expect_err("the held lock refuses");
    assert_eq!(err.exit_code, RunExit::Write, "held lock: exit 3, never 1");
    let text = format!("{err:#}");
    assert!(text.contains("staging lock"), "{text}");
    assert!(text.contains("girpr.lock"), "{text}");
    assert!(mock.chunk_hits().is_empty());
    drop(_held);
    mock.stop();
}

/// Case 8: `--check-only --staging-dir` over a nonexistent store creates
/// nothing, still verifies (here: damage, exit 4), and reports the staged
/// keys at zero.
#[tokio::test]
async fn check_only_with_an_absent_store_creates_nothing_and_reports_zero_staged_keys() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("stage_check_absent");
    let game = root.join("install");
    let store = root.join("never-created-store");
    damage_alpha_beta(&game);

    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.check_only = true;
    let (summary, code) = run(ctx).await.expect("the check-only run");
    assert_eq!(code, RunExit::CheckFailed, "the damage is still reported");
    assert!(!store.exists(), "a read-only run creates no store");
    assert_eq!(summary.flags.staged_hits, Some(0));
    assert_eq!(summary.flags.staged_bytes, Some(0));
    assert_eq!(mock.chunk_hits().len(), 0, "verification fetches no chunk");
    mock.stop();
}

/// Case 9: a purge-after repair never deletes the (outside) store — its
/// tree listing and blob bytes are intact after the purge took the
/// orphan. (The in-game store is refused in case 7, which is the actual
/// protection; this pins that an outside store is simply never a purge
/// candidate.)
#[tokio::test]
async fn purge_after_repair_never_deletes_the_outside_store() {
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("stage_purge_safety");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);

    let mut stage = staging_ctx(&game, &mock, &store, 1);
    stage.stage_only = true;
    let (_, code) = run(stage).await.expect("the seeding stage run");
    assert_eq!(code, RunExit::Success);
    let listing_before = tree_listing(&store);
    let blobs_before = tree_map(&store);

    write_game_file(&game, "stray/orphan.dat", &payload(0x5A, 100));
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.purge_after = true;
    let (_, code) = run(ctx).await.expect("the purge-after repair");
    assert_eq!(code, RunExit::Success);
    assert!(
        read_game_file(&game, "stray/orphan.dat").is_none(),
        "the orphan was purged"
    );
    assert_eq!(
        tree_listing(&store),
        listing_before,
        "the store's tree listing is intact"
    );
    // Blob bytes (everything but the rewritten lock body) are unchanged.
    for (rel, bytes) in &blobs_before {
        if rel == "girpr.lock" {
            continue;
        }
        assert_eq!(
            std::fs::read(store.join(rel)).expect("the entry reads back"),
            *bytes,
            "{rel} intact"
        );
    }
    mock.stop();
}

// ---------------------------------------------------------------------------
// Update cases 10-15
// ---------------------------------------------------------------------------

/// The two-version update fixture: `unchanged.dat` is byte-identical
/// across the manifests, `changed.dat` differs in its second chunk (the
/// first chunk's identity survives for local reuse), and `oldonly.dat`
/// exists only in the old manifest.
fn update_spec() -> FixtureSpec {
    FixtureSpec::new(vec![
        FileSpec::new(
            "game/unchanged.dat",
            vec![
                ChunkSpec::new("upd_u0", payload(b'U', 64), 0),
                ChunkSpec::new("upd_u1", payload(b'u', 64), 64),
            ],
        ),
        FileSpec::new(
            "game/changed.dat",
            vec![
                ChunkSpec::new("upd_c0", payload(b'C', 64), 0),
                ChunkSpec::new("upd_c1", payload(b'N', 64), 64),
            ],
        ),
    ])
    .with_old(vec![
        FileSpec::new(
            "game/unchanged.dat",
            vec![
                ChunkSpec::new("old_u0", payload(b'U', 64), 0),
                ChunkSpec::new("old_u1", payload(b'u', 64), 64),
            ],
        ),
        FileSpec::new(
            "game/changed.dat",
            vec![
                ChunkSpec::new("old_c0", payload(b'C', 64), 0),
                ChunkSpec::new("old_c1", payload(b'O', 64), 64),
            ],
        ),
        FileSpec::new(
            "game/oldonly.dat",
            vec![ChunkSpec::new("old_x0", payload(b'X', 32), 0)],
        ),
    ])
}

/// The correct new-side bytes of the two update files.
fn unchanged_bytes() -> Vec<u8> {
    let mut bytes = payload(b'U', 64);
    bytes.extend(payload(b'u', 64));
    bytes
}
fn changed_bytes() -> Vec<u8> {
    let mut bytes = payload(b'C', 64);
    bytes.extend(payload(b'N', 64));
    bytes
}

/// Lay out the canonical update tree: local version is the old tag,
/// `unchanged.dat` is corrupt on disk (right size, wrong bytes),
/// `changed.dat` still holds its old second chunk, `oldonly.dat` present.
fn write_update_tree(game: &Path) {
    write_config(game, LOCAL_TAG);
    write_game_file(game, "game/unchanged.dat", &payload(0xFF, 128));
    let mut changed_old = payload(b'C', 64);
    changed_old.extend(payload(b'O', 64));
    write_game_file(game, "game/changed.dat", &changed_old);
    write_game_file(game, "game/oldonly.dat", &payload(b'X', 32));
}

/// Case 10: a corrupt-but-unchanged file passes `--update` unread (exit 0,
/// config bumped, `trusted=1 trusted_bytes=<size>`, zero hits for it) —
/// the documented trust risk; the same tree under `--check-only` reports
/// damage (exit 4) and under plain repair is actually repaired.
#[tokio::test]
async fn update_trusts_an_unchanged_but_corrupt_file_and_bumps_config() {
    let mock = MockServer::start(build_fixture_spec(&update_spec()), MockOpts::default()).await;

    // The update run itself.
    let root = temp_dir("update_trusted");
    let game = root.join("install");
    write_update_tree(&game);
    let mut ctx = ctx_for(game.clone(), &mock, 1);
    ctx.update_trusted = true;
    let (summary, code) = run(ctx).await.expect("the update run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.flags.trusted, Some(1));
    assert_eq!(
        summary.flags.trusted_bytes,
        Some(128),
        "the unchanged file's planned size"
    );
    assert_eq!(
        mock.chunk_hits(),
        vec!["upd_c1".to_string()],
        "only the changed file's new chunk crosses the wire; the trusted \
         file's chunks are never fetched"
    );
    assert_eq!(
        read_game_file(&game, "game/unchanged.dat").unwrap(),
        payload(0xFF, 128),
        "trusted means unread: the corrupt bytes stand, silently"
    );
    assert_eq!(
        read_game_file(&game, "game/changed.dat").unwrap(),
        changed_bytes()
    );
    assert!(
        read_config(&game).contains(&format!("game_version={LATEST_TAG}")),
        "the update bumps config over the trusted file: {}",
        read_config(&game)
    );

    // The same tree under --check-only still catches it.
    let root = temp_dir("update_trusted_check");
    let game = root.join("install");
    write_update_tree(&game);
    let mark = mock.chunk_hits().len();
    let mut ctx = ctx_for(game.clone(), &mock, 1);
    ctx.check_only = true;
    let (summary, code) = run(ctx).await.expect("the check-only run");
    assert_eq!(code, RunExit::CheckFailed);
    let (_, _, failed, _, _) = load_counters(&summary);
    assert_eq!(
        failed, 2,
        "both files are damage against the latest manifests: the corrupt \
         unchanged file, and changed.dat still holding its old chunk"
    );
    assert_eq!(hits_since(&mock, mark).len(), 0);

    // The same tree under plain repair is actually fixed.
    let root = temp_dir("update_trusted_plain");
    let game = root.join("install");
    write_update_tree(&game);
    let mark = mock.chunk_hits().len();
    let (_, code) = run(ctx_for(game.clone(), &mock, 1))
        .await
        .expect("the plain repair");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        hit_set(&hits_since(&mock, mark)),
        id_set(&["upd_u0", "upd_u1", "upd_c1"]),
        "the corrupt file's chunks are fetched (reuse attempts fail their \
         gate on the corrupt bytes); the changed file's surviving first \
         chunk is reused locally"
    );
    assert_eq!(
        read_game_file(&game, "game/unchanged.dat").unwrap(),
        unchanged_bytes()
    );
    mock.stop();
}

/// Case 11: changed files go through the normal writers verbatim —
/// inplace and temp, one case each — and a trusted file under
/// `--repair-mode discard` is filtered before the writer, so discard
/// never deletes it.
#[tokio::test]
async fn changed_files_repair_inplace_and_temp_and_trusted_survives_discard() {
    let mock = MockServer::start(build_fixture_spec(&update_spec()), MockOpts::default()).await;

    for (tag, mode, want_inplace) in [
        ("inplace", RepairMode::Inplace, true),
        ("temp", RepairMode::Temp, false),
    ] {
        let root = temp_dir(&format!("update_mode_{tag}"));
        let game = root.join("install");
        write_update_tree(&game);
        let mut ctx = ctx_for(game.clone(), &mock, 1);
        ctx.update_trusted = true;
        ctx.repair_mode = mode;
        ctx.repair_mode_explicit = true;
        let (summary, code) = run(ctx).await.expect("the mode update run");
        assert_eq!(code, RunExit::Success, "{tag}");
        assert_eq!(summary.flags.trusted, Some(1), "{tag}");
        assert_eq!(
            read_game_file(&game, "game/changed.dat").unwrap(),
            changed_bytes(),
            "{tag}: the changed file is rewritten by the normal writer"
        );
        assert_eq!(
            read_game_file(&game, "game/unchanged.dat").unwrap(),
            payload(0xFF, 128),
            "{tag}: the trusted file is untouched"
        );
        if want_inplace {
            assert_eq!(summary.flags.files_inplace, Some(1), "{tag}");
            assert_eq!(summary.flags.files_temp, Some(0), "{tag}");
            assert!(
                !game.join("game/changed.dat_tmp").exists(),
                "{tag}: no temp artefact"
            );
        } else {
            assert_eq!(summary.flags.files_temp, Some(1), "{tag}");
            assert_eq!(summary.flags.files_inplace, Some(0), "{tag}");
        }
    }

    // Discard mode: the trusted file must not be deleted by the writer
    // that discards its target before rewriting.
    let root = temp_dir("update_mode_discard");
    let game = root.join("install");
    write_update_tree(&game);
    let mut ctx = ctx_for(game.clone(), &mock, 1);
    ctx.update_trusted = true;
    ctx.repair_mode = RepairMode::Discard;
    ctx.repair_mode_explicit = true;
    let (summary, code) = run(ctx).await.expect("the discard update run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.flags.trusted, Some(1));
    assert_eq!(
        read_game_file(&game, "game/unchanged.dat").unwrap(),
        payload(0xFF, 128),
        "discard never sees the trusted file: it stands, corrupt and all"
    );
    assert_eq!(
        read_game_file(&game, "game/changed.dat").unwrap(),
        changed_bytes(),
        "the changed file is rebuilt by discard"
    );
    mock.stop();
}

/// Case 12: with no old manifest served (`-202` for the local tag),
/// `--update` degrades to plain repair — `trusted=0`,
/// `local_manifest=unavailable`, full repair, exit 0.
#[tokio::test]
async fn update_without_an_old_manifest_degrades_to_full_repair() {
    // The update spec minus its old side: the mock answers -202 for LOCAL_TAG.
    let mut spec = update_spec();
    spec.old = None;
    let mock = MockServer::start(build_fixture_spec(&spec), MockOpts::default()).await;
    let root = temp_dir("update_degraded");
    let game = root.join("install");
    write_update_tree(&game);

    let mut ctx = ctx_for(game.clone(), &mock, 1);
    ctx.update_trusted = true;
    let (result, logs) = logs_of(run(ctx)).await;
    let (summary, code) = result.expect("the degraded update run");
    assert_eq!(
        code,
        RunExit::Success,
        "degradation is plain repair, exit 0"
    );
    assert_eq!(summary.flags.trusted, Some(0));
    assert_eq!(summary.flags.trusted_bytes, Some(0));
    assert_eq!(
        summary.flags.local_manifest,
        Some("unavailable"),
        "the -202 local lookup is reported on the data plane"
    );
    assert!(
        logs.contains("degrading to repair planning"),
        "the degradation is warned once: {logs}"
    );
    assert_eq!(
        hit_set(&mock.chunk_hits()),
        id_set(&["upd_u0", "upd_u1", "upd_c1"]),
        "no reuse map, so no chunk is reused from the old manifest — but \
         the inplace writer still keeps changed.dat's first chunk, which \
         is already correct where it lies on disk"
    );
    assert_eq!(
        read_game_file(&game, "game/unchanged.dat").unwrap(),
        unchanged_bytes(),
        "full repair really fixes the file the trusted run would have skipped"
    );
    assert_eq!(
        read_game_file(&game, "game/changed.dat").unwrap(),
        changed_bytes()
    );
    mock.stop();
}

/// Case 13: `--scan --update` scans only the changed files — `scan_bytes`
/// is exactly the changed file's on-disk volume (128), never the trusted
/// file's — and the scanned estimate prices only the download the scan
/// proves necessary (the changed file's new second chunk).
#[tokio::test]
async fn scan_with_update_reads_only_the_changed_files() {
    let mock = MockServer::start(build_fixture_spec(&update_spec()), MockOpts::default()).await;
    let root = temp_dir("update_scan");
    let game = root.join("install");
    write_update_tree(&game);
    let game_arg = game.to_string_lossy().into_owned();

    let (code, stdout, stderr) = run_binary(
        &[
            "--game-path",
            &game_arg,
            "--biz",
            "hk4e_global",
            "--jobs",
            "1",
            "--scan",
            "--update",
            "--print-plan",
            "--hyp-base",
            &mock.hyp_base,
            "--sophon-base",
            &mock.sophon_base,
        ],
        &[],
    )
    .await;
    assert_eq!(code, 0, "{stderr}");
    let plan_line = stdout
        .lines()
        .find(|line| line.starts_with("PLAN "))
        .expect("the PLAN line");
    assert_eq!(
        field(plan_line, "scan_bytes"),
        128,
        "only the changed file (128 bytes on disk) was read by the scan: {plan_line}"
    );
    assert_eq!(
        field(plan_line, "est_download_bytes"),
        comp(&payload(b'N', 64)),
        "the scan-exact estimate is the one proven-missing chunk: {plan_line}"
    );
    let summary_line = stdout
        .lines()
        .find(|line| line.starts_with("SUMMARY "))
        .expect("the SUMMARY line");
    assert_eq!(field(summary_line, "trusted"), 1, "{summary_line}");
    assert_eq!(field(summary_line, "trusted_bytes"), 128, "{summary_line}");
    mock.stop();
}

/// Case 14: deletes differ by operation. The patch manifest carries three
/// `delete_tags` entries — the local tag (first), another tag, and the
/// local tag again (duplicate).
///
/// - `--update` honours only the *first* local-tag entry, plus the
///   old-only path from the old manifest: `from-local` and `oldonly.dat`
///   are swept; `from-other` and `from-local-second` survive.
/// - Plain repair unions every tag: all three patch deletes are swept,
///   and the old-only path (in no delete list) survives the sweep.
#[tokio::test]
async fn update_deletes_are_keyed_by_the_local_tag_repair_unions_them_all() {
    let mock = MockServer::start(
        build_fixture_spec(&update_spec()),
        MockOpts {
            patch_deletes_by_tag: vec![
                (
                    LOCAL_TAG.to_string(),
                    vec!["stale/from-local.dat".to_string()],
                ),
                (
                    "0.0.0-other".to_string(),
                    vec!["stale/from-other.dat".to_string()],
                ),
                (
                    LOCAL_TAG.to_string(),
                    vec!["stale/from-local-second.dat".to_string()],
                ),
            ],
            ..Default::default()
        },
    )
    .await;

    let write_tree = |game: &Path| {
        write_config(game, LOCAL_TAG);
        write_game_file(game, "game/unchanged.dat", &unchanged_bytes());
        let mut changed_old = payload(b'C', 64);
        changed_old.extend(payload(b'O', 64));
        write_game_file(game, "game/changed.dat", &changed_old);
        write_game_file(game, "game/oldonly.dat", &payload(b'X', 32));
        write_game_file(game, "stale/from-local.dat", &payload(0x11, 10));
        write_game_file(game, "stale/from-other.dat", &payload(0x22, 10));
        write_game_file(game, "stale/from-local-second.dat", &payload(0x33, 10));
    };

    // --update: first local entry + old-only, nothing else.
    let root = temp_dir("update_deletes_update");
    let game = root.join("install");
    write_tree(&game);
    let mut ctx = ctx_for(game.clone(), &mock, 1);
    ctx.update_trusted = true;
    let (_, code) = run(ctx).await.expect("the update run");
    assert_eq!(code, RunExit::Success);
    assert!(
        read_game_file(&game, "stale/from-local.dat").is_none(),
        "the first local-tag delete entry is honoured"
    );
    assert!(
        read_game_file(&game, "stale/from-other.dat").is_some(),
        "another tag's delete entry is ignored by update"
    );
    assert!(
        read_game_file(&game, "stale/from-local-second.dat").is_some(),
        "a duplicate local-tag entry is not honoured (first match wins)"
    );
    assert!(
        read_game_file(&game, "game/oldonly.dat").is_none(),
        "the old-only path is swept by update"
    );

    // Plain repair: union-all-tags, but no old-only input.
    let root = temp_dir("update_deletes_repair");
    let game = root.join("install");
    write_tree(&game);
    let (_, code) = run(ctx_for(game.clone(), &mock, 1))
        .await
        .expect("the repair run");
    assert_eq!(code, RunExit::Success);
    assert!(read_game_file(&game, "stale/from-local.dat").is_none());
    assert!(
        read_game_file(&game, "stale/from-other.dat").is_none(),
        "repair's union-all honours the other tag's entry"
    );
    assert!(
        read_game_file(&game, "stale/from-local-second.dat").is_none(),
        "repair's union-all honours the duplicate entry too"
    );
    assert!(
        read_game_file(&game, "game/oldonly.dat").is_some(),
        "the old-only path survives a repair sweep (no delete entry names it)"
    );
    mock.stop();
}

/// Case 15 (in-process half): `--update --print-plan` exits 0 carrying the
/// trusted SUMMARY keys and fetches no chunk; config is not bumped by a
/// print-plan. (The `--update --check-only` clap refusal is case 19 in
/// `cli_contract.rs`; the recorded-fingerprint-both-bits refusal is the
/// `identity.rs` unit test from step 3.)
#[tokio::test]
async fn update_print_plan_reports_the_trusted_keys() {
    let mock = MockServer::start(build_fixture_spec(&update_spec()), MockOpts::default()).await;
    let root = temp_dir("update_print_plan");
    let game = root.join("install");
    write_update_tree(&game);

    let mut ctx = ctx_for(game.clone(), &mock, 1);
    ctx.update_trusted = true;
    ctx.print_plan = true;
    let (summary, code) = run(ctx).await.expect("the update print-plan");
    assert_eq!(code, RunExit::Success);
    assert_eq!(summary.flags.trusted, Some(1));
    assert_eq!(summary.flags.trusted_bytes, Some(128));
    assert!(mock.chunk_hits().is_empty(), "print-plan fetches no chunk");
    assert!(
        read_config(&game).contains(&format!("game_version={LOCAL_TAG}")),
        "print-plan bumps nothing"
    );
    mock.stop();
}

// ---------------------------------------------------------------------------
// Predownload cases 20-22
// ---------------------------------------------------------------------------

/// The two-package fixture: distinct `main` and `pre_download` packages,
/// builds and chunk prefixes. The predownload package serves a local build
/// (only under itself) whose alpha first chunk and beta chunk carry the
/// pre build's payloads — so target-package reuse shrinks the stage set
/// by exactly those two identities.
fn predownload_spec() -> FixtureSpec {
    FixtureSpec::new(vec![
        FileSpec::new(
            "game/alpha.dat",
            vec![
                ChunkSpec::new("main_a0", payload(b'M', 64), 0),
                ChunkSpec::new("main_a1", payload(b'm', 64), 64),
            ],
        ),
        FileSpec::new(
            "game/beta.dat",
            vec![ChunkSpec::new("main_b0", payload(b'S', 48), 0)],
        ),
    ])
    .with_pre_download(vec![
        FileSpec::new(
            "game/alpha.dat",
            vec![
                ChunkSpec::new("pre_a0", payload(b'P', 64), 0),
                ChunkSpec::new("pre_a1", payload(b'Q', 64), 64),
            ],
        ),
        FileSpec::new(
            "game/beta.dat",
            vec![ChunkSpec::new("pre_b0", payload(b'R', 48), 0)],
        ),
    ])
    .with_pre_download_local(vec![
        FileSpec::new(
            "game/alpha.dat",
            vec![
                ChunkSpec::new("prel_a0", payload(b'P', 64), 0),
                ChunkSpec::new("prel_a1", payload(b'Z', 64), 64),
            ],
        ),
        FileSpec::new(
            "game/beta.dat",
            vec![ChunkSpec::new("prel_b0", payload(b'R', 48), 0)],
        ),
    ])
}

/// Case 20: `--predownload` with `pre_download: null` is exit 2 (server
/// state), naming the null package — zero chunk hits, zero store creation,
/// and no `getBuild` ever issued under the predownload branch.
#[tokio::test]
async fn predownload_with_a_null_package_exits_metadata_without_touching_the_store() {
    // The alpha/beta fixture scripts no pre-download package.
    let mock = MockServer::start(build_fixture_spec(&alpha_beta_spec()), MockOpts::default()).await;
    let root = temp_dir("predownload_null");
    let game = root.join("install");
    let store = root.join("store");
    damage_alpha_beta(&game);
    write_config(&game, LOCAL_TAG);

    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    ctx.stage_target = StageTarget::Predownload;
    let err = run(ctx)
        .await
        .expect_err("a null pre_download package refuses");
    assert_eq!(err.exit_code, RunExit::Metadata, "exit 2, not usage");
    let text = format!("{err:#}");
    assert!(text.contains("pre_download is null"), "{text}");
    assert!(mock.chunk_hits().is_empty(), "zero chunk hits");
    assert!(!store.exists(), "zero store creation");
    assert!(
        mock.request_targets()
            .iter()
            .all(|target| !target.contains("branch=predownload")),
        "no getBuild was attempted past getGameBranches for the null package: {:?}",
        mock.request_targets()
    );
    mock.stop();
}

/// Case 21: behind-live staging targets the predownload build exactly.
/// Local (9.9.8) < main (9.9.9) < pre (9.9.10): staging fetches only the
/// pre build's missing blobs — target-package local reuse (served only
/// under `getBuild(pre_download, tag=local)`) shrinks the set to the one
/// chunk no local manifest carries — every hit lands under the pre
/// `url_prefix`, no main-unique blob is touched, and the warning names
/// all three tags. At-live (`local == main.tag`) there is no warning.
#[tokio::test]
async fn predownload_behind_live_stages_only_the_target_package_missing_blobs() {
    let mock =
        MockServer::start(build_fixture_spec(&predownload_spec()), MockOpts::default()).await;

    // Behind live.
    let root = temp_dir("predownload_behind");
    let game = root.join("install");
    let store = root.join("store");
    write_config(&game, LOCAL_TAG);
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    ctx.stage_target = StageTarget::Predownload;
    let (result, logs) = logs_of(run(ctx)).await;
    let (_, code) = result.expect("the behind-live stage run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        mock.chunk_hits(),
        vec!["pre_a1".to_string()],
        "only the pre chunk no predownload-local manifest carries is staged"
    );
    let targets = mock.request_targets();
    assert!(
        targets
            .iter()
            .filter(|target| target.contains("/chunks/"))
            .all(|target| target.contains("/chunks/pre_build/")),
        "every chunk hit is under the predownload url_prefix: {targets:?}"
    );
    assert!(
        logs.contains(&format!(
            "--predownload: local version {LOCAL_TAG} is behind live {LATEST_TAG}; \
             staging {PRE_DOWNLOAD_TAG} directly"
        )),
        "the behind-live warning names all three tags: {logs}"
    );
    assert!(blob_path(&store, &payload(b'Q', 64)).exists());

    // At live: the same stage set, no behind-live warning.
    let root = temp_dir("predownload_at_live");
    let game = root.join("install");
    let store = root.join("store");
    write_config(&game, LATEST_TAG);
    let mark = mock.chunk_hits().len();
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    ctx.stage_target = StageTarget::Predownload;
    let (result, logs) = logs_of(run(ctx)).await;
    let (_, code) = result.expect("the at-live stage run");
    assert_eq!(code, RunExit::Success);
    assert!(
        !logs.contains("is behind live"),
        "at-live carries no behind-live warning: {logs}"
    );
    assert_eq!(hits_since(&mock, mark), vec!["pre_a1".to_string()]);
    mock.stop();
}

/// Case 22: the default stage target is `main` — on the same two-package
/// mock a plain `--stage-only` stages the main build's blobs only (every
/// hit under main's prefix), and a repair run's pre-stage pass never
/// follows a predownload target even when the (hand-built) context asks
/// for one: target selection is stage-only-scoped in metadata
/// resolution, pinned here at integration level.
#[tokio::test]
async fn stage_only_defaults_to_main_and_repair_prestage_never_follows_predownload() {
    let mock =
        MockServer::start(build_fixture_spec(&predownload_spec()), MockOpts::default()).await;

    // Default target: main only. (Main serves no local build for
    // LOCAL_TAG in this fixture, so every main identity is missing.)
    let root = temp_dir("predownload_default_main");
    let game = root.join("install");
    let store = root.join("store");
    write_config(&game, LOCAL_TAG);
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_only = true;
    let (_, code) = run(ctx).await.expect("the default-target stage run");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        hit_set(&mock.chunk_hits()),
        id_set(&["main_a0", "main_a1", "main_b0"]),
        "the main build's distinct blobs, and nothing from pre_download"
    );
    assert!(
        mock.request_targets()
            .iter()
            .filter(|target| target.contains("/chunks/"))
            .all(|target| target.contains("/chunks/test_build/")),
        "every hit is under main's url_prefix: {:?}",
        mock.request_targets()
    );

    // Repair pre-stage under a hand-built Predownload target (the CLI
    // refuses this spelling outright — case 19): metadata resolves the
    // target only for stage-only runs, so pre-stage stages main.
    let root = temp_dir("predownload_repair_main");
    let game = root.join("install");
    let store = root.join("store");
    write_config(&game, LOCAL_TAG);
    write_game_file(&game, "game/alpha.dat", &payload(0xFF, 128));
    let mark = mock.chunk_hits().len();
    let targets_mark = mock.request_targets().len();
    let mut ctx = staging_ctx(&game, &mock, &store, 1);
    ctx.stage_target = StageTarget::Predownload;
    let (_, code) = run(ctx).await.expect("the repair run");
    assert_eq!(code, RunExit::Success);
    let hits = hits_since(&mock, mark);
    assert_eq!(
        hit_set(&hits),
        id_set(&["main_a0", "main_a1", "main_b0"]),
        "pre-stage followed main, never the predownload package: {hits:?}"
    );
    assert!(
        mock.request_targets()[targets_mark..]
            .iter()
            .filter(|target| target.contains("/chunks/"))
            .all(|target| target.contains("/chunks/test_build/")),
        "no chunk crossed under the predownload prefix"
    );
    let mut main_alpha = payload(b'M', 64);
    main_alpha.extend(payload(b'm', 64));
    assert_eq!(read_game_file(&game, "game/alpha.dat").unwrap(), main_alpha);
    assert_eq!(
        read_game_file(&game, "game/beta.dat").unwrap(),
        payload(b'S', 48)
    );
    mock.stop();
}
