//! Shared, program-free scratch-directory test fixtures.
//!
//! This is **test support**, not part of the scratch-directory API the shipped
//! programs rely on. It holds the file/link/cache-path helpers that need no
//! program's types — the ones `girsync` and the repair binary used to keep as
//! byte-identical copies in their own `tests/` directories. Each tool
//! reaches them through a thin `tests/common/mod.rs` re-export, so every call
//! site (`common::helper(..)`, `use common::*`, and the two exported macros)
//! keeps working unchanged.
//!
//! The girsync-coupled half of the old module (the option/cache/planner
//! builders) now lives in `girsync-test-support`, which depends on girsync.
//! Keeping it out of this crate is the point: `girpr-tempdir` stays a
//! girsync-free leaf, so a program that does not otherwise depend on girsync no
//! longer inherits it just for a scratch directory.
//!
//! Every helper's behaviour and signature is preserved from the original
//! shared file. In particular the scratch trees are still made through this
//! crate's [`TempDir`], so the naming and cleanup policy is the one described
//! in the crate docs.

#![allow(dead_code)]
// each test binary used only a subset of these helpers
// These are test fixtures: panicking on a broken fixture is the point. Keep the
// crate-level lint gate (which exists for code a user runs) out of this module.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

// The scratch-directory helper this crate already owns, so the tree a test
// writes into is named and removed exactly the way it is everywhere else in
// the workspace.
pub use crate::TempDir;

/// The prefix every scratch directory in this suite carries: it says which
/// suite leaked a directory if one survives a crash.
pub const TEMP_PREFIX: &str = "girsync";

/// The console's records, with the colour taken out.
///
/// `tracing`'s human format colours the level and the target separately, and
/// the escape sequences land *between* them: the text is `DEBUG`, then an
/// escape, then the target. A substring that spans one is not a substring at
/// all — and an assertion that a coloured string does *not* contain one passes
/// for the wrong reason, which is worse than no assertion. The escape grammar
/// belongs to `strip-ansi-escapes`; callers only need the plain text.
pub fn strip_ansi(s: &str) -> String {
    strip_ansi_escapes::strip_str(s)
}

/// A fresh, uniquely named scratch directory carrying the caller's prefix and
/// tag, removed when the returned guard drops.
///
/// The prefix is supplied by each caller so a leftover still says which suite
/// leaked it. `cargo nextest run` gives every test its own process, and two
/// suites may run at once, so the name must be random rather than fixed; the
/// naming and cleanup policy is the one `girpr-tempdir` documents.
///
/// This is the one scratch-directory construction shared by the test suites;
/// each suite keeps a thin wrapper that pins its own prefix.
pub fn temp_dir(prefix: &str, tag: &str) -> TempDir {
    TempDir::new(prefix, tag)
}

/// Isolated temp directory per test, so parallel `cargo nextest run` workers
/// never share a cache file.
///
/// The tree is named so nothing can collide with it and removed when the
/// guard drops; see `girpr-tempdir` for why each part of the name is there.
pub fn temp_root(tag: &str) -> TempDir {
    temp_dir(TEMP_PREFIX, tag)
}

pub fn wfile(root: &Path, rel: &str, bytes: &[u8]) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&p, bytes).unwrap();
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------
//
// Tests that need a link call these; a platform that refuses the creation
// (Windows without developer mode refuses `symlink_file` and `symlink_dir`) gets
// an `Err` and the test skips with the OS message. A directory link has a
// fallback that needs no privilege - a junction - because that is the shape a
// game tree on Windows is most likely to contain anyway.

/// Create a link to a file.
pub fn file_link(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "no link API",
        ))
    }
}

/// How a refused directory symlink falls back to a junction on Windows.
///
/// Both mechanisms create the same kind of directory reparse point — the walk
/// and the deletion guard treat it as a link either way — but they reach it
/// differently, and a caller may need either one. The choice is a parameter,
/// never a replacement: on a host that refuses both, the original symlink error
/// stays as the context of the junction error so the caller can say why it
/// skipped.
#[derive(Clone, Copy, Debug)]
pub enum JunctionFallback {
    /// Create the reparse point through the `junction` crate, with no shell.
    Crate,
    /// Create it through `cmd /C mklink /J`, with native separators (the `cmd`
    /// builtin reads a forward slash as a switch).
    Mklink,
}

/// Create a link to a directory, falling back through the `junction` crate on
/// Windows. Kept as the default so every existing `dir_link(..)` call site
/// keeps its mechanism and its error wording.
pub fn dir_link(target: &Path, link: &Path) -> std::io::Result<()> {
    dir_link_with(target, link, JunctionFallback::Crate)
}

/// [`dir_link`] with the fallback strategy supplied by the caller.
pub fn dir_link_with(
    target: &Path,
    link: &Path,
    fallback: JunctionFallback,
) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let _ = fallback;
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        let first = match std::os::windows::fs::symlink_dir(target, link) {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        match fallback {
            JunctionFallback::Crate => junction::create(target, link).map_err(|e| {
                std::io::Error::new(
                    first.kind(),
                    format!("{first}; junction fallback failed: {e}"),
                )
            }),
            JunctionFallback::Mklink => {
                let native = |p: &Path| {
                    std::path::PathBuf::from(girpr_fs_names::native_separator(
                        &p.to_string_lossy(),
                        true,
                    ))
                };
                let created = std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(native(link))
                    .arg(native(target))
                    .output();
                match created {
                    Ok(out) if out.status.success() => Ok(()),
                    Ok(out) => Err(std::io::Error::other(format!(
                        "{first}; junction fallback failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))),
                    Err(e) => Err(std::io::Error::other(format!(
                        "{first}; junction fallback failed: {e}"
                    ))),
                }
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link, fallback);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "no link API",
        ))
    }
}

/// Skip the calling test, with the reason, when the platform refused the link.
///
/// A macro rather than a helper so the `return` belongs to the test. A silent
/// skip is not acceptable: the point of the link cases is to pin behaviour, and
/// a run that quietly covered nothing would read as coverage.
#[macro_export]
macro_rules! skip_if_no_link {
    ($what:expr, $res:expr) => {
        match $res {
            Ok(()) => {}
            Err(e) => {
                eprintln!("skip: this platform refused a {} link: {e}", $what);
                return;
            }
        }
    };
}

/// True when `dir`'s filesystem tells `CaseProbe` and `caseprobe` apart.
///
/// The probe is created and removed, so the answer describes the scratch tree
/// the caller is about to use rather than the platform in the abstract: a
/// Windows host may be case-sensitive per directory, and a mounted volume may
/// differ from the system drive.
pub fn is_case_sensitive(dir: &Path) -> bool {
    let probe = dir.join("CaseProbe");
    std::fs::write(&probe, b"x").unwrap();
    let insensitive = dir.join("caseprobe").exists();
    std::fs::remove_file(&probe).unwrap();
    !insensitive
}

/// Skip the calling test when the filesystem pairs `CaseProbe` with
/// `caseprobe`.
///
/// A case-only rename is a different question on an insensitive filesystem: the
/// old spelling still resolves after the rename was planned, so the parity this
/// pins cannot be observed. Like `skip_if_no_link!`, the skip says why, because
/// a silent pass would read as coverage it never had.
#[macro_export]
macro_rules! skip_if_case_insensitive {
    ($dir:expr) => {
        if !$crate::test_support::is_case_sensitive($dir) {
            eprintln!("skip: this filesystem pairs `CaseProbe` with `caseprobe`");
            return;
        }
    };
}

/// True when `path` is itself a link or junction: the test-side mirror of
/// `girsync::link::try_is_link`. The reparse attribute alone is not enough on
/// Windows (cloud placeholders and other non-redirecting tags carry it), so the
/// tag is confirmed through std's name-surrogate test or `read_link`; this form
/// is infallible because every caller is an assertion, not a destructive guard.
pub fn is_link(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        match std::fs::symlink_metadata(path) {
            Ok(md) => {
                md.file_type().is_symlink()
                    || (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                        && std::fs::read_link(path).is_ok())
            }
            Err(_) => false,
        }
    }
    #[cfg(not(windows))]
    {
        path.is_symlink()
    }
}

pub fn rfile(root: &Path, rel: &str) -> Vec<u8> {
    std::fs::read(root.join(rel)).unwrap()
}

// ---------------------------------------------------------------------------
// Game-tree file helpers
// ---------------------------------------------------------------------------
//
// The product's integration suite used to keep these two in its own
// `tests/common`. They are host-relative file mechanics with no product logic:
// fixture paths are written with `/` on every host, and a missing parent is
// created so a fixture can describe a nested tree without pre-creating it.
// Both are copied verbatim so call sites behave exactly as before; each suite
// reaches them through a re-export shim in its own `tests/common`.

/// Write `bytes` to `root/rel`, treating `/` in `rel` as the host separator and
/// creating any missing parent directories.
pub fn write_game_file(root: &Path, rel: &str, bytes: &[u8]) {
    let rel_fs = girpr_fs_names::native_separator(rel, true);
    let p = root.join(rel_fs);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    std::fs::write(&p, bytes).expect("write game file");
}

/// Read `root/rel`, treating `/` in `rel` as the host separator.
pub fn read_game_file(root: &Path, rel: &str) -> Option<Vec<u8>> {
    let rel_fs = girpr_fs_names::native_separator(rel, true);
    std::fs::read(root.join(rel_fs)).ok()
}

/// Actual directory entry names, keeping only those the caller accepts.
///
/// Path existence cannot answer casing questions on a case-insensitive
/// filesystem: `data.txt` and `Data.txt` resolve to the same entry there. The
/// predicate is a parameter because suites disagree about what to keep: some
/// drop their own tool state, while the atomic-write, config, and repair
/// fixtures keep every entry so they can assert that no temp file outlives a
/// publish. Callers that only need the sorted names pass `|_| true`.
pub fn entry_names_with(dir: &Path, keep: impl Fn(&str) -> bool) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| keep(n))
        .collect();
    names.sort();
    names
}

/// Pin `path`'s mtime to `stamp`, so a test never depends on how a write
/// advances a coarse filesystem's clock.
pub fn set_mtime(path: &Path, stamp: std::time::SystemTime) {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
}

/// Pin `target`'s mtime to `source`'s, so two identical-content files compare
/// equal (compare treats size+mtime+hash as identity).
pub fn sync_mtime(source: &Path, target: &Path) {
    let mtime = std::fs::metadata(source).unwrap().modified().unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(target)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
}

// ---------------------------------------------------------------------------
// The environment a spawned binary under test gets
// ---------------------------------------------------------------------------

/// The parent variables a spawned binary under test inherits.
///
/// `PATH` and `SystemRoot` are process-spawn mechanics, not program inputs:
/// the child is launched by absolute path, but helper lookups and OS loaders
/// still consult them. The three `*_TEST_*` names are the test runner's own
/// hooks (`.config/nextest-test-env`): they reach spawned suites deliberately,
/// because the suites that spawn binaries may not lower their own fsyncs the
/// way an in-process suite injects hooks. Everything else — endpoint
/// overrides, log-file variables, `RUST_LOG`, any other shell export — stays
/// behind: a shell that exported one must not change what a spawned binary's
/// run does. A case that needs such a variable names it as a pin instead.
const SPAWN_FORWARDED: &[&str] = &[
    "PATH",
    "SystemRoot",
    "GIRPR_TEST_NO_FSYNC",
    "GIRSYNC_TEST_DURABILITY",
    "GIRSYNC_TEST_NO_FSYNC",
];

/// The environment for a spawned binary under test: the forwarded parent
/// variables ([`SPAWN_FORWARDED`]) plus `pins`, which replace any forwarded
/// variable they name. Nothing else from `parent` survives.
///
/// Pure, so the forwarding rule is pinned against a synthetic parent rather
/// than against whatever shell happened to launch the test runner — under
/// either runner the parent is the runner's own environment, which is
/// exactly what must not leak through.
pub fn cleared_spawn_envs<I>(
    parent: I,
    pins: &[(&str, &str)],
) -> Vec<(std::ffi::OsString, std::ffi::OsString)>
where
    I: IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
{
    let forwarded = |name: &std::ffi::OsStr| {
        name.to_str()
            .is_some_and(|n| SPAWN_FORWARDED.iter().any(|f| f.eq_ignore_ascii_case(n)))
    };
    let mut out: Vec<(std::ffi::OsString, std::ffi::OsString)> =
        parent.into_iter().filter(|(k, _)| forwarded(k)).collect();
    for (key, value) in pins {
        out.retain(|(k, _)| !k.to_string_lossy().eq_ignore_ascii_case(key));
        out.push((
            std::ffi::OsString::from(*key),
            std::ffi::OsString::from(*value),
        ));
    }
    out
}

/// Clear `cmd`'s environment and refill it with [`cleared_spawn_envs`] over
/// this process's environment — the `std::process::Command` form of the
/// rule. A caller with a `tokio` command applies the same vector itself.
pub fn clear_spawn_env(cmd: &mut std::process::Command, pins: &[(&str, &str)]) {
    cmd.env_clear();
    for (key, value) in cleared_spawn_envs(std::env::vars_os(), pins) {
        cmd.env(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    /// The forwarding rule, stated against a synthetic parent: spawn
    /// mechanics and the runner's test hooks survive, program inputs do not,
    /// and a pin replaces what it names instead of sitting beside it.
    #[test]
    fn cleared_spawn_envs_forward_only_spawn_mechanics_and_pins() {
        let parent = [
            ("GIRPR_HYP_BASE", "garbage-not-a-url"),
            ("GIRPR_SOPHON_BASE", "garbage-not-a-url"),
            ("GIRPR_LOG_FILE", "somewhere.log"),
            ("GIRPR_LOG_FILE_LEVEL", "error"),
            ("GIRCAP_LOG_FILE", "somewhere.log"),
            ("GIRSYNC_LOG_FILE_LEVEL", "error"),
            ("GIRSYNC_TEST_CACHE", "memory"),
            ("GIRSYNC_CACHE_SIZE_MIB", "4096"),
            ("RUST_LOG", "debug"),
            ("PATH", "/usr/bin"),
            ("SystemRoot", r"C:\Windows"),
            ("GIRPR_TEST_NO_FSYNC", "1"),
            ("GIRSYNC_TEST_DURABILITY", "none"),
            ("GIRSYNC_TEST_NO_FSYNC", "1"),
            ("SOME_SHELL_EXPORT", "1"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect::<Vec<_>>();

        let got = cleared_spawn_envs(parent.clone(), &[("RUST_LOG", "warn")]);
        assert_eq!(
            got,
            vec![
                (OsString::from("PATH"), OsString::from("/usr/bin")),
                (OsString::from("SystemRoot"), OsString::from(r"C:\Windows")),
                (OsString::from("GIRPR_TEST_NO_FSYNC"), OsString::from("1")),
                (
                    OsString::from("GIRSYNC_TEST_DURABILITY"),
                    OsString::from("none")
                ),
                (OsString::from("GIRSYNC_TEST_NO_FSYNC"), OsString::from("1")),
                (OsString::from("RUST_LOG"), OsString::from("warn")),
            ],
            "only spawn mechanics and the runner's hooks are forwarded; \
             every program input stays behind unless a case pins it"
        );

        // A pin that names a forwarded variable replaces it, in place of a
        // second entry the child would resolve unpredictably.
        let got = cleared_spawn_envs(parent, &[("path", "/pinned")]);
        let paths: Vec<&OsString> = got
            .iter()
            .filter(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case("PATH"))
            .map(|(k, _)| k)
            .collect();
        assert_eq!(paths.len(), 1, "one PATH entry, got {got:?}");
        assert!(
            got.iter().any(|(k, v)| {
                k.to_string_lossy().eq_ignore_ascii_case("PATH") && v == "/pinned"
            }),
            "the pin wins over the forwarded parent value: {got:?}"
        );
    }
}
