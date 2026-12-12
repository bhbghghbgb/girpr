//! Cross-commit probe: capture `World::all_shapes()` against the loopback
//! mock and leave the raw bundles on disk for an external normaliser/differ.
//!
//! Lives outside version control on purpose: it is a measurement instrument, not
//! part of the crate. It is copied into each worktree under test and must stay
//! byte-identical across all of them so the bundles it produces are comparable.
//!
//! Environment:
//!   GIRCAP_PROBE_OUT  directory to write `a/` and `b/` into
//!   GIRCAP_PROBE_N    number of captures (default 1; probe.ps1 sets 2)

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Mock, World};

/// The binary under test. Cargo points this at the built `gircap` executable
/// for this package's integration tests, under both `cargo test` and
/// `cargo nextest` (whose test binaries live in a build-script OUT_DIR, not in
/// `deps/`, so locating the binary relative to `current_exe()` is unreliable).
fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_gircap"))
}

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(bin())
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("running {args:?}: {e}"));
    (
        out.status.code().expect("the process was not killed"),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The bundle directory, tolerating a capture that stopped early.
///
/// A degraded-input profile can legitimately end the run before the close-out,
/// in which case there is no `MANIFEST.json` — and the evidence is precisely
/// what *was* written. So the bundle is the deepest directory holding any of
/// the bundle's own subtrees.
fn bundle_in(out: &Path) -> PathBuf {
    let mut found = Vec::new();
    walk(out, &mut found);
    let dirs: Vec<PathBuf> = found
        .into_iter()
        .filter(|p| p.is_dir())
        .collect();
    if let Some(b) = dirs
        .iter()
        .find(|p| p.join("MANIFEST.json").is_file())
    {
        return b.clone();
    }
    dirs.iter()
        .filter(|p| {
            ["chunks", "api", "manifests", "diff", "patchmaps", "verify", "game", "expected"]
                .iter()
                .any(|d| p.join(d).is_dir())
        })
        .max_by_key(|p| p.components().count())
        .cloned()
        .unwrap_or_else(|| panic!("no bundle under {}", out.display()))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        out.push(p.clone());
        if p.is_dir() {
            walk(&p, out);
        }
    }
}

#[test]
fn probe_captures() {
    let root = std::env::var("GIRCAP_PROBE_OUT").expect("GIRCAP_PROBE_OUT");
    let n: usize = std::env::var("GIRCAP_PROBE_N")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let root = PathBuf::from(root);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("probe root");

    let mock = match arm_spec() {
    None => Mock::start(World::all_shapes()),
    Some(spec) => {
        let f: Vec<&str> = spec.split('|').collect();
        let m = Mock::start(World::all_shapes());
        match f[0] {
            "fail" => m.arm_fail(f[1], f[2].parse().unwrap(), f[3].as_bytes(), f[4].parse().unwrap()),
            "body" => m.arm_body(f[1], f[2].as_bytes(), f[3].parse().unwrap()),
            other => panic!("unknown arm spec {other}"),
        }
    }
};
let allow_fail = std::env::var("GIRCAP_PROBE_ALLOW_FAIL").is_ok();

/// The armed scenario, if any: `fail|<needle>|<status>|<body>|<times>` or
/// `body|<needle>|<body>|<times>`.  The needle matches the whole request target,
/// path and query, because the probes share their paths with the capture.
///
/// `times` must cover both captures this probe takes, or the two disagree by
/// construction and the determinism guard rejects the commit for the wrong
/// reason.
fn arm_spec() -> Option<String> {
    std::env::var("GIRCAP_PROBE_ARM")
        .ok()
        .and_then(|s| s.split(';').find(|s| !s.trim().is_empty()).map(str::to_string))
}

    // Extra capture flags, space-separated, so one probe binary can drive more
    // than one capture profile (e.g. a low --gzip-threshold to force the .gz path).
    let extra: Vec<String> = std::env::var("GIRCAP_PROBE_ARGS")
        .unwrap_or_default()
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    for slot in 0..n {
        // Both captures must meet the same world, so any armed rule is
        // re-armed before each one.
        common::_probe_reset();
        let out = root.join(slot.to_string());
        let mut args: Vec<String> = vec![
            "capture".into(),
            "--out".into(),
            out.to_string_lossy().into_owned(),
            "--hyp-base".into(),
            mock.hyp_base(),
            "--sophon-base".into(),
            mock.sophon_base(),
            "--jobs".into(),
            "1".into(),
        ];
        args.extend(extra.iter().cloned());
        let args: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (code, stdout, stderr) = run(&args);
        // An armed profile is *expected* to end the run early - that is what a
        // mis-served chunk or a throttled origin does. The exit code is
        // recorded, not asserted; only a healthy profile must reach 0.
        println!("PROBE_EXIT {slot} {code}");
        assert!(
            code == 0 || allow_fail,
            "capture into slot {slot} failed ({code})\nARGS: {args:?}\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}"
        );
        let bundle = bundle_in(&out);
        println!("PROBE_BUNDLE {slot} {}", bundle.display());
    }
}