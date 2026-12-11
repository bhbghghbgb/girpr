//! Post-phase cases: the stale sweep, explicit audio selection, and the
//! dry run that lists post-phase work.

// Tests assert with `unwrap`/`expect`; the lint is for code a user runs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{
    ChunkSpec, FileSpec, FixtureSpec, MockOpts, MockServer, absent_game_dir, build_fixture,
    build_fixture_spec, ctx_for, ctx_for_biz, load_counters, logs_of, read_game_file, run,
    run_binary, temp_dir, write_game_file,
};
#[cfg(any(unix, windows))]
use girpr::test_support::{FixtureRefusal, skip_fixture_refusal};
use girpr::{AudioCode, Biz, RunExit};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

/// Run the binary with an explicit `--audio` and one extra refusing flag.
///
/// R-7's reproducer: the scan write lives in the plan half, so a run that then
/// refuses may already have rewritten the user's audio selection.
async fn run_audio_refusal(
    mock: &MockServer,
    game: &std::path::Path,
    extra: &[&str],
) -> (i32, String, String) {
    let game_arg = game.to_string_lossy().into_owned();
    let mut args: Vec<&str> = vec![
        "--game-path",
        &game_arg,
        "--biz",
        "hk4e_global",
        "--jobs",
        "1",
        "--audio",
        "en-us",
        "--hyp-base",
        &mock.hyp_base,
        "--sophon-base",
        &mock.sophon_base,
    ];
    args.extend_from_slice(extra);
    run_binary(&args, &[]).await
}

#[tokio::test]
async fn deprecated_files_deleted_by_the_stale_sweep() {
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            deprecated_files: vec!["old/legacy.dll".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("deprecated");
    let fx2 = build_fixture();
    for f in &fx2.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    write_game_file(&dir, "old/legacy.dll", &[0x7Eu8; 50]);

    let (summary, code) = run(ctx_for(dir.to_path_buf(), &mock, 2))
        .await
        .expect("run with deprecated list");
    assert_eq!(code, RunExit::Success);
    let (_, _, _, _, deleted) = load_counters(&summary);
    assert_eq!(deleted, 50);
    assert!(read_game_file(&dir, "old/legacy.dll").is_none());

    mock.stop();
}

#[tokio::test]
async fn a_deprecated_path_that_escapes_the_game_dir_is_kept() {
    // The deprecated list is a **delete** sink. A `../` name must be skipped
    // with a warning, not resolved outside the install.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            deprecated_files: vec!["../victim.dll".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("escape_deprecated");
    let game = dir.join("install");
    let fx2 = build_fixture();
    for f in &fx2.files {
        write_game_file(&game, &f.rel, &f.data);
    }
    std::fs::write(dir.join("victim.dll"), b"do not delete").unwrap();

    let (summary, code) = run(ctx_for(game, &mock, 2))
        .await
        .expect("the run itself is fine");
    assert_eq!(code, RunExit::Success);
    assert_eq!(
        std::fs::read(dir.join("victim.dll")).unwrap(),
        b"do not delete",
        "the outside file must survive"
    );
    assert_eq!(
        summary.deleted_extra_bytes.load(Ordering::Relaxed),
        0,
        "nothing was deleted"
    );
    mock.stop();
}

#[tokio::test]
async fn an_audio_dir_that_escapes_the_game_dir_is_refused_as_metadata() {
    // The cache/res pair is a **mutation** sink fed by server strings. Both
    // are validated with the other config dirs at metadata time, so a `..`
    // value refuses the run (exit 2) before `config.ini` is bumped or a file
    // moves — it must not report success after skipping the move.
    for (cache, res) in [
        ("../audio_cache".to_string(), "Audio/res".to_string()),
        ("Audio/cache".to_string(), "../audio_res".to_string()),
    ] {
        let fx = build_fixture();
        let mock = MockServer::start(
            fx,
            MockOpts {
                cache_dir: cache,
                res_dir: res,
                ..Default::default()
            },
        )
        .await;
        let dir = temp_dir("escape_audio");
        let game = dir.join("install");
        let fx2 = build_fixture();
        for f in &fx2.files {
            write_game_file(&game, &f.rel, &f.data);
        }
        std::fs::create_dir_all(dir.join("audio_cache")).unwrap();
        std::fs::write(dir.join("audio_cache").join("a.pck"), b"cache bytes").unwrap();
        std::fs::create_dir_all(dir.join("audio_res")).unwrap();
        std::fs::write(dir.join("audio_res").join("keep.pck"), b"res bytes").unwrap();

        let err = run(ctx_for(game.clone(), &mock, 2))
            .await
            .expect_err("an escaping audio dir is metadata");
        assert_eq!(
            err.exit_code,
            RunExit::Metadata,
            "an escaping audio dir is metadata"
        );
        assert!(
            !game.join("config.ini").exists(),
            "the version must not be bumped for refused server data"
        );
        assert_eq!(
            std::fs::read(dir.join("audio_cache").join("a.pck")).unwrap(),
            b"cache bytes",
            "the outside cache must not move"
        );
        assert_eq!(
            std::fs::read(dir.join("audio_res").join("keep.pck")).unwrap(),
            b"res bytes",
            "the outside res dir must not be touched"
        );
        assert!(
            !game.join("Audio").join("res").exists(),
            "nothing may be moved into the install from outside it"
        );
        mock.stop();
    }
}

#[tokio::test]
async fn explicit_audio_selection_overwrites_scan_file() {
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            scan_dir: "Audio/scan.txt".to_string(),
            ..Default::default()
        },
    )
    .await;
    let fx2 = build_fixture();

    // Explicit ja-jp -> scan file written with the display name.
    let dir = temp_dir("audio_explicit");
    for f in &fx2.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 2);
    ctx.audio = HashSet::from([AudioCode::JA_JP]);
    ctx.audio_explicit = true;
    let (_, code) = run(ctx).await.expect("audio run");
    assert_eq!(code, RunExit::Success);
    let scan = std::fs::read_to_string(dir.join("Audio").join("scan.txt")).unwrap();
    assert!(scan.contains("Japanese"), "{scan}");

    // Explicit game-only (empty set, `--audio none` equivalent) -> empty file.
    let dir2 = temp_dir("audio_none");
    for f in &fx2.files {
        write_game_file(&dir2, &f.rel, &f.data);
    }
    let mut ctx2 = ctx_for(dir2.to_path_buf(), &mock, 2);
    ctx2.audio = HashSet::new();
    ctx2.audio_explicit = true;
    let (_, code2) = run(ctx2).await.expect("audio-none run");
    assert_eq!(code2, RunExit::Success);
    let scan2 = std::fs::read_to_string(dir2.join("Audio").join("scan.txt")).unwrap();
    assert!(scan2.is_empty(), "{scan2}");

    mock.stop();
}

#[tokio::test]
async fn an_unreadable_audio_scan_file_fails_before_any_repair() {
    // R-2: a scan file that exists but cannot be read is local state, not the
    // documented "absent → en-us" case. Treating it as absence silently
    // replaces the selection; this run refuses (exit 1) instead.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            scan_dir: "Audio/scan.txt".to_string(),
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("audio_unreadable");
    let fx2 = build_fixture();
    for f in &fx2.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    // A directory where the scan file belongs is readable-as-a-path but not
    // readable-as-a-file on every supported host.
    std::fs::create_dir_all(dir.join("Audio").join("scan.txt")).unwrap();

    let ctx = ctx_for(dir.to_path_buf(), &mock, 2);
    let err = run(ctx)
        .await
        .expect_err("an unreadable scan file must not default to en-us");
    assert_eq!(
        err.exit_code,
        RunExit::Usage,
        "local config read failure: {err:#}"
    );
    assert!(
        format!("{err:#}").contains("scan.txt"),
        "the report names the file: {err:#}"
    );
    assert!(
        mock.chunk_hits().is_empty(),
        "nothing may be planned or downloaded on a failed selection"
    );

    mock.stop();
}

#[tokio::test]
async fn explicit_audio_is_not_written_before_a_refusal() {
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            scan_dir: "Audio/scan.txt".to_string(),
            ..Default::default()
        },
    )
    .await;
    let parent = temp_dir("audio_refusal");

    // (a) a tripped ceiling: exit `5`.
    let game = absent_game_dir(&parent);
    let (code, _, stderr) = run_audio_refusal(&mock, &game, &["--max-files", "0"]).await;
    assert_eq!(code, 5, "a ceiling is exit 5: {stderr}");
    assert!(
        !game.exists(),
        "a refused run must not create game_dir (nor the scan file inside it): {stderr}"
    );
    assert!(
        !game.join("Audio").exists(),
        "a refused run must not create the scan dir: {stderr}"
    );

    // (b) an unwritable `--plan-out`: exit `3`, still before the first mutation.
    let game = absent_game_dir(&parent);
    let out_dir = parent.join("plan-out-is-a-directory");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out_arg = out_dir.to_string_lossy().into_owned();
    let (code, _, stderr) = run_audio_refusal(&mock, &game, &["--plan-out", &out_arg]).await;
    assert_eq!(code, 3, "an unwritable --plan-out is exit 3: {stderr}");
    assert!(
        !game.exists(),
        "the plan-out failure must not create game_dir: {stderr}"
    );

    // (c) an `--include` that selected nothing: exit `1`.
    let game = absent_game_dir(&parent);
    let (code, _, stderr) =
        run_audio_refusal(&mock, &game, &["--include", "does/not/exist/*"]).await;
    assert_eq!(code, 1, "an empty --include is exit 1: {stderr}");
    assert!(
        !game.exists(),
        "the include refusal must not create game_dir: {stderr}"
    );

    assert!(
        mock.chunk_hits().is_empty(),
        "no refusal may reach the download phase"
    );
    mock.stop();
}

#[tokio::test]
async fn an_all_unrecognized_audio_scan_file_is_refused_not_read_as_game_only() {
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            scan_dir: "Audio/scan.txt".to_string(),
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("audio_unknown");
    std::fs::create_dir_all(dir.join("Audio")).unwrap();
    let scan = dir.join("Audio").join("scan.txt");
    // A renamed display name: non-blank, understood by nothing.
    std::fs::write(&scan, "English (US)\n").unwrap();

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
        code, 1,
        "an all-unrecognized scan file is a config error, not game-only:\n{stdout}\n{stderr}"
    );
    assert!(
        stderr.contains("scan.txt"),
        "the error names the file: {stderr}"
    );
    assert!(
        stderr.contains("English (US)"),
        "the error quotes the offending line: {stderr}"
    );
    assert!(
        mock.chunk_hits().is_empty(),
        "nothing may be planned or downloaded from a malformed selection"
    );
    assert_eq!(
        std::fs::read_to_string(&scan).unwrap(),
        "English (US)\n",
        "the scan file is reported, never rewritten"
    );
    mock.stop();
}

#[tokio::test]
async fn dry_run_lists_the_post_phase_and_changes_nothing() {
    // A dry run answers "what would this run do?" end to end, so it reaches
    // the stale sweep and the post-phase's read-only paths: the audio cache
    // move and the cleanup. It lists them, deletes and moves nothing, counts
    // no bytes, and stops before the `config.ini` bump.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            scan_dir: "Audio/scan.txt".to_string(),
            res_dir: "Audio/res".to_string(),
            cache_dir: "Audio/cache".to_string(),
            deprecated_files: vec!["old/legacy.dll".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("dry_run_post");
    let fx2 = build_fixture();
    for f in &fx2.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    write_game_file(&dir, "old/legacy.dll", &[0x7Eu8; 50]);
    write_game_file(&dir, "stray/orphan.dat", &[0x5Au8; 777]);
    write_game_file(&dir, "Audio/cache/track_1.pcm", &[0x3Bu8; 128]);

    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 2);
    ctx.dry_run = true;
    ctx.purge_after = true;
    let (summary, code) = run(ctx).await.expect("dry-run runs the post-phase");
    assert_eq!(code, RunExit::Success);

    assert_eq!(
        read_game_file(&dir, "old/legacy.dll").unwrap(),
        &[0x7Eu8; 50],
        "dry-run must not delete stale files"
    );
    assert!(
        read_game_file(&dir, "stray/orphan.dat").is_some(),
        "dry-run must not delete orphans"
    );
    assert_eq!(
        read_game_file(&dir, "Audio/cache/track_1.pcm").unwrap(),
        &[0x3Bu8; 128],
        "dry-run must not move the audio cache"
    );
    assert!(
        read_game_file(&dir, "Audio/res/track_1.pcm").is_none(),
        "nothing may appear in the res dir"
    );
    assert_eq!(
        summary.deleted_extra_bytes.load(Ordering::Relaxed),
        0,
        "a dry run counts no deleted bytes"
    );
    assert!(
        !dir.join("config.ini").exists(),
        "a dry run must not bump config.ini"
    );
    assert!(
        mock.first_target_with("getGameDeprecatedFileConfigs")
            .is_some(),
        "the dry run fetches the list it lists"
    );

    mock.stop();
}

/// The switch is presence-based: any value, including `0`, requires the case.
#[cfg(any(unix, windows))]
fn require_non_utf8() -> bool {
    std::env::var_os("GIRPR_TEST_REQUIRE_NON_UTF8").is_some()
}

/// Decide what a refusal to create the non-UTF-8 name means.
///
/// The default suite skips the case when the host refuses the name, so it stays
/// green on a filesystem that cannot represent one. Setting
/// `GIRPR_TEST_REQUIRE_NON_UTF8` turns that refusal into a failure: a run that
/// is meant to prove the byte-exact move must not pass having checked nothing.
///
/// Split from the write so both branches are reachable on a host that can
/// create the name. Always returns `false` (the case did not run).
#[cfg(any(unix, windows))]
fn skip_non_utf8_source(e: &std::io::Error, required: bool, refusal: FixtureRefusal) -> bool {
    skip_fixture_refusal(
        refusal,
        "a non-UTF-8 name",
        "GIRPR_TEST_REQUIRE_NON_UTF8",
        e,
        required,
    );
    false
}

/// Create the non-UTF-8 cache file, or report that this host cannot.
///
/// Returns whether the file was created.
#[cfg(any(unix, windows))]
fn write_non_utf8_source(src: &std::path::Path) -> bool {
    match std::fs::write(src, b"non-utf8 cache bytes") {
        Ok(()) => true,
        Err(e) => skip_non_utf8_source(&e, require_non_utf8(), FixtureRefusal::Host),
    }
}

/// The switch decides what a refused non-UTF-8 name means: without it the case
/// skips; with it (whatever the value) the refusal is a failure. An injected
/// `Unsupported` write stands in for the filesystem's refusal, so both branches
/// are reachable even on a host that can create the name. The two calls below
/// cover the two switch values; the `should_panic` expectation belongs to the
/// second (required) call, and the first call's assertion still has to hold —
/// a failure there would panic with a different message and fail this test.
#[cfg(any(unix, windows))]
#[test]
#[should_panic(expected = "GIRPR_TEST_REQUIRE_NON_UTF8 is set")]
fn a_non_utf8_write_failure_skip_obeys_the_switch() {
    let err = std::io::Error::new(std::io::ErrorKind::Unsupported, "injected refusal");

    // Without the switch a refused name skips the case.
    assert!(
        !skip_non_utf8_source(&err, false, FixtureRefusal::Injected),
        "without the switch a refused name skips the case"
    );
    // With the switch present the same refusal is a failure naming the switch.
    skip_non_utf8_source(&err, true, FixtureRefusal::Injected);
}

/// A cache file whose name is not UTF-8 moves under its own bytes: the scope
/// keys the lossy `/` rel, but the destination name is the source's name.
///
/// The name is built with the platform's own byte constructor. A host that
/// cannot create one skips the case, unless `GIRPR_TEST_REQUIRE_NON_UTF8` is
/// set, which makes that refusal a failure.
#[cfg(any(unix, windows))]
#[tokio::test]
async fn a_non_utf8_audio_cache_name_moves_byte_for_byte() {
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            res_dir: "Audio/res".to_string(),
            cache_dir: "Audio/cache".to_string(),
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("audio_non_utf8");
    let fx2 = build_fixture();
    for f in &fx2.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    let cache = dir.join("Audio").join("cache");
    std::fs::create_dir_all(&cache).unwrap();

    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(b"track_\xff.pcm").to_os_string()
    };
    #[cfg(windows)]
    let name = {
        use std::os::windows::ffi::OsStringExt;
        // An unpaired surrogate has no UTF-8 encoding.
        std::ffi::OsString::from_wide(&[
            0x74, 0x72, 0x61, 0x63, 0x6B, 0x5F, 0xD800, 0x2E, 0x70, 0x63, 0x6D,
        ])
    };

    let src = cache.join(&name);
    if !write_non_utf8_source(&src) {
        mock.stop();
        return;
    }

    let (_, code) = run(ctx_for(dir.to_path_buf(), &mock, 2))
        .await
        .expect("run with a non-UTF-8 cache name");
    assert_eq!(code, RunExit::Success);
    assert!(!src.exists(), "the source is gone after the move");

    let res = dir.join("Audio").join("res");
    let entries: Vec<std::ffi::OsString> = std::fs::read_dir(&res)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries.len(), 1, "the one cache file moved: {entries:?}");

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(entries[0].as_bytes(), b"track_\xff.pcm");
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        assert_eq!(
            entries[0].encode_wide().collect::<Vec<u16>>(),
            name.encode_wide().collect::<Vec<u16>>()
        );
    }
    assert_eq!(
        std::fs::read(res.join(&entries[0])).unwrap(),
        b"non-utf8 cache bytes",
        "the moved file keeps its content"
    );

    mock.stop();
}

/// The same move through the shipped binary. The destination name comes from
/// the post-phase walk of the cache directory, not from the `RunCtx`, so this
/// case does not prove that context construction preserves the name; it proves
/// the CLI layer's flag parsing and `RunCtx` wiring reach that same walk.
///
/// The name is built with the platform's own byte constructor. A host that
/// cannot create one skips the case, unless `GIRPR_TEST_REQUIRE_NON_UTF8` is
/// set, which makes that refusal a failure.
#[cfg(any(unix, windows))]
#[tokio::test]
async fn a_non_utf8_audio_cache_name_moves_through_the_binary() {
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            res_dir: "Audio/res".to_string(),
            cache_dir: "Audio/cache".to_string(),
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("audio_non_utf8_bin");
    let fx2 = build_fixture();
    for f in &fx2.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    let cache = dir.join("Audio").join("cache");
    std::fs::create_dir_all(&cache).unwrap();

    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(b"track_\xff.pcm").to_os_string()
    };
    #[cfg(windows)]
    let name = {
        use std::os::windows::ffi::OsStringExt;
        // An unpaired surrogate has no UTF-8 encoding.
        std::ffi::OsString::from_wide(&[
            0x74, 0x72, 0x61, 0x63, 0x6B, 0x5F, 0xD800, 0x2E, 0x70, 0x63, 0x6D,
        ])
    };

    let src = cache.join(&name);
    if !write_non_utf8_source(&src) {
        mock.stop();
        return;
    }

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
    assert_eq!(code, 0, "the binary run succeeds:\n{stdout}\n{stderr}");
    assert!(!src.exists(), "the source is gone after the move");

    let res = dir.join("Audio").join("res");
    let entries: Vec<std::ffi::OsString> = std::fs::read_dir(&res)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries.len(), 1, "the one cache file moved: {entries:?}");

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(entries[0].as_bytes(), b"track_\xff.pcm");
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        assert_eq!(
            entries[0].encode_wide().collect::<Vec<u16>>(),
            name.encode_wide().collect::<Vec<u16>>()
        );
    }
    assert_eq!(
        std::fs::read(res.join(&entries[0])).unwrap(),
        b"non-utf8 cache bytes",
        "the moved file keeps its content"
    );

    mock.stop();
}

#[tokio::test]
async fn a_game_dir_that_vanishes_before_the_config_bump_is_a_write_failure() {
    // The install can disappear between `prepare_install` and the post-phase
    // bump: a user unmounts or cleans the tree while the repair is running.
    // The repaired file is still written through the handle the repair opened,
    // so the run reaches the bump; the bump cannot create a game dir, and a
    // missing install there is fatal (exit 3), not a best-effort post step.
    //
    // The first chunk request is the deterministic seam: `prepare_install` has
    // already created the dir and the file task has opened its target, so
    // removing the tree now leaves the repair with a valid handle and the
    // post-phase with a vanished game dir.
    let fx = build_fixture_spec(&FixtureSpec::new(vec![FileSpec::new(
        "game/only.dat",
        vec![ChunkSpec::new("chunk_only", vec![0x41u8; 64], 0)],
    )]));
    let dir = temp_dir("game_dir_vanished");
    let game = dir.join("install");
    let hook_game = game.clone();
    let mock = MockServer::start(
        fx,
        MockOpts {
            on_first_chunk: Some(std::sync::Arc::new(move || {
                std::fs::remove_dir_all(&hook_game).expect("remove the game dir before the bump");
            })),
            ..Default::default()
        },
    )
    .await;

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
        code, 3,
        "a vanished game dir at the bump is a write failure:\n{stdout}\n{stderr}"
    );
    assert!(
        stderr.contains("FATAL write config.ini"),
        "the bump is the fatal step: {stderr}"
    );
    assert!(
        stderr.contains("does not exist"),
        "the refusal names the missing game dir: {stderr}"
    );
    assert!(
        !stdout.contains("SUMMARY"),
        "a fatal post-phase failure must not emit a success summary: {stdout}"
    );
    assert!(
        !game.exists(),
        "the test's vanishing game dir must stay gone"
    );

    mock.stop();
}

#[tokio::test]
async fn deprecated_files_call_carries_the_per_launcher_channel() {
    // `getGameDeprecatedFileConfigs` is the one call that needs
    // channel/sub_channel, and the values are per launcher: bilibili is 14/0,
    // not the global 1/0.
    let fx = build_fixture();
    let mock = MockServer::start(
        fx,
        MockOpts {
            biz: Some(Biz::Hk4eBilibili),
            deprecated_files: vec!["old/legacy.dll".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("channel");
    let fx2 = build_fixture();
    for f in &fx2.files {
        write_game_file(&dir, &f.rel, &f.data);
    }
    write_game_file(&dir, "old/legacy.dll", &[0x7Eu8; 50]);
    run(ctx_for_biz(dir.to_path_buf(), &mock, 1, Biz::Hk4eBilibili))
        .await
        .expect("bilibili run");

    let dep = mock
        .first_target_with("getGameDeprecatedFileConfigs")
        .expect("deprecated call made");
    assert!(dep.contains("channel=14"), "{dep}");
    assert!(dep.contains("sub_channel=0"), "{dep}");
    assert!(dep.contains("game_ids[]=T2S0Gz4Dr2"), "{dep}");
    // The two channel-less APIs must not carry the params.
    for api in ["getGameConfigs", "getGameBranches"] {
        let t = mock.first_target_with(api).expect("call made");
        assert!(!t.contains("channel="), "{api} must omit channel: {t}");
    }

    mock.stop();
}

/// Lay the standard fixture's live files on disk so the sweep is the only
/// destructive step a case exercises: the unit window has nothing to write.
fn write_live_files(dir: &std::path::Path) {
    let fx = build_fixture();
    for f in &fx.files {
        write_game_file(dir, &f.rel, &f.data);
    }
}

/// A patch-build delete is swept like a legacy deprecated file: the bytes are
/// gone, the same `deleted_extra_bytes` counter carries their size, and the run
/// really fetched the patch build. The bilibili launcher is deliberate — the
/// sweep has no per-launcher special case.
#[tokio::test]
async fn a_patch_delete_is_swept_and_counted() {
    let mock = MockServer::start(
        build_fixture(),
        MockOpts {
            biz: Some(Biz::Hk4eBilibili),
            patch_deletes: vec!["stale/patch.dat".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("patch_delete_sweep");
    write_live_files(&dir);
    write_game_file(&dir, "stale/patch.dat", &[0x7Eu8; 64]);

    let (summary, code) = run(ctx_for_biz(dir.to_path_buf(), &mock, 2, Biz::Hk4eBilibili))
        .await
        .expect("bilibili run with a patch delete");

    assert_eq!(code, RunExit::Success);
    let (_, _, _, _, deleted) = load_counters(&summary);
    assert_eq!(deleted, 64, "the patch delete's bytes are counted");
    assert!(read_game_file(&dir, "stale/patch.dat").is_none());
    assert!(
        mock.first_target_with("getPatchBuild").is_some(),
        "the sweep fetched the patch build"
    );
    mock.stop();
}

/// A delete path that the live chunk manifest still carries is exempt. The
/// keep set is the fetched chunk manifests, not the patch manifest's patch
/// list, and the comparison is the exact `clean_rel` spelling.
#[tokio::test]
async fn a_patch_delete_path_that_is_live_is_kept() {
    let fx = build_fixture();
    let foo = fx
        .files
        .iter()
        .find(|f| f.rel == "game/foo.dat")
        .expect("the fixture has a live foo file")
        .data
        .clone();
    let mock = MockServer::start(
        fx,
        MockOpts {
            patch_deletes: vec!["game/foo.dat".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("patch_delete_live_overlap");
    write_live_files(&dir);

    let (summary, code) = run(ctx_for(dir.to_path_buf(), &mock, 2))
        .await
        .expect("run with a live patch-delete overlap");

    assert_eq!(code, RunExit::Success);
    assert_eq!(
        read_game_file(&dir, "game/foo.dat").unwrap(),
        foo,
        "a path still present in the live chunk manifest is never swept"
    );
    let (_, _, _, _, deleted) = load_counters(&summary);
    assert_eq!(deleted, 0, "nothing was swept");
    mock.stop();
}

/// The sweep target is the union of the legacy list and the patch deletes.
#[tokio::test]
async fn the_stale_sweep_deletes_the_legacy_and_patch_union() {
    let mock = MockServer::start(
        build_fixture(),
        MockOpts {
            deprecated_files: vec!["old/legacy.dll".to_string()],
            patch_deletes: vec!["stale/patch.dat".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("stale_union");
    write_live_files(&dir);
    write_game_file(&dir, "old/legacy.dll", &[0x7Eu8; 50]);
    write_game_file(&dir, "stale/patch.dat", &[0x5Au8; 64]);

    let (summary, code) = run(ctx_for(dir.to_path_buf(), &mock, 2))
        .await
        .expect("run with both stale lists");

    assert_eq!(code, RunExit::Success);
    assert!(read_game_file(&dir, "old/legacy.dll").is_none());
    assert!(read_game_file(&dir, "stale/patch.dat").is_none());
    let (_, _, _, _, deleted) = load_counters(&summary);
    assert_eq!(deleted, 114, "both halves of the union are counted");
    mock.stop();
}

/// `--check-only` and `--print-plan` never reach the sweep, so neither issues
/// the patch-build request and neither removes the file.
#[tokio::test]
async fn check_only_and_print_plan_do_not_fetch_the_patch_build() {
    for (tag, check_only, print_plan) in [("check", true, false), ("print", false, true)] {
        let mock = MockServer::start(
            build_fixture(),
            MockOpts {
                patch_deletes: vec!["stale/patch.dat".to_string()],
                ..Default::default()
            },
        )
        .await;
        let dir = temp_dir(&format!("readonly_{tag}"));
        write_live_files(&dir);
        write_game_file(&dir, "stale/patch.dat", &[0x7Eu8; 64]);

        let mut ctx = ctx_for(dir.to_path_buf(), &mock, 2);
        ctx.check_only = check_only;
        ctx.print_plan = print_plan;
        let (_, code) = run(ctx).await.expect("read-only run");

        assert_eq!(code, RunExit::Success);
        assert!(
            mock.first_target_with("getPatchBuild").is_none(),
            "{tag} must not fetch a build it would discard"
        );
        assert_eq!(
            read_game_file(&dir, "stale/patch.dat").unwrap(),
            &[0x7Eu8; 64],
            "{tag} must keep the file"
        );
        mock.stop();
    }
}

/// A dry run lists the sweep and leaves the file in place, counting nothing.
#[tokio::test]
async fn dry_run_lists_the_patch_delete_and_keeps_the_file() {
    let mock = MockServer::start(
        build_fixture(),
        MockOpts {
            patch_deletes: vec!["stale/patch.dat".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("dry_run_patch_delete");
    write_live_files(&dir);
    write_game_file(&dir, "stale/patch.dat", &[0x7Eu8; 64]);

    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 2);
    ctx.dry_run = true;
    let (result, logs) = logs_of(run(ctx)).await;
    let (summary, code) = result.expect("dry run");

    assert_eq!(code, RunExit::Success);
    assert!(
        logs.contains("would delete stale stale/patch.dat (64 bytes)"),
        "the dry run names the sweep target: {logs}"
    );
    assert_eq!(
        read_game_file(&dir, "stale/patch.dat").unwrap(),
        &[0x7Eu8; 64],
        "a dry run deletes nothing"
    );
    let (_, _, _, _, deleted) = load_counters(&summary);
    assert_eq!(deleted, 0, "a dry run counts no deleted bytes");
    mock.stop();
}

/// `--purge-only` skips the unit window but still performs the sweep.
#[tokio::test]
async fn purge_only_still_performs_the_stale_sweep() {
    let mock = MockServer::start(
        build_fixture(),
        MockOpts {
            patch_deletes: vec!["stale/patch.dat".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("purge_only_sweep");
    write_live_files(&dir);
    write_game_file(&dir, "stale/patch.dat", &[0x7Eu8; 64]);

    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 2);
    ctx.purge_only = true;
    let (summary, code) = run(ctx).await.expect("purge-only run");

    assert_eq!(code, RunExit::Success);
    assert!(read_game_file(&dir, "stale/patch.dat").is_none());
    let (_, _, _, _, deleted) = load_counters(&summary);
    assert_eq!(deleted, 64, "purge-only still sweeps");
    mock.stop();
}

/// The sweep's bytes use `deleted_extra_bytes` and are charged to
/// `--max-delete-bytes` like every other delete pass: a ceiling too small
/// for the sweep total refuses the run with the limit exit, deletes no
/// stale file, and records the stop.
#[tokio::test]
async fn max_delete_bytes_bounds_the_stale_sweep() {
    let mock = MockServer::start(
        build_fixture(),
        MockOpts {
            patch_deletes: vec!["stale/patch.dat".to_string()],
            ..Default::default()
        },
    )
    .await;
    let dir = temp_dir("sweep_delete_ceiling");
    write_live_files(&dir);
    write_game_file(&dir, "stale/patch.dat", &[0x7Eu8; 256]);

    let mut ctx = ctx_for(dir.to_path_buf(), &mock, 2);
    ctx.limits.delete_bytes = Some(1);
    let (summary, code) = run(ctx).await.expect("run with a delete ceiling");

    assert_eq!(code, RunExit::Limit, "the sweep total trips the ceiling");
    assert!(
        read_game_file(&dir, "stale/patch.dat").is_some(),
        "a refused sweep deletes nothing"
    );
    let (_, _, _, _, deleted) = load_counters(&summary);
    assert_eq!(deleted, 0, "nothing was counted as freed");
    assert_eq!(
        summary.flags.stopped,
        Some("--max-delete-bytes"),
        "the ceiling recorded the stop"
    );
    mock.stop();
}

/// The sweep runs in the execute half before the unit window: by the time the
/// first chunk is about to be written, both stale files are already gone.
#[tokio::test]
async fn stale_files_are_gone_before_the_first_chunk_is_written() {
    let dir = temp_dir("sweep_before_repair");
    let game = dir.join("install");
    let legacy = game.join("old/legacy.dll");
    let patch = game.join("stale/patch.dat");
    let legacy_at_chunk = std::sync::Arc::new(AtomicBool::new(true));
    let patch_at_chunk = std::sync::Arc::new(AtomicBool::new(true));
    let seen_legacy = legacy_at_chunk.clone();
    let seen_patch = patch_at_chunk.clone();
    let hook_legacy = legacy.clone();
    let hook_patch = patch.clone();
    let mock = MockServer::start(
        build_fixture(),
        MockOpts {
            deprecated_files: vec!["old/legacy.dll".to_string()],
            patch_deletes: vec!["stale/patch.dat".to_string()],
            on_first_chunk: Some(std::sync::Arc::new(move || {
                seen_legacy.store(hook_legacy.exists(), Ordering::SeqCst);
                seen_patch.store(hook_patch.exists(), Ordering::SeqCst);
            })),
            ..Default::default()
        },
    )
    .await;
    // No live fixture files on disk, so every chunk is fetched and the hook
    // necessarily fires. Only the two stale files are present.
    std::fs::create_dir_all(game.join("old")).unwrap();
    std::fs::create_dir_all(game.join("stale")).unwrap();
    std::fs::write(&legacy, b"legacy").unwrap();
    std::fs::write(&patch, b"patch").unwrap();

    let (_, code) = run(ctx_for(game.clone(), &mock, 2))
        .await
        .expect("run with a first-chunk hook");

    assert_eq!(code, RunExit::Success);
    assert!(!mock.chunk_hits().is_empty(), "the hook ran on a chunk");
    assert!(
        !legacy_at_chunk.load(Ordering::SeqCst),
        "the legacy file was gone before the first chunk"
    );
    assert!(
        !patch_at_chunk.load(Ordering::SeqCst),
        "the patch-delete file was gone before the first chunk"
    );
    mock.stop();
}
