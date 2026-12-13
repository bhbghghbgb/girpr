//! End-to-end runs of `cmd_update` and `cmd_compare` on the real
//! filesystem. The cache backend is chosen per case: the memory helpers
//! serve a case that asserts a verdict or the synced tree, and the file
//! backend is kept only where the cache file, its path or bytes, its
//! existence, a backup, a record input, or a durable-commit hook is the
//! subject.

use std::num::NonZeroUsize;

use crate::common::{
    TempDir, compare, compare_dry, compare_mem, compare_self_opts, has_backup_sibling, log,
    recs_of, rfile, sync_mem, sync_mtime, temp_root, update, update_dry, update_mem, wfile,
};
use girsync::cache::{CACHE_PREFIX, CacheDb, FileRec, open_db, put_rec};
use girsync::config::CommonOpts;
use girsync::effective::{EffRec, ScanStats};
use girsync::hash::{AlgoSet, DigestSet, HashAlg, hash_file};
use girsync::rw::RwLimits;
use girsync::util::mtime_ns_of;
use girsync::{cmd_compare, cmd_compare_self, cmd_sync, cmd_update};

/// One digest per name, `byte` repeated to that algorithm's length.
fn digests(pairs: &[(&str, u8)]) -> DigestSet {
    let mut set = DigestSet::default();
    for (name, byte) in pairs {
        let n = name
            .parse::<HashAlg>()
            .map(|a| a.digest_len())
            .unwrap_or(32);
        set.insert_named(name, &vec![*byte; n]);
    }
    set
}

/// A cache file's bytes, for "byte-identical" claims. Length alone would pass on
/// a rewrite that happened to produce the same row count.
fn bytes(p: &std::path::Path) -> Vec<u8> {
    std::fs::read(p).unwrap()
}

/// Every file in a tree, with its bytes, for asserting no file changed.
fn tree_state(root: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut out = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push((
                    p.strip_prefix(root).unwrap().display().to_string(),
                    std::fs::read(&p).unwrap(),
                ));
            }
        }
    }
    out.sort();
    out
}

/// A two-tree fixture that makes the planner do real work: one equal pair that
/// must be hashed to confirm, one that is already decided by size, one src-only,
/// one dst-only, and one nested path.
fn two_trees(t: &TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "a.txt", b"same");
    wfile(&dst, "a.txt", b"same");
    // The load-bearing file: same length, so size cannot settle it, and the
    // mtime pinned below so stat cannot either. Only reading both sides finds
    // the difference — a dry run that skipped hashing could not match it.
    wfile(&src, "changed.txt", b"src-version");
    wfile(&dst, "changed.txt", b"dst-version");
    // A pair stat already settles, so it must cost no read.
    wfile(&src, "sized.txt", b"longer-src-content");
    wfile(&dst, "sized.txt", b"short");
    wfile(&src, "src_only.txt", b"only in src");
    wfile(&dst, "dst_only.txt", b"only in dst");
    wfile(&src, "sub/nested.txt", b"nested");
    for rel in ["a.txt", "changed.txt"] {
        sync_mtime(&src.join(rel), &dst.join(rel));
    }
    (src, dst)
}

/// Resolve both sides through the production computation and hand back the maps,
/// the per-side counters and the total hashed count, so two runs can be compared
/// on more than their verdicts. `compare_detailed` runs the exact pipeline
/// `cmd_compare` runs; this harness only reads its result, so the digests asserted
/// below are the ones the command would render, not a test copy of them.
fn effective_maps(
    src: &std::path::Path,
    dst: &std::path::Path,
    dry_run: bool,
) -> (
    std::collections::HashMap<String, EffRec>,
    std::collections::HashMap<String, EffRec>,
    ScanStats,
    usize,
) {
    let common = CommonOpts {
        dry_run,
        ..crate::common::opts_mem()
    };
    let opts = girsync::CompareOpts {
        src: src.to_path_buf(),
        dst: dst.to_path_buf(),
        trust: girsync::TrustOpts::default(),
        common,
    };
    let outcome = girsync::commands::compare_detailed(opts, &log()).expect("two folders compare");
    // `ScanStats` derives `PartialEq`, so the whole src counter can be asserted
    // rather than field by field — a new counter cannot silently diverge between
    // the two modes without these tests noticing.
    let total = outcome.src_stats.hashed + outcome.dst_stats.hashed;
    (outcome.src.map, outcome.dst.map, outcome.src_stats, total)
}

/// **The general form of the dry-run contract: same counters, not merely same
/// verdict.** `--dry-run` promises the run answers the same question, so every
/// number it reports must match a real run's — including `pruned`, which is a
/// *decision* (how many rows would be dropped) and not a side effect.
///
/// This is the test that catches the whole class of bug rather than one instance
/// of it, and `pruned` is the case it is written for: the prune loop is the one
/// piece of work whose cost is a *number* rather than a row, so it is the one that
/// can sit behind the write handle without anything else noticing — a dry run over
/// a tree with an orphan row would then report `0` where a real run reports `1`,
/// and no other comparison in the suite would disagree. `ScanStats` derives
/// `PartialEq` so a future counter is covered by this assertion without anyone
/// remembering to extend it.
#[test]
fn dry_run_reports_the_same_counters_as_a_real_run() {
    let t = temp_root("dry_stats");
    let (src, dst) = two_trees(&t);

    // An orphan row on each side, so `pruned` is non-zero and the two modes have
    // something to disagree about.
    for dir in [&src, &dst] {
        let p = dir.join(CACHE_PREFIX);
        let db = CacheDb::open_memory_cache(&p, true).unwrap();
        db.put(
            "vanished.txt",
            &FileRec {
                kind: "file".into(),
                size: 7,
                mtime_ns: 1234,
                hashes: digests(&[("md5", 3u8)]),
            },
        )
        .unwrap();
    }
    // And a stat-moved row, whose digests a real run drops and a dry run must
    // equally decide to drop.
    wfile(&src, "moved.txt", b"newer-and-longer");
    for dir in [&src, &dst] {
        let p = dir.join(CACHE_PREFIX);
        let db = CacheDb::open_memory_cache(&p, true).unwrap();
        db.put(
            "moved.txt",
            &FileRec {
                kind: "file".into(),
                size: 4,
                mtime_ns: 1,
                hashes: digests(&[("md5", 9u8)]),
            },
        )
        .unwrap();
    }

    let dry = effective_maps(&src, &dst, true);
    let real = effective_maps(&src, &dst, false);

    assert_eq!(
        dry.2.pruned, real.2.pruned,
        "a dry run must reach the same prune decision as a real run"
    );
    assert!(
        real.2.pruned >= 1,
        "the fixture must leave an orphan row, or this asserts nothing"
    );
    assert_eq!(dry.2, real.2, "every counter must match, not just `pruned`");
    assert_eq!(dry.3, real.3, "and so must the total hashed count");
    assert_eq!(dry.0, real.0, "src map");
    assert_eq!(dry.1, real.1, "dst map");
}

/// The direct check on the rule: a dry run *decides* to prune and reports it, and
/// still leaves the row on disk. The row surviving is the point — a dry run that
/// dropped it would be writing.
#[test]
fn a_dry_run_decides_to_prune_without_dropping_the_row() {
    let t = temp_root("dry_prune");
    let (src, dst) = two_trees(&t);
    let p = src.join(CACHE_PREFIX);
    {
        let db = CacheDb::open_memory_cache(&p, true).unwrap();
        db.put("vanished.txt", &FileRec::dir()).unwrap();
    }
    assert!(
        recs_of(&src).contains_key("vanished.txt"),
        "the orphan row is there"
    );

    let dry = effective_maps(&src, &dst, true);
    assert!(
        dry.2.pruned >= 1,
        "a dry run reached the prune decision: pruned={}",
        dry.2.pruned
    );
    assert!(
        recs_of(&src).contains_key("vanished.txt"),
        "and did not act on it"
    );

    let real = effective_maps(&src, &dst, false);
    assert_eq!(dry.2.pruned, real.2.pruned, "same decision, both modes");
    assert!(
        !recs_of(&src).contains_key("vanished.txt"),
        "a real run drops it"
    );
}

/// The fixture must actually force hashing, or `compare_dry_run_computes_the_same_
/// digests` proves nothing: equal maps would fall out of both runs doing no work.
///
/// `changed.txt` is the load-bearing file — equal size and mtime, different
/// content — so `plan_pairs` cannot settle it from stat and both sides must read
/// it. `a.txt` and `sub/nested.txt` are equal pairs for the same reason, so they
/// hash too; the size-differing and one-sided paths must *not* appear in the
/// total, which is also checked so a widening of the undecided set is visible here.
#[test]
fn the_dry_run_fixture_forces_hashing_of_exactly_the_undecided_pairs() {
    let t = temp_root("cmp_dry_fixture");
    let (src, dst) = two_trees(&t);
    let (sm, dm, _, hashed) = effective_maps(&src, &dst, false);

    // a.txt and changed.txt are equal-stat pairs, so the planner cannot settle
    // them and both sides are read: 2 pairs x 2 sides. changed.txt is the one
    // that differs in content, which is what forces the read to be *useful*
    // rather than merely required.
    assert_eq!(hashed, 4, "two undecided pairs, read on both sides");
    assert!(!sm["changed.txt"].hashes.is_empty(), "src read it");
    assert!(!dm["changed.txt"].hashes.is_empty(), "dst read it");
    assert_ne!(
        sm["changed.txt"].hashes, dm["changed.txt"].hashes,
        "the equal-stat pair really did differ, so hashing was required"
    );

    // Everything stat already settled costs nothing.
    assert!(
        sm["sized.txt"].hashes.is_empty() && dm["sized.txt"].hashes.is_empty(),
        "a size-differing pair needs no digest"
    );
    assert!(
        sm["src_only.txt"].hashes.is_empty(),
        "a src-only path needs no digest"
    );
    assert!(
        dm["dst_only.txt"].hashes.is_empty(),
        "a dst-only path needs no digest"
    );
}

#[test]
fn run_update_then_compare_equal() {
    let t = temp_root("upd_eq");
    let dir = t.subdir("a");
    wfile(&dir, "a.txt", b"hello");
    wfile(&dir, "sub/b.txt", b"world");

    let code = cmd_update(update(dir.clone()), &log()).unwrap();
    assert_eq!(code, 0);
    assert!(
        dir.join(girsync::cache::CACHE_PREFIX).is_file(),
        "update creates the cache file"
    );

    // A second folder with the same content. mtime is part of identity, so pin
    // the copy's stamps to the original's; a same-root copy is not an option,
    // since `compare` refuses to name one cache twice.
    let mirror = t.subdir("a-mirror");
    wfile(&mirror, "a.txt", b"hello");
    wfile(&mirror, "sub/b.txt", b"world");
    for rel in ["a.txt", "sub/b.txt"] {
        sync_mtime(&dir.join(rel), &mirror.join(rel));
    }

    // Neither compare asserts on a cache file or a backup — only the exit code.
    // The first compares two folders, so both sides take the shared in-memory
    // backend and no 1 MB redb file is opened. The second still reads the record
    // from its real file (a record is always a real file); only its folder side
    // stays in memory.
    let code = cmd_compare(compare_mem(dir.clone(), mirror.clone()), &log()).unwrap();
    assert_eq!(code, 0);

    // Record vs folder is equal without touching anything else.
    let record = dir.join(girsync::cache::CACHE_PREFIX);
    let code = cmd_compare(compare_mem(record, mirror), &log()).unwrap();
    assert_eq!(code, 0);
}

/// A run must never name one cache twice: redb locks the file, and a folder
/// side rewrites its cache as it scans.
///
/// The self-collision this forbids is not merely wasteful. A folder side
/// populates its cache while building the effective map, so a record compared
/// against its own folder is diffed against a view the run is still mutating —
/// paths reported as drifted are written into the record before the report is
/// even printed, and a follow-up run over the same pair comes back clean. The
/// audit repairs the drift it was supposed to surface.
#[test]
fn run_compare_rejects_same_cache() {
    let t = temp_root("cmp_self");
    let dir = t.subdir("a");
    wfile(&dir, "a.txt", b"hello");
    // The collision rule compares canonical cache paths and runs before either
    // side opens, so no assertion here is about a cache file or a backup. Seed
    // the record once to keep a real cache at the named path; every comparison
    // then uses the in-memory backend — the refusals never reach an open, and
    // the one successful pair needs no 1 MB redb file.
    seed_file_cache(&dir, "a.txt", true);
    let record = dir.join(girsync::cache::CACHE_PREFIX);

    // The same folder on both sides.
    assert!(cmd_compare(compare_mem(dir.clone(), dir.clone()), &log()).is_err());
    // The same record on both sides.
    assert!(
        cmd_compare(compare_mem(record.clone(), record.clone()), &log()).is_err(),
        "one record cannot be compared against itself"
    );
    // A folder and the record inside it, in either order.
    assert!(
        cmd_compare(compare_mem(dir.clone(), record.clone()), &log()).is_err(),
        "the record is the dst folder's own cache"
    );
    assert!(
        cmd_compare(compare_mem(record.clone(), dir.clone()), &log()).is_err(),
        "the record is the src folder's own cache"
    );
    // Two spellings of one folder are one target, not two.
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let spelled = dir.join("sub").join("..");
    assert!(cmd_compare(compare_mem(dir.clone(), spelled), &log()).is_err());

    // A genuinely different folder on the other side still works.
    let other = t.subdir("b");
    wfile(&other, "a.txt", b"hello");
    assert!(cmd_compare(compare_mem(dir.clone(), other), &log()).is_ok());
}

#[test]
fn run_compare_detects_diff_then_sync_converges() {
    let t = temp_root("diff_sync");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "keep.txt", b"same");
    wfile(&dst, "keep.txt", b"same");
    wfile(&src, "changed.txt", b"src-new-content-much-longer");
    wfile(&dst, "changed.txt", b"dst-old");
    wfile(&src, "src_only.txt", b"only in src");
    wfile(&dst, "dst_only.txt", b"only in dst");
    wfile(&src, "sub/nested.txt", b"nested");

    let code = cmd_compare(compare_mem(src.clone(), dst.clone()), &log()).unwrap();
    assert_eq!(code, 4, "differences must exit 4");

    let mut o = sync_mem(src.clone(), dst.clone());
    o.common.rw = RwLimits::Shared(NonZeroUsize::new(2).unwrap());
    let code = cmd_sync(o, &log()).unwrap();
    assert_eq!(code, 0);

    assert_eq!(rfile(&dst, "keep.txt"), b"same");
    assert_eq!(rfile(&dst, "changed.txt"), b"src-new-content-much-longer");
    assert_eq!(rfile(&dst, "src_only.txt"), b"only in src");
    assert_eq!(rfile(&dst, "sub/nested.txt"), b"nested");
    assert!(
        !dst.join("dst_only.txt").exists(),
        "extra deleted by default"
    );

    let code = cmd_compare(compare_mem(src.clone(), dst.clone()), &log()).unwrap();
    assert_eq!(code, 0, "dst must equal src after sync");
}

/// `--dry-run` on `compare` must write nothing *and* answer the same question.
///
/// The flag exists because `compare` does write: a folder side updates its own
/// cache as it resolves, so without it there is no way to audit two folders and
/// leave both caches byte-identical.
///
/// The contract being pinned is the one that has never been enforced — a dry run
/// must do the same *work* and take the same *decisions*, differing only in the
/// writes. Asserting the exit code alone would not catch a dry run that skipped
/// the hashing: it would still print the same verdicts. So this compares the
/// resolved effective maps, which hold the digests themselves and cannot agree by
/// coincidence.
#[test]
fn compare_dry_run_writes_nothing_and_answers_the_same() {
    let t = temp_root("cmp_dry");
    let (src, dst) = two_trees(&t);
    let src_cache = src.join(CACHE_PREFIX);
    let dst_cache = dst.join(CACHE_PREFIX);

    // Cold caches, so the dry run has the most to not-do: creating two cache
    // files, then populating them.
    assert_eq!(
        cmd_compare(compare_dry(src.clone(), dst.clone()), &log()).unwrap(),
        4
    );
    assert!(!src_cache.exists(), "a dry run does not create a cache");
    assert!(!dst_cache.exists(), "a dry run does not create a cache");

    // The real run creates both, so the dry-run-on-warm-cache case below has
    // something to leave alone.
    assert_eq!(
        cmd_compare(compare(src.clone(), dst.clone()), &log()).unwrap(),
        4
    );
    let (src_before, dst_before) = (bytes(&src_cache), bytes(&dst_cache));

    let src_stat = tree_state(&src);
    let dst_stat = tree_state(&dst);

    assert_eq!(
        cmd_compare(compare_dry(src.clone(), dst.clone()), &log()).unwrap(),
        4,
        "the dry run reaches the same verdict as the real one"
    );

    assert_eq!(
        bytes(&src_cache),
        src_before,
        "src's cache is byte-identical"
    );
    assert_eq!(
        bytes(&dst_cache),
        dst_before,
        "dst's cache is byte-identical"
    );
    assert_eq!(tree_state(&src), src_stat, "no file tree change either");
    assert_eq!(tree_state(&dst), dst_stat, "no file tree change either");
}

/// The strongest form of the same contract: two runs that differ only in
/// `--dry-run` must produce *equal effective maps*, digests included.
///
/// Separate from the test above because that one compares side effects, which a
/// run can get right while still having hashed a different set of files. Map
/// equality catches that — `a.txt` matching on stat and `changed.txt` decided by
/// size are different digests in the map, whatever the verdict says.
#[test]
fn compare_dry_run_computes_the_same_digests() {
    let t = temp_root("cmp_dry_map");
    let (src, dst) = two_trees(&t);

    // Cold, so the dry run really does have to hash to answer. It gets an
    // in-memory cache, hashes everything the planner asks for, and keeps the
    // result only in the map.
    let dry = effective_maps(&src, &dst, true);
    let real = effective_maps(&src, &dst, false);

    assert_eq!(
        dry.0, real.0,
        "a dry run resolves src to the same effective map"
    );
    assert_eq!(
        dry.1, real.1,
        "a dry run resolves dst to the same effective map"
    );
    assert!(
        dry.3 > 0 && real.3 > 0,
        "both runs actually hashed something, so the comparison above is meaningful \
         (dry hashed {0}, real hashed {1})",
        dry.3,
        real.3
    );
    assert_eq!(
        dry.2, real.2,
        "and every counter agrees too — see `dry_run_reports_the_same_counters_as_a_real_run`"
    );
}

/// `update`'s entire output is the cache, so `--dry-run` there answers "what
/// would a repopulate do, and how much would it read?" without committing.
///
/// It must still hash everything — `update` trusts no cached digest, and a dry
/// run that skipped the hashing would not be answering the same question.
#[test]
fn update_dry_run_reads_everything_and_writes_nothing() {
    let t = temp_root("upd_dry");
    let dir = t.subdir("a");
    wfile(&dir, "a.txt", b"hello");
    wfile(&dir, "sub/b.txt", b"world");
    let cache = dir.join(CACHE_PREFIX);

    assert_eq!(cmd_update(update_dry(dir.clone()), &log()).unwrap(), 0);
    assert!(!cache.exists(), "a dry run creates no cache");

    // A warm cache must come out byte-identical, with no backup sibling either.
    cmd_update(update(dir.clone()), &log()).unwrap();
    let before = bytes(&cache);
    assert_eq!(cmd_update(update_dry(dir.clone()), &log()).unwrap(), 0);
    assert_eq!(bytes(&cache), before, "the cache is byte-identical");
    assert!(!has_backup_sibling(&cache), "a dry run takes no backup");
}

/// `compare-self` never writes, so `--dry-run` is redundant rather than
/// contradictory. It must warn and carry on, not error: a script that passes
/// `--dry-run` to every subcommand to be safe should not break on the one
/// command that was already safe.
#[test]
fn compare_self_accepts_dry_run_with_a_warning() {
    let t = temp_root("cs_dry");
    let dir = t.subdir("a");
    wfile(&dir, "a.txt", b"hello");
    // The byte-identity assertion below is the subject, so the cache stays a
    // real file. Seeding one row gives compare-self a real record to open
    // read-only without paying for a full `update` rebuild to create it.
    seed_file_cache(&dir, "a.txt", true);
    let cache = dir.join(CACHE_PREFIX);
    let before = bytes(&cache);

    let mut o = compare_self_opts(dir.clone());
    o.common.dry_run = true;
    let code = cmd_compare_self(o, &log()).unwrap();
    assert_eq!(code, 0, "the run still completes");
    assert_eq!(
        bytes(&cache),
        before,
        "and still writes nothing, because it never did"
    );
}

/// Seed one fixture cache row through a single file-backed handle.
///
/// `cmd_update` would compute the same row — the file's stat plus md5 — but it
/// opens the 1 MB redb file for a run of its own. This writes the row the
/// fixture needs in one open and leaves the command's own open for the
/// end-to-end assertion. `with_md5 = false` is the stat-only row a digest strip
/// would leave, without a second open to undo the digest.
fn seed_file_cache(dir: &std::path::Path, rel: &str, with_md5: bool) {
    let db = open_db(&dir.join(CACHE_PREFIX), true, crate::common::rw()).unwrap();
    let path = dir.join(rel);
    let meta = std::fs::metadata(&path).unwrap();
    let hashes = if with_md5 {
        hash_file(&path, &AlgoSet::one(HashAlg::Md5)).unwrap()
    } else {
        DigestSet::default()
    };
    put_rec(
        &db,
        rel,
        &FileRec {
            kind: "file".into(),
            size: meta.len(),
            mtime_ns: mtime_ns_of(&meta),
            hashes,
        },
    )
    .unwrap();
}

/// The coverage rule, end-to-end, through the same planner `compare-self` uses.
///
/// The fixture is a record against a folder that started as a copy of it: same
/// content, mtimes pinned, and both cache rows seeded stat-only — the state a
/// digest strip would leave.
///
/// Leaving the folder's row without a digest too is what makes this double as the
/// ordering gate. With no digest on either side, a run that reached phase C would
/// hash `a.txt` on the folder side and write the digest back - so the row *gaining*
/// an `md5` is the observable, and its absence is the proof that phase C never ran.
///
/// **Rows, not bytes.** Byte-identity is the stronger claim and it is available
/// under `--dry-run` - `compare_dry_run_writes_nothing_and_answers_the_same` relies
/// on it - but this is a *real* run, whose folder cache is opened read-write, and
/// redb may touch a file merely by being opened. Comparing bytes here would be a
/// test of redb's open-time behaviour wearing the costume of a test of the
/// coverage rule. Both rows are asserted from the handle the run left behind, so
/// the ordering proof observes that real read-write folder cache without a second
/// open of the same file.
#[test]
fn an_uncovered_record_fails_before_the_folder_side_is_resolved() {
    let t = temp_root("cmp_cover");
    let rec_home = t.subdir("rec");
    let folder = t.subdir("live");
    for dir in [&rec_home, &folder] {
        wfile(dir, "a.txt", b"hello");
    }
    sync_mtime(&rec_home.join("a.txt"), &folder.join("a.txt"));
    crate::common::with_observed_rows(|| {
        seed_file_cache(&rec_home, "a.txt", false);
        seed_file_cache(&folder, "a.txt", false);
    });
    assert_eq!(
        recs_of(&folder)["a.txt"].hashes.len(),
        0,
        "the fixture starts with nothing for the folder side to reuse"
    );

    // Deliberately `compare`, not `compare_mem`: this proof needs the folder's
    // real read-write cache. The observer takes its rows from that same handle
    // as it closes, so the assertion below reads what the run actually left.
    let err = crate::common::with_observed_rows(|| {
        cmd_compare(compare(rec_home.join(CACHE_PREFIX), folder.clone()), &log())
    })
    .expect_err("an uncovered record cannot answer the question");
    let msg = format!("{:#}", err);
    assert!(msg.contains("girpr-cache"), "names the record:\n{msg}");
    assert!(msg.contains("a.txt"), "and an example path:\n{msg}");
    assert!(msg.contains("girsync update"), "and a remedy:\n{msg}");

    assert_eq!(
        recs_of(&folder)["a.txt"].hashes.len(),
        0,
        "the folder side was never resolved: nothing hashed, nothing written"
    );
}

/// **A record that is not a folder's cache is offered no repopulation, and is
/// told why.**
///
/// A `girpr-cache-backup-*` copy is a record as far as the tool is concerned —
/// a comparison may be pointed at one — but no folder's `girpr-cache` is it, so
/// nothing the tool can run would rebuild it. The remedy must not name the
/// folder it happens to sit in: `girsync update --dir` there rebuilds that
/// folder's *own* cache, which is a different file, and the user would be sent
/// to fix the wrong thing.
///
/// And the message says so: a remedy list one line shorter is a question the
/// user cannot answer from the list alone.
#[test]
fn a_backup_record_is_offered_no_repopulation() {
    let t = temp_root("cmp_backup_rec");
    let rec_home = t.subdir("rec");
    let folder = t.subdir("live");
    for dir in [&rec_home, &folder] {
        wfile(dir, "a.txt", b"hello");
    }
    sync_mtime(&rec_home.join("a.txt"), &folder.join("a.txt"));
    // Only the record is the subject here: one real file, seeded stat-only.
    // The folder cache plays no part in the remedy wording, so it stays on the
    // in-memory backend rather than paying for a file-backed open.
    seed_file_cache(&rec_home, "a.txt", false);
    cmd_update(update_mem(folder.clone()), &log()).unwrap();
    // The backup: the same bytes, under a name that is not a folder's cache.
    let backup = rec_home.join("girpr-cache-backup-1");
    std::fs::copy(rec_home.join(CACHE_PREFIX), &backup).unwrap();

    let err = cmd_compare(compare_mem(backup.clone(), folder.clone()), &log())
        .expect_err("a record without the digest cannot answer the question");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("girpr-cache-backup-1"),
        "names the record it was pointed at:\n{msg}"
    );
    assert!(
        !msg.contains("girsync update"),
        "and offers no repopulation, because none would rebuild this file:\n{msg}"
    );
    assert!(
        msg.contains("not a folder's own cache"),
        "and says why there is none, so the shorter list is an answer:\n{msg}"
    );
    assert!(
        msg.contains("--hash-all-of none"),
        "the stat-only way out is still named:\n{msg}"
    );

    // The same tree, pointed at the folder's own cache, does get the command —
    // so the difference is the record's name and nothing else.
    let err = cmd_compare(
        compare_mem(rec_home.join(CACHE_PREFIX), folder.clone()),
        &log(),
    )
    .expect_err("the folder's own cache is short of the digest too");
    let msg = format!("{err:#}");
    assert!(
        msg.contains(&format!("girsync update --dir {}", rec_home.display())),
        "a record that is a folder's cache names the folder to repopulate:\n{msg}"
    );
}

/// `--no-trust-cached-hashes` on a **record** side must not make it uncovered.
///
/// Trust asks "re-read rather than reuse", and a record has nothing to re-read:
/// it has no filesystem. Folding trust into availability would make
/// `--no-trust-cached-hashes src` fatal for every record, including one holding
/// exactly the right digests alongside an unrequested algorithm.
///
/// Availability is `cached` plus `hashable`, and trust is absent from it on purpose.
#[test]
fn distrusting_a_record_does_not_make_it_uncovered() {
    let t = temp_root("cmp_notrust_rec");
    let rec_home = t.subdir("rec");
    let folder = t.subdir("live");
    for dir in [&rec_home, &folder] {
        wfile(dir, "a.txt", b"hello");
    }
    sync_mtime(&rec_home.join("a.txt"), &folder.join("a.txt"));
    // The record is what distrust is aimed at, so it stays a real seeded file.
    // The folder is only there to supply a matching side; its cache can be the
    // shared in-memory one without changing the availability rule under test.
    seed_file_cache(&rec_home, "a.txt", true);
    cmd_update(update_mem(folder.clone()), &log()).unwrap();

    let mut o = compare_mem(rec_home.join(CACHE_PREFIX), folder.clone());
    o.trust.no_trust_src = true;
    o.trust.no_trust_dst = true;
    assert_eq!(
        cmd_compare(o, &log()).unwrap(),
        0,
        "the record holds md5, so distrusting its cache changes nothing it owes"
    );
}

/// **A case-only pair exits `4`, even though `total_diff` is `0`.**
///
/// `Diff::total()` deliberately excludes `case_mismatch` and `Diff::is_empty()`
/// consults it; `report_diff` computes the exit code from `is_empty()`. The
/// predicate divergence is unit-tested, and the record shape is asserted
/// elsewhere, but nothing pinned the *exit code*: a `report_diff` changed to use
/// `total()` would still pass every existing case-only test and silently turn a
/// case-only audit into "equal".
///
/// Asserting both halves is the point - the summary must say `total_diff=0`
/// while the process says `4`. Either one alone can be true for the wrong
/// reason.
#[test]
fn a_case_only_pair_exits_four_with_total_diff_zero() {
    let t = temp_root("case_only_exit");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    wfile(&src, "a.txt", b"identical bytes");
    wfile(&dst, "A.txt", b"identical bytes");
    sync_mtime(&src.join("a.txt"), &dst.join("A.txt"));

    // Records and exit code are the subject; no cache file is asserted, so the
    // shared in-memory backend keeps this case off the 1 MB redb file.
    let out = crate::common::run_args_mem([
        "compare",
        "--src",
        &src.display().to_string(),
        "--dst",
        &dst.display().to_string(),
        "--output",
        "json",
    ]);
    assert_eq!(
        out.code, 4,
        "a case-only difference is a difference: {:?}",
        out.error
    );

    let recs = crate::common::values(&out);
    let summary = crate::common::summary_of(&recs);
    assert_eq!(
        summary["case_mismatch"], 1,
        "the pair is a casing difference: {summary}"
    );
    assert_eq!(
        summary["total_diff"], 0,
        "and `total()` does not count it: {summary}"
    );
}
