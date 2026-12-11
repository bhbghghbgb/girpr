//! A local mock of the whole API surface, built by the test.
//!
//! No dependency, no fixture file, and nothing borrowed from the
//! repair binary's own mock: the synthetic manifests, the chunk bodies, the
//! `getBuild` bodies and the four HYP bodies are all *constructed here*,
//! from a [`World`] the test writes. That is the point — a fixture file checked
//! into the tree is a fixture that can only test what it happened to contain,
//! and a mock that shares code with the code under test is a mock that agrees
//! with a bug.
//!
//! ## Why axum serves the mock
//!
//! The mock is the one place where "serve whatever bytes the world says" has to
//! be *obviously* correct, but that is a property of the `World`/`Table` the
//! test builds, not of the wire protocol. `axum` owns the listener, HTTP/1.1
//! parsing, keep-alive, routing and header writing; this module owns only the
//! reply policy (`respond`, `no_such_key`, the fail-once table) that the
//! in-memory `HttpTransport` seam shares byte-for-byte. The listener binds
//! `127.0.0.1:0`, so the no-network property below still holds by construction.
//!
//! ## The bases
//!
//! One listener serves all three families, under different path prefixes:
//!
//! | prefix   | what it answers                                    |
//! |----------|----------------------------------------------------|
//! | `/hyp`   | the four HYP endpoints                             |
//! | `/sophon`| `getBuild`                                          |
//! | `/cdn`   | manifest archives and chunk blobs                  |
//!
//! All three live on `127.0.0.1` with an ephemeral port, so **no test can reach
//! the network even by accident** — there is nothing else to reach. That is the
//! property the suite asserts, so it is enforced by construction rather than by
//! remembering to pass `--hyp-base`.
//!
//! ## Why a library, not an inlined `tests/common` module
//!
//! nextest runs one process per test and skips doctests, so a helper inlined
//! with `mod common;` is compiled into every integration binary. This crate is
//! a public library surface reached through the thin `tests/common/mod.rs`
//! shim: the mock, the world builders and the shared-bundle publisher compile
//! once. It depends on gircap's own public seams (a test-only inversion) and on
//! nothing from the repair binary, so the independence rule in
//! `docs/00-spec.md` §2 still holds.

#![allow(dead_code)]

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fs2::FileExt;
use gircap::http::HttpTransport;
use girpr_tempdir::TempDir;

mod dispatch;
mod json;
mod server;
mod world;

pub use dispatch::{Dispatch, block_on, dispatch, dispatch_with};
pub use json::J;
pub use server::{Mock, Recorded};
pub use world::{Archive, Blob, Build, DEGENERATE_PATH, File, World, blob, minimal_bundle};

// ------------------------------------------------- the shared read-only bundle

/// The one capture variant, shared by every suite that reads "a document from
/// the default bundle".
///
/// The non-default variants this used to carry existed only to make a single
/// number different (a lower gzip threshold, a raised decompression ceiling).
/// Those numbers are now pinned by in-process unit tests that call the exact
/// production functions — `manifest::dump::write` for the gzip decision and
/// `emit::index::build_manifest` for the ceiling field — so a full second and
/// third capture can no longer earn their cost. One tree is captured once for
/// the whole suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BundleVariant {
    /// `World::all_shapes()` with no extra flags.
    Default,
}

impl BundleVariant {
    fn key(self) -> &'static str {
        match self {
            BundleVariant::Default => "default",
        }
    }

    fn extra(self) -> &'static [&'static str] {
        match self {
            BundleVariant::Default => &[],
        }
    }
}

/// 64-bit FNV-1a over a sequence of bytes, enough to key a temp directory on.
/// Only change detection matters here, not cryptographic use. `fnv` owns the
/// offset, prime and byte order; which bytes are hashed stays local.
fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    use std::hash::Hasher;
    let mut hasher = fnv::FnvHasher::default();
    for byte in bytes {
        hasher.write(&[byte]);
    }
    hasher.finish()
}

/// Resolve `.` and `..` in `path` lexically, without touching the filesystem.
///
/// The dependency walk joins relative `path =` values onto manifest
/// directories, so the same crate is reached as e.g. `crates/log` from one
/// manifest and `../log` from another. Lexical normalisation collapses those
/// spellings to one directory identity, which is what makes every test
/// process agree on the input set — and therefore on the key.
fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Whether a `Cargo.toml` section header names a (non-dev) dependency table.
///
/// `[dev-dependencies]` is excluded on purpose: a dev-only crate never
/// reaches the capture code that writes the bundle, so hashing it would
/// rebuild bundles for changes that cannot affect their bytes.
fn is_dependency_section(section: &str) -> bool {
    (section == "dependencies"
        || section == "build-dependencies"
        || section.ends_with(".dependencies")
        || section.ends_with(".build-dependencies"))
        && !section.contains("dev-dependencies")
}

/// The `path =` values in one manifest's dependency sections, as written.
///
/// The manifests in this workspace spell path dependencies on the line that
/// names the crate (`leaf = { path = "../leaf" }`), which is all this scan
/// needs: it follows the line, not a full TOML parse. A multi-line entry
/// would be missed here and then caught by the real-tree pin test below,
/// which names the crates the walk must reach.
fn manifest_path_dependencies(manifest_dir: &Path) -> Vec<PathBuf> {
    let manifest = manifest_dir.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|e| panic!("read {}: {e}", manifest.display()));
    let mut in_dependencies = false;
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_dependencies = is_dependency_section(section.trim());
            continue;
        }
        if !in_dependencies || line.starts_with('#') {
            continue;
        }
        // The crate name itself may contain `path` (`girpr-util-path`), so
        // scan occurrences until one is the key: `path` then `=` then a
        // quoted value.
        let mut search_from = 0;
        let mut value_found = None;
        while let Some(eq) = line[search_from..].find("path") {
            let after_key = &line[search_from + eq + "path".len()..];
            let after_key = after_key.trim_start();
            if let Some(value) = after_key
                .strip_prefix('=')
                .map(str::trim_start)
                .and_then(|v| v.strip_prefix('"'))
                .and_then(|v| v.split_once('"'))
                .map(|(v, _)| v)
            {
                value_found = Some(value);
                break;
            }
            search_from += eq + "path".len();
        }
        let Some(value) = value_found else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        out.push(manifest_dir.join(value));
    }
    out
}

/// Every crate directory whose bytes can reach the shared bundle, starting
/// from `starts` and following path dependencies transitively.
///
/// The bundle is written by the capture code, which is linked from the
/// capture crate, its HTTP and hash crates, and the shared leaves below
/// them — plus this fixture crate, whose world the capture is taken
/// against. Discovery follows the manifests themselves rather than a
/// hand-kept list, so adding a leaf to the capture graph widens the key
/// automatically instead of silently leaving the new crate unhashed.
fn input_crate_dirs(starts: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    let mut stack: Vec<PathBuf> = starts.iter().map(|d| normalize_path(d)).collect();
    while let Some(dir) = stack.pop() {
        if !seen.insert(dir.clone()) {
            continue;
        }
        for dep in manifest_path_dependencies(&dir) {
            stack.push(normalize_path(&dep));
        }
    }
    seen.into_iter().collect()
}

/// The files of one crate that can affect compiled behaviour: everything
/// under `src/`, the build script, any `.proto` schema a build script
/// compiles, and the manifest itself.
///
/// Test and example trees are excluded — they are not compiled into the
/// bundle — as are nested crates under this crate's directory, which enter
/// the key as their own entries when the walk reaches them as dependencies.
fn crate_input_files(crate_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(crate_dir.join("src"))
        .sort_by_file_name()
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry.file_type().is_file() {
            files.push(entry.into_path());
        }
    }
    for name in ["Cargo.toml", "build.rs"] {
        let file = crate_dir.join(name);
        if file.is_file() {
            files.push(file);
        }
    }
    // Schemas a build script compiles (the Sophon wire types are generated
    // from a vendored `.proto`) reach the bundle exactly as source does.
    fn is_nested_crate(dir: &Path, root: &Path) -> bool {
        dir != root && dir.join("Cargo.toml").is_file()
    }
    for entry in walkdir::WalkDir::new(crate_dir)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            if !e.file_type().is_dir() || e.depth() == 0 {
                return true;
            }
            let name = e.file_name().to_string_lossy();
            name != "tests" && name != "target" && !is_nested_crate(e.path(), crate_dir)
        })
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if entry.file_type().is_file() && path.extension().is_some_and(|e| e == "proto") {
            files.push(path.to_path_buf());
        }
    }
    files.sort();
    files.dedup();
    files
}

/// Fingerprint of the input crates in `dirs`, keyed by path relative to
/// `base` and content.
///
/// The shared bundle is a capture of the current product code, so a change
/// to anything that reaches what `capture` writes must invalidate it even
/// when the test-side world is untouched. Paths are sorted so the hash
/// never depends on directory iteration order, and the bytes come from the
/// one source tree every process reads — the bundle is published under a
/// cross-process file lock, so all processes must agree on the key.
///
/// The workspace-root files are hashed first: the root manifest declares the
/// inherited registry requirements, the lockfile pins the exact registry
/// versions those requirements resolved to, and the toolchain file pins the
/// compiler. A bump confined to the lockfile (no path crate's manifest
/// changes) can still change the bytes `capture` writes, so it must change
/// the key exactly as a path-crate edit does. Absent files are skipped, so
/// a tree without them hashes on its crates alone.
fn inputs_key(base: &Path, dirs: &[PathBuf]) -> u64 {
    use std::hash::Hasher;
    let mut hasher = fnv::FnvHasher::default();
    for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"] {
        let file = base.join(name);
        if let Ok(content) = std::fs::read(&file) {
            hasher.write(name.as_bytes());
            hasher.write(&[0]);
            hasher.write(&content);
            hasher.write(&[0]);
        }
    }
    for dir in dirs {
        for file in crate_input_files(dir) {
            let rel = file.strip_prefix(base).unwrap_or(&file);
            hasher.write(rel.to_string_lossy().as_bytes());
            hasher.write(&[0]); // separator so path bytes cannot blend into content
            let content =
                std::fs::read(&file).unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
            hasher.write(&content);
            hasher.write(&[0]);
        }
    }
    hasher.finish()
}

/// The workspace root: the first ancestor of `start` whose manifest
/// declares a workspace.
fn workspace_root(start: &Path) -> PathBuf {
    let mut dir = Some(start);
    while let Some(current) = dir {
        let manifest = current.join("Cargo.toml");
        if let Ok(text) = std::fs::read_to_string(&manifest)
            && text
                .lines()
                .map(str::trim)
                .any(|l| l == "[workspace]" || l.starts_with("[workspace."))
        {
            return current.to_path_buf();
        }
        dir = current.parent();
    }
    panic!("no workspace manifest above {}", start.display());
}

/// A stable key for the tree a variant is built from.
///
/// Two fingerprints are folded in. The first is over this library's source,
/// which is where [`World::all_shapes`] lives: if the world changes (a chunk shrinks, a file is
/// added) the bundle is rebuilt rather than reusing a capture of the old world —
/// a stale bundle is self-consistent, so `verify` would not notice it and only
/// the assertions that assume the current world would silently drift. The
/// second is over every input crate the capture is linked from — the
/// capture crate, its HTTP and hash crates, and each shared leaf in the
/// path-dependency closure, manifests and build scripts included — so a
/// change to what `capture` writes invalidates the bundle even when the
/// world is untouched. The format byte lets a future change to this fixture
/// force a rebuild without touching either source.
fn bundle_source_key() -> String {
    // The format byte is part of the source key: a bundle published under an
    // older fixture layout or fingerprint rule is rebuilt, not reused.
    const FORMAT: u32 = 6;
    let support_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    // This crate sits at `tools/capture/test-support`; the capture package root
    // is its parent. Deriving it here keeps the key identical in every test
    // process regardless of which binary reached the shim.
    let capture_dir = support_dir
        .parent()
        .expect("test-support crate sits under tools/capture");
    let world = fnv1a(
        std::fs::read(support_dir.join("src/lib.rs"))
            .expect("read the shared fixture's own source"),
    );
    let base = workspace_root(support_dir);
    let dirs = input_crate_dirs(&[capture_dir.to_path_buf(), support_dir.to_path_buf()]);
    let inputs = inputs_key(&base, &dirs);
    format!("{FORMAT}-{world:016x}-{inputs:016x}")
}

/// A path into one capture written to a stable location on disk and shared by
/// every test that asks for the same [`BundleVariant`].
///
/// `cargo nextest` runs each test in its own process, so a process-global
/// `OnceLock` cannot share a capture: the processes never coexist. The sharing
/// is therefore on disk. Whichever process takes a file lock first performs
/// the one capture and publishes the finished tree by rename; every other
/// process blocks on the same lock, sees a complete tree, and reads it. Under
/// `cargo test` (one process, many threads) the same lock still serialises the
/// first build, so both runners are race-free.
///
/// The tree is **read-only by contract**: no test writes into it. A test that
/// must change a document copies the tree into its own scratch first. It is
/// kept under [`girpr_tempdir::root`] so a leftover from a killed run is
/// recognisable as this project's, and it is reused across runs rather than
/// deleted on drop — removal is what would race with a process still
/// reading it.
///
/// The returned handle holds a **shared lock** on the revision's lock file
/// for as long as it lives. That is what bounds the cache safely: a stale
/// revision is reclaimed only by taking its lock exclusively, which a live
/// reader's shared lock refuses, so reclamation can never delete the tree
/// a parallel test process is reading (see `sweep_stale_bundles`). The
/// lock file itself is never removed, so the lock a handle holds is always
/// the one reachable by pathname.
pub struct SharedBundle {
    bundle: PathBuf,
    /// The shared lock held for this revision; released when the handle drops.
    #[allow(dead_code)]
    lock: std::fs::File,
}

impl Deref for SharedBundle {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.bundle
    }
}

impl AsRef<Path> for SharedBundle {
    fn as_ref(&self) -> &Path {
        &self.bundle
    }
}

/// Every shared-bundle tree and lock file lives directly under the temp
/// root, named by this prefix plus its key.
const SHARED_BUNDLE_PREFIX: &str = "gircap-shared-";

/// How many stale sibling revisions survive a sweep besides the current
/// one. Keeping the newest few bounds the cache at this many trees per
/// variant plus the current one, and gives a still-running older binary —
/// which predates readers holding shared locks — a grace set no sweep
/// touches even before the lock check.
const STALE_SIBLINGS_KEPT: usize = 2;

/// Whether the tree at `dir` is a finished capture: `checksums.json` is
/// written in close-out, after every other document and after the tree is
/// assembled, so its presence beside the manifest means the capture
/// finished. A tree with a manifest but no checksums is one a builder died
/// halfway through.
fn bundle_complete(dir: &Path) -> bool {
    dir.join("MANIFEST.json").is_file() && dir.join("verify/checksums.json").is_file()
}

/// Whether `dir` is this cache's own tree — a non-symlink directory directly
/// under `root` whose name is `key`.
///
/// The paths this cache removes are built from the root and a key derived
/// from the variant and the source fingerprint, so a path without exactly
/// that shape is not this cache's to remove.
fn is_cache_tree(root: &Path, key: &str, dir: &Path) -> bool {
    dir.parent() == Some(root)
        && dir.file_name().is_some_and(|n| n == key)
        && key.starts_with(SHARED_BUNDLE_PREFIX)
        && std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_dir())
}

/// Prove `dir` is this cache's own tree before anything deletes it.
///
/// Refusing loudly here is what keeps a future path-computation mistake on
/// the publisher's own revision from deleting some other tree that happens
/// to sit where the cache expected its own. The sweep uses the predicate
/// instead: a sibling that vanished or changed shape since the scan is
/// simply skipped there, never a reason to fail the caller whose entry
/// triggered the sweep.
fn assert_cache_tree(root: &Path, key: &str, dir: &Path) {
    assert!(
        is_cache_tree(root, key, dir),
        "refusing to remove {}: not a shared-bundle tree of this cache under {}",
        dir.display(),
        root.display()
    );
}

/// Which of `candidates` are stale: all but the `keep` newest by
/// modification time, with the name as a deterministic tie-break. An
/// unreadable mtime sorts oldest, so an unmeasurable revision is reclaimed
/// before a measurably recent one.
fn stale_siblings(
    candidates: &[(String, Option<std::time::SystemTime>)],
    keep: usize,
) -> Vec<String> {
    let mut sorted: Vec<&(String, Option<std::time::SystemTime>)> = candidates.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    sorted
        .into_iter()
        .skip(keep)
        .map(|(name, _)| name.clone())
        .collect()
}

/// Open `lock` (which this process does not create) and take its exclusive
/// lock without blocking. `Some(guard)` only when nobody holds the lock in
/// either mode: no publisher holds it exclusively, and no live reader
/// holds it shared — those two facts are the whole safety argument for
/// deleting the tree the lock belongs to.
fn try_lock_unused(lock: &Path) -> Option<std::fs::File> {
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)
        .ok()?;
    guard.try_lock_exclusive().ok()?;
    Some(guard)
}

/// Reclaim stale shared-bundle revisions under `root`, keeping
/// `current_key` and the newest [`STALE_SIBLINGS_KEPT`] siblings.
///
/// Concurrency: `cargo nextest` runs test processes in parallel, and a
/// sweep must never delete a tree another process is using. A revision is
/// removed only while this process holds its lock **exclusively** (see
/// [`try_lock_unused`]): a publisher holds that lock exclusively while
/// building, and every returned [`SharedBundle`] holds it shared while its
/// owner may still read, so either holder makes the try-lock fail and the
/// revision survives. A process that has opened a revision's lock file but
/// not yet locked it is not harmed either — it re-checks completeness
/// under the lock it then takes and rebuilds what the sweep removed.
///
/// Lock files are never removed, not even when their tree is reclaimed or
/// already gone. Unlinking one strands a holder that opened it but has not
/// locked yet on an unlinked inode: it then takes its lock unopposed while
/// the next opener creates a fresh inode at the pathname and takes that
/// one, and two publishers for one revision collide on the publish rename.
/// Keeping every lock file costs one empty file per revision ever
/// published, which is the litter that keeps the pathname lock the only
/// lock there is.
///
/// A directory with no lock file never enters the ranking either. It is a
/// builder's staging tree, possibly live in another process, or a tree
/// published by a holder of an unlinked lock, which a returned handle may
/// still be reading — reclaiming it by pathname, however old it looks,
/// could delete the tree under that reader. A publication creates its
/// lock file before the rename and the sweep never removes it, so a
/// lockless tree is left for the manual cleanup of the shared temp root
/// once no run is live.
fn sweep_stale_bundles(root: &Path, current_key: &str) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut candidates: Vec<(String, Option<std::time::SystemTime>)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Lock files are permanent (see above) and are not revisions.
        if name.ends_with(".lock") {
            continue;
        }
        if !name.starts_with(SHARED_BUNDLE_PREFIX) || name == current_key {
            continue;
        }
        // A directory with no lock file is not a published revision and
        // never enters the ranking (see above).
        let lock = root.join(format!("{name}.lock"));
        if std::fs::symlink_metadata(&lock).is_err() {
            continue;
        }
        let modified = std::fs::symlink_metadata(entry.path())
            .ok()
            .filter(|m| m.file_type().is_dir())
            .and_then(|m| m.modified().ok());
        if modified.is_some() {
            candidates.push((name, modified));
        }
    }

    for name in stale_siblings(&candidates, STALE_SIBLINGS_KEPT) {
        let lock = root.join(format!("{name}.lock"));
        let Some(guard) = try_lock_unused(&lock) else {
            continue;
        };
        let dir = root.join(&name);
        // Another sweeper may have reclaimed this sibling between the scan
        // and the lock, or the path may have changed shape entirely: skip
        // it rather than fail a caller that only wanted its own bundle.
        if !is_cache_tree(root, &name, &dir) {
            continue;
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = guard.unlock();
    }
}

/// Return the on-disk bundle for `variant`, capturing it first if nobody has.
///
/// The tree has the same shape as any default capture against
/// [`World::all_shapes`], so every assertion that reads a document from a
/// capture applies to it unchanged.
///
/// The returned handle holds the revision's lock **shared** until it
/// drops, which is what lets `sweep_stale_bundles` bound the cache
/// without ever deleting a tree a parallel process is still reading.
pub fn shared_bundle(variant: BundleVariant) -> SharedBundle {
    let key = format!("gircap-shared-{}-{}", variant.key(), bundle_source_key());
    let root = girpr_tempdir::root();
    std::fs::create_dir_all(&root).expect("create the shared fixture root");
    let dir = root.join(&key);
    let lock = root.join(format!("{key}.lock"));

    sweep_stale_bundles(&root, &key);

    // Re-loop until this process holds the tree under a lock while it is
    // complete. Two seats: the publisher's, held exclusively while a
    // missing or half-built tree is (re)captured and published; and the
    // reader's, held shared for the returned handle's lifetime. The
    // hand-off between them re-checks completeness, because a sweep may
    // reclaim the tree in the gap — a reclaimed tree is simply rebuilt.
    loop {
        // A lock file is only a handle to lock; its bytes are never read or
        // written. `truncate(false)` is explicit so reopening never disturbs
        // a process that already holds the lock.
        let guard = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&lock)
            .unwrap_or_else(|e| panic!("open {}: {e}", lock.display()));

        if guard.try_lock_exclusive().is_ok() {
            if !bundle_complete(&dir) {
                if std::fs::symlink_metadata(&dir).is_ok() {
                    // No reader can hold this revision — this process holds
                    // its lock exclusively — and the path is provably this
                    // cache's own before anything is removed.
                    assert_cache_tree(&root, &key, &dir);
                    std::fs::remove_dir_all(&dir)
                        .unwrap_or_else(|e| panic!("clear {}: {e}", dir.display()));
                }
                let staging = TempDir::new("gircap-shared", variant.key());
                let out = staging.join("artifacts");
                let mock = Mock::in_memory(World::all_shapes());
                let out_arg = out.to_string_lossy().into_owned();
                let mut argv: Vec<String> = vec![
                    "capture".into(),
                    "--out".into(),
                    out_arg,
                    "--hyp-base".into(),
                    mock.hyp_base(),
                    "--sophon-base".into(),
                    mock.sophon_base(),
                ];
                argv.extend(variant.extra().iter().map(|s| s.to_string()));
                let borrowed: Vec<&str> = argv.iter().map(|s| s.as_str()).collect();
                capture_ok(&borrowed, Some(mock.transport()));
                drop(mock);
                let built = find_bundle(&out);
                std::fs::rename(&built, &dir).unwrap_or_else(|e| {
                    panic!("publish {} to {}: {e}", built.display(), dir.display())
                });
            }
            guard
                .unlock()
                .unwrap_or_else(|e| panic!("unlock {}: {e}", lock.display()));
            guard
                .lock_shared()
                .unwrap_or_else(|e| panic!("lock {}: {e}", lock.display()));
            if bundle_complete(&dir) {
                return SharedBundle {
                    bundle: dir,
                    lock: guard,
                };
            }
            guard
                .unlock()
                .unwrap_or_else(|e| panic!("unlock {}: {e}", lock.display()));
            continue;
        }

        // Another process is publishing this revision or a reader holds it:
        // wait for a shared lock, then trust only a tree that is complete
        // under it. An incomplete tree here means the publisher died or a
        // sweep reclaimed it, so loop around and take the publisher's seat.
        guard
            .lock_shared()
            .unwrap_or_else(|e| panic!("lock {}: {e}", lock.display()));
        if bundle_complete(&dir) {
            return SharedBundle {
                bundle: dir,
                lock: guard,
            };
        }
        guard
            .unlock()
            .unwrap_or_else(|e| panic!("unlock {}: {e}", lock.display()));
    }
}

/// Run `capture` in-process and require it to succeed. Only the healthy
/// variants are built through the shared fixture, so a non-zero exit is a
/// broken fixture, not a result to interpret. The injected transport answers
/// from the fixture table; only the process boundary and the socket are gone.
fn capture_ok(args: &[&str], http: Option<Arc<dyn HttpTransport>>) {
    let d = dispatch_with(args, http);
    assert_eq!(
        d.code,
        0,
        "shared capture failed: {:?}",
        d.detail.as_deref()
    );
}

/// The one bundle under `dir`, whichever way the layout nests it.
///
/// `WalkDir` owns the traversal; `sort_by_file_name` keeps the same depth-first
/// order as the old stack walk, so the chosen bundle is deterministic.
fn find_bundle(dir: &Path) -> PathBuf {
    for entry in walkdir::WalkDir::new(dir)
        .sort_by_file_name()
        .into_iter()
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if entry.file_type().is_dir() && path.join("MANIFEST.json").is_file() {
            return path.to_path_buf();
        }
    }
    panic!("no bundle under {}", dir.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("create dirs");
        std::fs::write(&path, content).expect("write fixture file");
    }

    /// A crate tree in a temp copy: a capture crate over a leaf, an `http`
    /// crate and a leaf's own `hash` leaf, plus a dev-only crate nothing
    /// shipped links. The names mirror the real layout's roles without
    /// touching the real tree.
    fn fixture_tree() -> (TempDir, PathBuf) {
        let scratch = TempDir::new("gircap-inputs-key", "tree");
        let ws = scratch.join("ws");
        write(
            &ws,
            "capture/Cargo.toml",
            "[package]\nname = \"capture\"\n[dependencies]\nleaf = { path = \"../leaf\" }\nhttp = { path = \"../http\" }\ngirpr-util-path = { path = \"../utilpath\" }\n[dev-dependencies]\ndevonly = { path = \"../devonly\" }\n",
        );
        write(&ws, "capture/src/lib.rs", "pub fn capture() {}\n");
        write(
            &ws,
            "http/Cargo.toml",
            "[package]\nname = \"http\"\n[dependencies]\n",
        );
        write(&ws, "http/src/lib.rs", "pub fn http() {}\n");
        write(
            &ws,
            "leaf/Cargo.toml",
            "[package]\nname = \"leaf\"\n[dependencies]\nhash = { path = \"../hash\" }\n",
        );
        write(&ws, "leaf/src/lib.rs", "pub fn leaf() {}\n");
        write(&ws, "leaf/build.rs", "fn main() {}\n");
        write(&ws, "leaf/schema.proto", "syntax = \"proto3\";\n");
        write(
            &ws,
            "hash/Cargo.toml",
            "[package]\nname = \"hash\"\n[dependencies]\n",
        );
        write(&ws, "hash/src/lib.rs", "pub fn hash() {}\n");
        write(
            &ws,
            "utilpath/Cargo.toml",
            "[package]\nname = \"util-path\"\n[dependencies]\n",
        );
        write(&ws, "utilpath/src/lib.rs", "pub fn util_path() {}\n");
        write(
            &ws,
            "devonly/Cargo.toml",
            "[package]\nname = \"devonly\"\n[dependencies]\n",
        );
        write(&ws, "devonly/src/lib.rs", "pub fn devonly() {}\n");
        (scratch, ws)
    }

    fn key_of(ws: &Path) -> u64 {
        let dirs = input_crate_dirs(&[ws.join("capture")]);
        inputs_key(ws, &dirs)
    }

    /// The walk reaches every crate the capture is linked from — direct
    /// deps, the crate whose name contains `path`, and a leaf's own leaf —
    /// and stops at dev-only crates, whose bytes never reach a bundle.
    #[test]
    fn the_walk_reaches_the_linked_crates_and_stops_at_dev_only_ones() {
        let (_scratch, ws) = fixture_tree();
        let dirs = input_crate_dirs(&[ws.join("capture")]);
        let names: Vec<String> = dirs
            .iter()
            .filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        for expected in ["capture", "leaf", "http", "hash", "utilpath"] {
            assert!(names.iter().any(|n| n == expected), "{names:?}");
        }
        assert!(
            !names.iter().any(|n| n == "devonly"),
            "a dev-only crate is not a bundle input: {names:?}"
        );
    }

    /// Changing any linked crate — an HTTP transport crate, a digest leaf
    /// below a leaf, a build script, a schema a build script compiles, a
    /// manifest — changes the key, so the next capture is rebuilt instead
    /// of reusing a bundle the old code wrote. A change confined to a
    /// dev-only crate does not.
    #[test]
    fn a_change_in_any_linked_crate_changes_the_key() {
        let (_scratch, ws) = fixture_tree();
        let mut previous = key_of(&ws);
        for (rel, content) in [
            ("http/src/lib.rs", "pub fn http() { /* changed */ }\n"),
            ("hash/src/lib.rs", "pub fn hash() { /* changed */ }\n"),
            ("leaf/schema.proto", "syntax = \"proto3\"; // changed\n"),
            ("leaf/build.rs", "fn main() { /* changed */ }\n"),
            (
                "leaf/Cargo.toml",
                "[package]\nname = \"leaf\"\nversion = \"0\"\n[dependencies]\nhash = { path = \"../hash\" }\n",
            ),
            ("capture/src/lib.rs", "pub fn capture() { /* changed */ }\n"),
        ] {
            write(&ws, rel, content);
            let now = key_of(&ws);
            assert_ne!(now, previous, "changing {rel} must change the key");
            previous = now;
        }
        write(
            &ws,
            "devonly/src/lib.rs",
            "pub fn devonly() { /* changed */ }\n",
        );
        assert_eq!(
            key_of(&ws),
            previous,
            "a dev-only crate is not linked into the capture, so its change \
             cannot reach the bundle"
        );
    }

    /// The registry side of the closure is pinned at the workspace root: a
    /// lockfile-only bump (no path crate's manifest changes), an edit to the
    /// root manifest's inherited requirements, or a toolchain change each
    /// change the key, so the next capture is rebuilt instead of reusing a
    /// bundle the previously resolved registry wrote.
    #[test]
    fn a_change_in_the_workspace_root_files_changes_the_key() {
        let (_scratch, ws) = fixture_tree();
        let mut previous = key_of(&ws);
        for (rel, content) in [
            (
                "Cargo.lock",
                "version = 4\n\n[[package]]\nname = \"zstd\"\n",
            ),
            (
                "Cargo.toml",
                "[workspace]\n[workspace.dependencies]\nzstd = \"0.14\"\n",
            ),
            ("rust-toolchain.toml", "[toolchain]\nchannel = \"1.90\"\n"),
            (
                "Cargo.lock",
                "version = 4\n\n[[package]]\nname = \"zstd\"\nversion = \"0.14.6\"\n",
            ),
        ] {
            write(&ws, rel, content);
            let now = key_of(&ws);
            assert_ne!(now, previous, "changing {rel} must change the key");
            previous = now;
        }
    }

    /// The real tree: the walk over this workspace's own manifests reaches
    /// the crates whose bytes the bundle is made of. This pins the scan
    /// against the manifest spellings in use — a `path` key on the naming
    /// line, a crate whose name contains `path` — so a manifest restyle
    /// that the scan stopped understanding fails here instead of silently
    /// shrinking the key.
    #[test]
    fn the_walk_over_the_real_tree_reaches_the_capture_inputs() {
        let support_dir = Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf();
        let capture_dir = support_dir
            .parent()
            .expect("test-support sits under tools/capture")
            .to_path_buf();
        let dirs = input_crate_dirs(&[capture_dir, support_dir]);
        let names: Vec<String> = dirs
            .iter()
            .filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        for expected in [
            "capture",
            "http",
            "hash",
            "test-support",
            "log",
            "report-core",
            "proto",
            "time",
            "digest",
            "tempdir",
            "util-path",
            "util-ini",
        ] {
            assert!(
                names.iter().any(|n| n == expected),
                "the input walk must reach {expected}: {names:?}"
            );
        }
        for dir in &dirs {
            assert!(
                dir.join("Cargo.toml").is_file(),
                "every walked dir is a crate: {}",
                dir.display()
            );
            assert!(
                dir.join("src").is_dir(),
                "every walked crate has sources: {}",
                dir.display()
            );
        }
    }

    /// Stale selection is a pure ranking: the newest `keep` by mtime
    /// survive (the name breaks ties deterministically), an unreadable
    /// mtime ranks oldest, and the rest are stale.
    #[test]
    fn stale_selection_keeps_the_newest_and_ranks_the_unmeasurable_oldest() {
        use std::time::{Duration, UNIX_EPOCH};
        let at = |secs: u64| Some(UNIX_EPOCH + Duration::from_secs(secs));
        let candidates = vec![
            ("gircap-shared-default-5-a".to_string(), at(10)),
            ("gircap-shared-default-5-b".to_string(), at(30)),
            ("gircap-shared-default-5-c".to_string(), at(20)),
            ("gircap-shared-default-5-d".to_string(), None),
            ("gircap-shared-default-5-e".to_string(), at(30)),
        ];
        // Newest first: e and b (tied at 30, name breaks it), then c.
        assert_eq!(
            stale_siblings(&candidates, 2),
            [
                "gircap-shared-default-5-c",
                "gircap-shared-default-5-a",
                "gircap-shared-default-5-d",
            ]
        );
        assert!(stale_siblings(&candidates, 99).is_empty());
    }

    /// A path is refused for removal unless it is provably this cache's
    /// own tree under the root: a same-named tree elsewhere, or a
    /// differently-named one under the root, is not the cache's to delete.
    #[test]
    fn removal_refuses_a_path_that_is_not_the_caches_own_tree() {
        let scratch = TempDir::new("gircap-inputs-key", "not-ours");
        let root = scratch.join("root");
        let key = "gircap-shared-default-5-aaaa-1111";
        let ours = root.join(key);
        std::fs::create_dir_all(&ours).expect("create the cache tree");
        assert_cache_tree(&root, key, &ours);
        assert!(is_cache_tree(&root, key, &ours));
        assert!(
            !is_cache_tree(&root, key, &root.join("gircap-shared-default-5-missing")),
            "a tree that is already gone is not shaped like ours"
        );

        let elsewhere = scratch.join(key);
        std::fs::create_dir_all(&elsewhere).expect("create the lookalike");
        let refused = std::panic::catch_unwind(|| assert_cache_tree(&root, key, &elsewhere));
        assert!(
            refused.is_err(),
            "a same-named tree outside the root is refused"
        );

        let other = root.join("girpr_it-other-1");
        std::fs::create_dir_all(&other).expect("create the other tree");
        let refused =
            std::panic::catch_unwind(|| assert_cache_tree(&root, "girpr_it-other-1", &other));
        assert!(
            refused.is_err(),
            "a tree without the cache prefix is refused"
        );
    }

    /// The sweep leaves exactly the kept set: the current revision, the
    /// newest stale siblings, any revision another holder's lock protects,
    /// and anything that is not a published revision at all. An unlocked
    /// stale revision's tree is reclaimed; lock files never are.
    #[test]
    fn the_sweep_leaves_exactly_the_kept_set() {
        let scratch = TempDir::new("gircap-inputs-key", "sweep");
        let root = scratch.join("root");
        std::fs::create_dir_all(&root).expect("create the root");

        let current = "gircap-shared-default-5-current-1111";
        let make_revision = |name: &str| {
            std::fs::create_dir_all(root.join(name)).expect("create a revision");
            std::fs::write(root.join(format!("{name}.lock")), b"").expect("its lock file");
        };
        make_revision(current);
        // Created oldest-to-newest; a name tie-break in the same direction
        // keeps the expectation independent of mtime granularity.
        let in_use = "gircap-shared-default-5-a-inuse";
        let stale = "gircap-shared-default-5-b-stale";
        let kept_newer = "gircap-shared-default-5-c-kept";
        let kept_newest = "gircap-shared-default-5-d-kept";
        for name in [in_use, stale, kept_newer, kept_newest] {
            make_revision(name);
        }
        // Not published revisions: a staging tree with no lock file, and a
        // scratch tree that is not this cache's at all.
        let staging = "gircap-shared-default-staging";
        std::fs::create_dir_all(root.join(staging)).expect("create the staging tree");
        let scratch_tree = "girpr_it-offline-beside";
        std::fs::create_dir_all(root.join(scratch_tree)).expect("create the scratch tree");
        // Orphan locks: one unlocked, one held.
        let orphan = "gircap-shared-default-5-z-orphan";
        std::fs::write(root.join(format!("{orphan}.lock")), b"").expect("orphan lock");
        let held_orphan = "gircap-shared-default-5-y-heldorphan";
        std::fs::write(root.join(format!("{held_orphan}.lock")), b"").expect("held orphan lock");

        // A live reader holds the in-use revision (and a publisher the
        // held orphan's lock) — the locks are taken here, in this process,
        // exactly as a parallel test process would take them.
        let in_use_lock =
            std::fs::File::open(root.join(format!("{in_use}.lock"))).expect("open the in-use lock");
        in_use_lock.lock_shared().expect("hold it shared");
        let held_lock = std::fs::File::open(root.join(format!("{held_orphan}.lock")))
            .expect("open the held orphan lock");
        held_lock.lock_exclusive().expect("hold it exclusive");

        sweep_stale_bundles(&root, current);

        for kept in [
            current,
            kept_newer,
            kept_newest,
            in_use,
            staging,
            scratch_tree,
        ] {
            assert!(root.join(kept).is_dir(), "{kept} must survive the sweep");
        }
        assert!(
            !root.join(stale).exists(),
            "the unlocked stale revision is reclaimed"
        );
        assert!(
            root.join(format!("{stale}.lock")).exists(),
            "its lock file stays: unlinking it would strand a holder that \
             opened it but has not locked yet on an unlinked inode"
        );
        assert!(
            root.join(format!("{orphan}.lock")).exists(),
            "a lock file whose tree is already gone stays for the same reason"
        );
        assert!(
            root.join(format!("{held_orphan}.lock")).exists(),
            "a held orphan lock survives while its holder lives"
        );

        drop(held_lock);
        drop(in_use_lock);
    }

    /// The holder that has opened its lock file but not yet locked it when a
    /// sweep reclaims its revision: the lock it then takes must still be the
    /// lock the next opener finds by pathname, or two publishers for one
    /// revision each believe they hold it exclusively and collide on the
    /// publish rename. The sweep may take the tree — no lock was held — but
    /// it must leave the lock file in place.
    #[test]
    fn a_holder_that_opened_before_the_sweep_still_excludes_the_next_opener() {
        let scratch = TempDir::new("gircap-inputs-key", "sweep-waiter");
        let root = scratch.join("root");
        std::fs::create_dir_all(&root).expect("create the root");

        let current = "gircap-shared-default-5-current-1111";
        let waiter = "gircap-shared-default-5-a-waiter";
        let kept_newer = "gircap-shared-default-5-b-kept";
        let kept_newest = "gircap-shared-default-5-c-kept";
        for name in [current, waiter, kept_newer, kept_newest] {
            std::fs::create_dir_all(root.join(name)).expect("create a revision");
            std::fs::write(root.join(format!("{name}.lock")), b"").expect("its lock file");
        }

        // The waiter has its handle but holds no lock yet, exactly as a
        // parallel process between open and lock would.
        let waiter_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(format!("{waiter}.lock")))
            .expect("open the waiter's lock");

        sweep_stale_bundles(&root, current);

        assert!(
            !root.join(waiter).exists(),
            "the unlocked stale tree is reclaimed"
        );
        assert!(
            root.join(format!("{waiter}.lock")).exists(),
            "its lock file stays, so the waiter's handle is the pathname lock"
        );

        waiter_lock
            .lock_exclusive()
            .expect("the waiter takes its lock");
        let next = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(format!("{waiter}.lock")))
            .expect("open the lock by pathname");
        assert!(
            next.try_lock_exclusive().is_err(),
            "the next opener must find the waiter's lock held, not a fresh inode"
        );
    }
}
