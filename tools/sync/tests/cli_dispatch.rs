//! Full runs through `run(Cli)`, covering clap dispatch and log-option threading.

mod common;

use common::{rfile, temp_root, wfile};
use girsync::cli::{Cli, Cmd, CommonArgs, RwArgs, TrustArgs};
use girsync::logging::Level;
use girsync::report::OutputFormat;
use girsync::run;

/// Restores `GIRSYNC_TEST_CACHE` on drop, so this run's backend choice cannot
/// leak to a sibling test in the same threaded `cargo test` process.
struct RestoreCacheEnv(Option<std::ffi::OsString>);

impl RestoreCacheEnv {
    fn capture() -> Self {
        Self(std::env::var_os("GIRSYNC_TEST_CACHE"))
    }
}

impl Drop for RestoreCacheEnv {
    #[allow(unsafe_code)] // `set_var`/`remove_var` are unsafe in edition 2024
    fn drop(&mut self) {
        unsafe {
            match self.0.take() {
                Some(previous) => std::env::set_var("GIRSYNC_TEST_CACHE", previous),
                None => std::env::remove_var("GIRSYNC_TEST_CACHE"),
            }
        }
    }
}

#[test]
#[allow(unsafe_code)] // `set_var` is unsafe in edition 2024; this test owns the process's env
fn run_cli_dispatch_update_compare_sync() {
    // The whole dispatch is in-process, so one shared memory registry stands in
    // for the files a sequence of commands would leave behind. The guard above
    // restores the switch on drop, including if an assert below panics, so it
    // cannot leak to another test under threaded `cargo test` either.
    let _restore_cache_env = RestoreCacheEnv::capture();
    unsafe { std::env::set_var("GIRSYNC_TEST_CACHE", "memory") };
    let t = temp_root("cli");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "a.txt", b"aaa");
    wfile(&dst, "a.txt", b"bbb");

    let common = || CommonArgs {
        hash_all_of: common::md5arg()
            .iter()
            .map(|a| a.as_str().to_string())
            .collect(),
        hash_any_of: vec![],
        no_trust_size: false,
        no_trust_mtime: false,
        why: false,
        show_identical: false,
        include: vec![],
        exclude: vec![],
        case_sensitive: true,
        max_depth: 10,
        ignore_cache: false,
        dry_run: false,
        no_backup: false,
        backup_retain: None,
        rw: RwArgs::default(),
    };
    let mkcli = |cmd| Cli {
        log_level: Level::Error,
        log_file_level: None,
        log_file: None,
        no_log_file: false,
        output: OutputFormat::Text,
        cmd,
    };
    // The log policy the runs below are dispatched under. Resolved once, the
    // way `main` does it, so the spans name the file that is really being
    // written.
    let plan = girsync::plan(Level::Error, None, None, false);

    let code = run(
        mkcli(Cmd::Update {
            dir: src.clone(),
            common: common(),
        }),
        &plan,
    )
    .unwrap();
    assert_eq!(code, 0);

    // The update above recorded src as it was. One file added to each side
    // afterwards, so `compare` and `compare-self` each have drift of their own
    // to find: b.txt is only on disk, c.txt is on disk but not in src's cache.
    wfile(&src, "c.txt", b"ccc");
    wfile(&dst, "b.txt", b"bbb");

    let code = run(
        mkcli(Cmd::CompareSelf {
            dir: src.clone(),
            no_trust_cached_hashes: false,
            common: common(),
        }),
        &plan,
    )
    .unwrap();
    // Must run *before* the compare below: that one populates src's cache as
    // it scans, which is exactly what compare-self is here to avoid doing.
    assert_eq!(code, 4, "a file on disk that src's cache never recorded");

    let code = run(
        mkcli(Cmd::Compare {
            src: src.clone(),
            dst: dst.clone(),
            trust: TrustArgs::default(),
            common: common(),
        }),
        &plan,
    )
    .unwrap();
    assert_eq!(code, 4);

    let code = run(
        mkcli(Cmd::Sync {
            src: src.clone(),
            dst: dst.clone(),
            missing_only: false,
            keep_extra: false,
            trust: TrustArgs::default(),
            common: common(),
        }),
        &plan,
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(rfile(&dst, "a.txt"), b"aaa");

    let code = run(
        mkcli(Cmd::Compare {
            src: src.clone(),
            dst: dst.clone(),
            trust: TrustArgs::default(),
            common: common(),
        }),
        &plan,
    )
    .unwrap();
    assert_eq!(code, 0);

    // `--output` is a global flag rather than a per-command one, so it reaches
    // every subcommand through the same `Cli` -> `LogCtx` path. Dispatching with
    // it set must not change any verdict; it only changes how the report renders.
    let json_cli = |cmd| Cli {
        output: OutputFormat::Json,
        ..mkcli(cmd)
    };
    wfile(&src, "later.txt", b"added after the first sync");
    assert_eq!(
        run(
            json_cli(Cmd::CompareSelf {
                dir: src.clone(),
                no_trust_cached_hashes: false,
                common: common(),
            }),
            &plan
        )
        .unwrap(),
        4,
        "a JSON run reaches the same verdict"
    );
    assert_eq!(
        run(
            json_cli(Cmd::Sync {
                src: src.clone(),
                dst: dst.clone(),
                missing_only: false,
                keep_extra: false,
                trust: TrustArgs::default(),
                common: common(),
            }),
            &plan
        )
        .unwrap(),
        0
    );
    assert_eq!(rfile(&dst, "later.txt"), b"added after the first sync");
}
