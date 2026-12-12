//! Backend-agnostic behaviour lock for the cache layer.
//!
//! These tests use only the public `cmd_*` API plus the public cache helpers
//! (`open_db` / `load_all_records`), never the backend directly, so they assert
//! behaviour rather than a storage format.
//!
//! Deliberately avoided here:
//! - asserting the cache path is a dir vs a file,
//! - asserting exact hash encodings (hex vs raw bytes).
//!   Hash expectations are always derived from `hash_file`, which moves with
//!   the codebase.

use crate::common::{compare, log, sync, temp_root, update, wfile};
use girsync::cache::CACHE_PREFIX;
use girsync::hash::hash_file;
use girsync::hash::{AlgoSet, DigestSet, HashAlg};
use girsync::{CommonOpts, CompareOpts, SyncOpts, UpdateOpts, cmd_compare, cmd_sync, cmd_update};
use std::collections::HashMap;

fn md5s() -> Vec<HashAlg> {
    vec![HashAlg::Md5]
}

fn sha256s() -> Vec<HashAlg> {
    vec![HashAlg::Sha256]
}

fn both() -> Vec<HashAlg> {
    vec![HashAlg::Md5, HashAlg::Sha256]
}

/// Every name on a row, sorted -- known and foreign alike.
fn digests_of_names(h: &DigestSet) -> Vec<&str> {
    let mut v: Vec<&str> = h.iter().map(|(a, _)| a.as_str()).collect();
    v.extend(h.foreign_iter().map(|(n, _)| n));
    v.sort();
    v
}

fn aset(names: &[HashAlg]) -> AlgoSet {
    AlgoSet::from_iter(names.iter().copied())
}

/// The cache-row tests below assert *what a run recorded*, not where it recorded
/// it, so they run against the shared in-memory backend: same rows, no per-command
/// redb file create + fsync on the HDD. `recs` and `poison` read the same store, so
/// the assertions are unchanged. The cases whose subject *is* the file (the cache
/// path existing, backups, a record side) keep the file backend below.
fn with_algos(dir: std::path::PathBuf, algos: Vec<HashAlg>) -> UpdateOpts {
    UpdateOpts {
        dir,
        common: CommonOpts {
            algos,
            ..crate::common::opts_mem()
        },
    }
}

fn update_mem(dir: std::path::PathBuf) -> UpdateOpts {
    UpdateOpts {
        common: crate::common::opts_mem(),
        ..update(dir)
    }
}

fn compare_mem(src: std::path::PathBuf, dst: std::path::PathBuf) -> CompareOpts {
    CompareOpts {
        common: crate::common::opts_mem(),
        ..compare(src, dst)
    }
}

fn sync_mem(src: std::path::PathBuf, dst: std::path::PathBuf) -> SyncOpts {
    SyncOpts {
        common: crate::common::opts_mem(),
        ..sync(src, dst)
    }
}

fn recs(dir: &std::path::Path) -> HashMap<String, girsync::cache::FileRec> {
    crate::common::recs_of(dir)
}

/// The cache file's length and mtime: what a run that leaves the file alone
/// must not change.
///
/// Cheaper and stricter than [`recs`] for that question: it does not reopen
/// redb (an open costs ~0.5 s on the HDD), and it sees a rewrite that keeps the
/// row count but changes the bytes. Taking it succeeds only if the file exists,
/// which is also the proof that a cache was there before the run.
fn cache_snapshot(dir: &std::path::Path) -> (u64, std::time::SystemTime) {
    let meta = std::fs::metadata(dir.join(CACHE_PREFIX))
        .unwrap_or_else(|e| panic!("{} has a cache file: {e}", dir.display()));
    (
        meta.len(),
        meta.modified().expect("the cache file has an mtime"),
    )
}

/// The cache path exists after update, and files + dirs are recorded with hashes.
///
#[test]
fn lock_update_records_files_dirs_and_hashes() {
    let t = temp_root("lock_basic");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    wfile(&dir, "sub/b.txt", b"world");
    std::fs::create_dir_all(dir.join("empty")).unwrap();

    assert_eq!(
        crate::common::with_observed_rows(|| cmd_update(update(dir.clone()), &log())).unwrap(),
        0
    );
    assert!(dir.join(CACHE_PREFIX).exists(), "update creates the cache");

    let r = recs(&dir);
    assert!(r.contains_key("a.txt"));
    assert!(r.contains_key("sub/b.txt"));
    assert!(r.contains_key("empty"), "empty dirs are presence-only rows");
    assert_eq!(r["empty"].kind, "dir");
    assert_eq!(r["a.txt"].kind, "file");

    let want = hash_file(&dir.join("a.txt"), &aset(&md5s())).unwrap();
    assert_eq!(r["a.txt"].hashes, want, "cached hash matches hash_file");
    assert!(!r["a.txt"].hashes.is_empty());
    assert!(r["empty"].hashes.is_empty());
}

/// A second update with identical content keeps identical cache values
/// (the cache-hit path reuses entries instead of rewriting them).
#[test]
fn lock_update_is_idempotent() {
    let t = temp_root("lock_idem");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"stable content");

    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    let first = recs(&dir);
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    let second = recs(&dir);

    assert_eq!(first.len(), second.len());
    for (k, v) in &first {
        let w = &second[k];
        assert_eq!(v.kind, w.kind, "{k}");
        assert_eq!(v.size, w.size, "{k}");
        assert_eq!(v.mtime_ns, w.mtime_ns, "{k}");
        assert_eq!(v.hashes, w.hashes, "{k}");
    }
}

/// Updating with an additional algorithm backfills it; both digests then
/// match a fresh `hash_file` call.
#[test]
fn lock_multi_algo_backfill() {
    let t = temp_root("lock_algos");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"digest me");

    cmd_update(with_algos(dir.clone(), md5s()), &log()).unwrap();
    assert!(recs(&dir)["a.txt"].hashes.get_named("md5").is_some());

    cmd_update(with_algos(dir.clone(), both()), &log()).unwrap();
    let r = recs(&dir);
    let got = &r["a.txt"].hashes;
    assert!(got.get_named("md5").is_some());
    assert!(got.get_named("sha256").is_some());
    assert_eq!(
        *got,
        hash_file(&dir.join("a.txt"), &aset(&both())).unwrap(),
        "backfilled hashes match fresh digests"
    );
}

/// A cache write never drops a digest it did not recompute, unless the file's
/// stat changed.
///
/// The write shape keys on the stat comparison alone. Every `update` call also
/// exercises `no_trust_cached_hashes` (update always sets it), so these cover
/// both inputs to the decision: which algos were requested, and whether the
/// stat still matches.
#[test]
fn lock_cache_writes_merge_unless_stat_changed() {
    let t = temp_root("lock_merge");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"digest me");
    wfile(&dir, "sub/b.txt", b"nested payload");
    let full = hash_file(&dir.join("a.txt"), &aset(&both())).unwrap();

    // Baseline: every algorithm on the row.
    cmd_update(with_algos(dir.clone(), both()), &log()).unwrap();
    assert_eq!(recs(&dir)["a.txt"].hashes, full);

    // stat unchanged + `--hash-all-of none` -> nothing recomputed, nothing lost.
    cmd_update(with_algos(dir.clone(), vec![]), &log()).unwrap();
    assert_eq!(
        recs(&dir)["a.txt"].hashes,
        full,
        "--hash-all-of none must not destroy existing digests"
    );

    // stat unchanged + narrower --hash-all-of -> unrequested algo rides along.
    cmd_update(with_algos(dir.clone(), md5s()), &log()).unwrap();
    let kept = recs(&dir)["a.txt"].hashes.clone();
    assert!(
        kept.get_named("sha256").is_some(),
        "unrequested sha256 survives an md5-only update"
    );
    assert_eq!(kept.get_named("md5"), full.get_named("md5"));

    // stat changed -> every stored digest is suspect, so all are dropped and
    // only the algos requested this run are kept.
    wfile(&dir, "a.txt", b"different bytes entirely");
    cmd_update(with_algos(dir.clone(), md5s()), &log()).unwrap();
    let after = &recs(&dir)["a.txt"].hashes;
    assert_eq!(
        after.len(),
        1,
        "a stat change drops digests the run did not recompute, got {:?}",
        digests_of_names(after)
    );
    assert!(
        after.get_named("md5").is_some(),
        "the requested algo is present after the drop"
    );
    assert_eq!(
        *after,
        hash_file(&dir.join("a.txt"), &aset(&md5s())).unwrap(),
        "recomputed digest still matches the file"
    );
    // The untouched sibling proves this is per-path, not a whole-cache wipe.
    assert_eq!(
        recs(&dir)["sub/b.txt"].hashes,
        hash_file(&dir.join("sub/b.txt"), &aset(&both())).unwrap(),
        "unchanged path keeps its digests"
    );
}

/// `--hash-all-of none` records stat rows with no hashes, and they still compare
/// equal and sync cleanly.
#[test]
fn lock_hash_none_tracks_without_digests() {
    let t = temp_root("lock_none");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "a.txt", b"same bytes");
    wfile(&dst, "a.txt", b"same bytes");
    // Same size but fresh writes differ by mtime; pin it so size+mtime
    // equality (the only signal under --hash-all-of none) holds.
    crate::common::sync_mtime(&src.join("a.txt"), &dst.join("a.txt"));

    let none_opts = |d: std::path::PathBuf| UpdateOpts {
        dir: d,
        common: CommonOpts {
            algos: vec![],
            ..crate::common::opts_mem()
        },
    };
    cmd_update(none_opts(src.clone()), &log()).unwrap();
    let r = recs(&src);
    assert!(
        r["a.txt"].hashes.is_empty(),
        "--hash-all-of none stores no digests"
    );
    assert_eq!(r["a.txt"].size, 10);

    // Compare + sync under --hash-all-of none converge.
    let mut c = compare_mem(src.clone(), dst.clone());
    c.common.algos = vec![];
    // dst has no cache yet; folder side builds one lazily under --hash-all-of none.
    assert_eq!(cmd_compare(c, &log()).unwrap(), 0);

    let mut s = sync_mem(src.clone(), dst.clone());
    s.common.algos = vec![];
    assert_eq!(cmd_sync(s, &log()).unwrap(), 0);
}

/// sha256-only sync converges and the cache holds sha256 digests.
#[test]
fn lock_sha256_sync_converges() {
    let t = temp_root("lock_sha");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "a.txt", b"sha payload v2 longer");
    wfile(&dst, "a.txt", b"old");

    let mut s = sync_mem(src.clone(), dst.clone());
    s.common.algos = sha256s();
    assert_eq!(cmd_sync(s, &log()).unwrap(), 0);
    assert_eq!(
        crate::common::rfile(&dst, "a.txt"),
        b"sha payload v2 longer"
    );

    let got = recs(&dst)["a.txt"].hashes.clone();
    assert_eq!(
        got,
        hash_file(&dst.join("a.txt"), &aset(&sha256s())).unwrap()
    );

    let mut c = compare_mem(src.clone(), dst.clone());
    c.common.algos = sha256s();
    assert_eq!(cmd_compare(c, &log()).unwrap(), 0);
}

/// `--no-trust-cached-hashes` makes a side rehash despite a size+mtime match,
/// and it is selectable per side.
///
/// A wrong digest is planted in one side's cache while the file's size and
/// mtime still match the other side. That isolates the trust decision: the
/// planted digest can only surface as a diff if the side actually trusted the
/// cache, so exit 0 under the flag proves the rehash happened.
#[test]
fn lock_no_trust_cached_hashes_is_per_side() {
    let t = temp_root("lock_notrust");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "a.txt", b"identical bytes");
    wfile(&dst, "a.txt", b"identical bytes");
    crate::common::sync_mtime(&src.join("a.txt"), &dst.join("a.txt"));

    cmd_update(update_mem(src.clone()), &log()).unwrap();
    cmd_update(update_mem(dst.clone()), &log()).unwrap();

    // Plant a wrong md5 for dst, leaving size/mtime intact.
    poison(&dst, "a.txt");

    // Default trusts the cache, so the planted digest surfaces as a diff.
    assert_eq!(
        cmd_compare(compare_mem(src.clone(), dst.clone()), &log()).unwrap(),
        4
    );

    // Distrusting dst forces a rehash, which repairs the entry in place.
    let mut c = compare_mem(src.clone(), dst.clone());
    c.trust.no_trust_dst = true;
    assert_eq!(cmd_compare(c, &log()).unwrap(), 0);

    // dst is repaired now, so re-poison and check the flag is really
    // per-side: distrusting src alone must not repair dst.
    poison(&dst, "a.txt");
    let mut c = compare_mem(src.clone(), dst.clone());
    c.trust.no_trust_src = true;
    assert_eq!(
        cmd_compare(c, &log()).unwrap(),
        4,
        "distrusting src must not repair dst's cached digest"
    );

    // Distrusting both sides repairs both.
    poison(&src, "a.txt");
    poison(&dst, "a.txt");
    let mut c = compare_mem(src.clone(), dst.clone());
    c.trust.no_trust_src = true;
    c.trust.no_trust_dst = true;
    assert_eq!(cmd_compare(c, &log()).unwrap(), 0);
}

/// Overwrite a cached digest with a wrong one, keeping size and mtime as-is.
fn poison(dir: &std::path::Path, rel: &str) {
    let real = hash_file(&dir.join(rel), &aset(&md5s())).unwrap();
    assert_eq!(
        real.get_named("md5").map(<[u8]>::len),
        Some(16),
        "md5 digest is 16 raw bytes"
    );
    crate::common::edit_row(dir, rel, |rec| {
        rec.hashes.insert_named("md5", &[0u8; 16]);
        assert_ne!(
            rec.hashes.get_named("md5"),
            real.get_named("md5"),
            "planted digest differs"
        );
    });
}

/// Second update leaves a `girpr-cache-backup-*` sibling; sync leaves a
/// `girpr-cache-old-*` snapshot of dst. Both are keep-all, so one is enough.
#[test]
fn lock_backups_and_snapshots_created() {
    let t = temp_root("lock_bak");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "a.txt", b"x");
    wfile(&dst, "a.txt", b"x");

    cmd_update(update(src.clone()), &log()).unwrap();
    cmd_update(update(src.clone()), &log()).unwrap();
    assert!(
        crate::common::has_backup_sibling(&src.join(CACHE_PREFIX)),
        "second update backs up the old cache"
    );

    // Snapshots only fire when dst already has a cache: create one first.
    cmd_update(update(dst.clone()), &log()).unwrap();
    cmd_sync(sync(src.clone(), dst.clone()), &log()).unwrap();
    // Snapshots live next to the cache itself, i.e. inside dst.
    let has_old_next_to_dst = std::fs::read_dir(&dst)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .any(|n| n.starts_with("girpr-cache-old-"));
    assert!(
        has_old_next_to_dst,
        "sync snapshots dst pre-state next to the cache"
    );
}

/// A record side is read as-is: comparing record vs folder adds no rows to
/// the record.
///
/// The folder must be a *different* root. `compare` refuses a record paired
/// with the folder that holds it — a folder side rewrites its cache as it
/// scans, so the "before" snapshot would be repaired by the run under test and
/// the assertion would hold vacuously.
#[test]
fn lock_record_side_is_read_only() {
    let t = temp_root("lock_rec");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    crate::common::with_observed_rows(|| cmd_update(update(dir.clone()), &log())).unwrap();

    // Same content, different root.
    let live = t.subdir("live");
    wfile(&live, "a.txt", b"hello");
    crate::common::sync_mtime(&dir.join("a.txt"), &live.join("a.txt"));

    let record = dir.join(CACHE_PREFIX);
    let before = recs(&dir);
    let code = crate::common::with_observed_rows(|| cmd_compare(compare_mem(record, live), &log()))
        .unwrap();
    assert_eq!(code, 0);
    let after = recs(&dir);
    assert_eq!(before.len(), after.len(), "record compare writes no rows");
    for (k, v) in &before {
        assert_eq!(v.hashes, after[k].hashes);
    }
}

/// Dry-run sync changes no disk bytes, creates no backups, and leaves the
/// caches' files byte-identical.
///
/// The caches are compared by file length and mtime instead of by reopening redb
/// and counting rows. That avoids two more opens (each ~0.5 s on the HDD), and it
/// is the stronger assertion: a dry run that rewrote a cache while preserving its
/// row count would pass a count comparison but not a byte-level one.
#[test]
fn lock_dry_run_changes_nothing() {
    let t = temp_root("lock_dry");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "a.txt", b"new content here");
    wfile(&dst, "a.txt", b"old");
    // Pre-create both caches so dry-run has no reason to create anything.
    cmd_update(update(src.clone()), &log()).unwrap();
    cmd_update(update(dst.clone()), &log()).unwrap();
    // Reading the metadata also asserts the caches exist before the run.
    let src_before = cache_snapshot(&src);
    let dst_before = cache_snapshot(&dst);

    assert_eq!(
        cmd_sync(crate::common::sync_dry(src.clone(), dst.clone()), &log()).unwrap(),
        0
    );

    assert_eq!(crate::common::rfile(&dst, "a.txt"), b"old");
    assert!(
        !crate::common::has_backup_sibling(&dst.join(CACHE_PREFIX)),
        "dry-run makes no backups"
    );
    assert_eq!(
        cache_snapshot(&src),
        src_before,
        "dry-run leaves the src cache file untouched"
    );
    assert_eq!(
        cache_snapshot(&dst),
        dst_before,
        "dry-run leaves the dst cache file untouched"
    );
}

/// Empty dirs and nesting survive a full sync and compare equal after.
#[test]
fn lock_empty_dirs_and_nesting_sync() {
    let t = temp_root("lock_dirs");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "a/b/c/deep.txt", b"deep");
    std::fs::create_dir_all(src.join("a/empty1")).unwrap();
    std::fs::create_dir_all(src.join("lonely")).unwrap();

    assert_eq!(
        cmd_sync(sync_mem(src.clone(), dst.clone()), &log()).unwrap(),
        0
    );
    assert!(dst.join("a/empty1").is_dir());
    assert!(dst.join("lonely").is_dir());
    assert_eq!(crate::common::rfile(&dst, "a/b/c/deep.txt"), b"deep");
    assert_eq!(cmd_compare(compare_mem(src, dst), &log()).unwrap(), 0);
}
