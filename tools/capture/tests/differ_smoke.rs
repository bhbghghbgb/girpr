//! A smoke gate for `tools/bundle_differ.py`, the cross-commit differ.
//!
//! The differ's full proof is `tools/mutation_control.py`, hand-run against a
//! cached probe fingerprint (see `tools/README.md`); it cannot run here
//! because that fingerprint is external state. What can run anywhere is the
//! differ's core contract on synthetic bundles: scrubbing makes two runs
//! that differ only in a volatile field compare identical, and a real
//! content change is caught and named. If the differ's CLI or scrubbing
//! breaks, this fails instead of the instrument silently reporting
//! "identical" for bundles that moved — the failure `mutation_control.py`
//! exists to catch by hand.
//!
//! **Python is optional**, as in `case_coverage.rs`: the gate needs it, and
//! a developer without it gets a note rather than a failure. The note goes
//! to stderr and the binary is named in a `success-output` override in
//! `.config/nextest.toml`, so the skip is visible under the gate rather
//! than discarded with the passing output.

use std::path::{Path, PathBuf};
use std::process::Command;

use girpr_tempdir::TempDir;

/// The differ, beside the crate it measures.
fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tools")
        .join("bundle_differ.py")
}

/// A python that runs.
fn python() -> Option<&'static str> {
    for name in ["python", "python3"] {
        if Command::new(name)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return Some(if name == "python" {
                "python"
            } else {
                "python3"
            });
        }
    }
    None
}

fn run_differ(py: &str, args: &[&str]) -> serde_json::Value {
    let out = Command::new(py)
        .arg(script())
        .args(args)
        .output()
        .expect("the differ runs");
    assert!(
        out.status.success(),
        "the differ failed for {args:?}:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("the differ's JSON parses")
}

/// One synthetic bundle: a `MANIFEST.json` (the differ finds a bundle by it)
/// and one content file whose bytes the test can mutate.
fn synthetic_bundle(root: &Path, elapsed_ms: u64, body: &[u8]) {
    std::fs::create_dir_all(root.join("api")).expect("bundle dirs");
    std::fs::create_dir_all(root.join("game")).expect("bundle dirs");
    std::fs::write(
        root.join("MANIFEST.json"),
        b"{\"capture\":{\"id\":\"x\"}}\n",
    )
    .expect("manifest");
    std::fs::write(
        root.join("api/requests.ndjson"),
        format!("{{\"elapsed_ms\":{elapsed_ms}}}\n"),
    )
    .expect("request row");
    std::fs::write(root.join("game/data.bin"), body).expect("content");
}

#[test]
fn the_differ_scrubs_volatile_fields_and_catches_a_content_change() {
    let Some(py) = python() else {
        eprintln!(
            "note: no python on this machine, so bundle_differ.py was not checked; \
             the gate is skipped, not passed"
        );
        return;
    };
    let scratch = TempDir::new("gircap-differ-smoke", "outcome");
    // Bundle directory names double as capture ids in the differ's
    // scrubbing, so they must be distinctive strings (a real capture id),
    // never single letters that appear in every file.
    let a = scratch.join("20260101T000000Z-alpha");
    let b = scratch.join("20260101T000001Z-beta");
    // Same content; only the volatile `elapsed_ms` moves.
    synthetic_bundle(&a, 12, b"the same bytes");
    synthetic_bundle(&b, 987, b"the same bytes");

    let fa = scratch.join("fa");
    let fb = scratch.join("fb");
    run_differ(
        py,
        &["save", &a.to_string_lossy(), "--out", &fa.to_string_lossy()],
    );
    run_differ(
        py,
        &["save", &b.to_string_lossy(), "--out", &fb.to_string_lossy()],
    );
    let same = run_differ(
        py,
        &[
            "diff",
            &fa.to_string_lossy(),
            &fb.to_string_lossy(),
            "--limit",
            "0",
        ],
    );
    assert_eq!(
        same["identical"],
        serde_json::Value::Bool(true),
        "a volatile-only difference must compare identical: {same}"
    );

    // Now a real content change, which the differ must catch and name.
    std::fs::write(b.join("game/data.bin"), b"changed bytes").expect("mutate");
    let fb2 = scratch.join("fb2");
    run_differ(
        py,
        &[
            "save",
            &b.to_string_lossy(),
            "--out",
            &fb2.to_string_lossy(),
        ],
    );
    let moved = run_differ(
        py,
        &[
            "diff",
            &fa.to_string_lossy(),
            &fb2.to_string_lossy(),
            "--limit",
            "0",
        ],
    );
    assert_eq!(
        moved["identical"],
        serde_json::Value::Bool(false),
        "a content change must not compare identical: {moved}"
    );
    let changed: Vec<&str> = moved["changed"]
        .as_array()
        .expect("a changed array")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        changed.contains(&"game/data.bin"),
        "the changed file must be named: {changed:?}"
    );
}
