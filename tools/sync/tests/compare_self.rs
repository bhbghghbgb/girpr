//! End-to-end runs of `cmd_compare_self` on the real filesystem. The
//! cache backend is chosen per case: the memory helpers serve a case
//! that asserts a verdict or the synced tree, and the file backend is
//! kept only where the cache file, its path or bytes, its existence, a
//! backup, a record input, or a durable-commit hook is the subject.

use std::path::{Path, PathBuf};

use crate::common::{
    age, compare_mem, log, recs_of, strip_algo, sync_mem, sync_mtime, temp_root, update,
    update_mem, wfile,
};
use girsync::cache::CACHE_PREFIX;
use girsync::{CommonOpts, CompareSelfOpts, cmd_compare, cmd_compare_self, cmd_sync, cmd_update};

fn self_compare(dir: PathBuf) -> CompareSelfOpts {
    CompareSelfOpts {
        dir,
        no_trust_cached_hashes: false,
        common: crate::common::opts_mem(),
    }
}

/// [`self_compare`] against the real file, for the one case that must prove a
/// missing cache is refused and remains missing.
fn self_compare_file(dir: PathBuf) -> CompareSelfOpts {
    CompareSelfOpts {
        common: crate::common::opts(),
        ..self_compare(dir)
    }
}

/// Re-pin a file's mtime to the stamp the cache recorded, so size+mtime match
/// again after a rewrite of the same length.
fn restore_recorded_mtime(dir: &Path, rel: &str) {
    let want = recs_of(dir)[rel].mtime_ns;
    let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(want as u64);
    std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join(rel))
        .unwrap()
        .set_modified(stamp)
        .unwrap();
}

#[test]
fn run_compare_self_is_clean_after_update() {
    let t = temp_root("cs_clean");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    wfile(&dir, "sub/b.txt", b"world");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();

    assert_eq!(cmd_compare_self(self_compare(dir), &log()).unwrap(), 0);
}

#[test]
fn run_compare_self_reports_drift_with_record_as_src() {
    let t = temp_root("cs_drift");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    wfile(&dir, "sub/b.txt", b"world");
    std::fs::create_dir_all(dir.join("empty")).unwrap();
    cmd_update(update_mem(dir.clone()), &log()).unwrap();

    // A new file and a deleted one. The record is the src side, so the path it
    // never learned is EXTRA and the one it still holds is MISSING.
    wfile(&dir, "added.txt", b"new");
    std::fs::remove_file(dir.join("sub/b.txt")).unwrap();

    assert_eq!(cmd_compare_self(self_compare(dir), &log()).unwrap(), 4);
}

/// The whole point of the command: reporting drift must not repair it. A plain
/// `compare` of a record against its own folder would do exactly that, so the
/// cache would come back clean and the next run would have nothing left to
/// report.
#[test]
fn run_compare_self_leaves_the_cache_exactly_as_it_found_it() {
    let t = temp_root("cs_nowrite");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    let before = recs_of(&dir);

    wfile(&dir, "added.txt", b"new");
    std::fs::remove_file(dir.join("a.txt")).unwrap();
    assert_eq!(
        cmd_compare_self(self_compare(dir.clone()), &log()).unwrap(),
        4
    );

    assert_eq!(recs_of(&dir), before, "cache untouched");
    // Reporting it a second time must report it again, not find it fixed.
    assert_eq!(
        cmd_compare_self(self_compare(dir.clone()), &log()).unwrap(),
        4,
        "the same drift is still there on a rerun"
    );
    assert_eq!(recs_of(&dir), before);
}

/// A file whose size+mtime still match must be hashed against nothing, not against
/// the record's own digest. Sharing the record's cache would make the content
/// comparison the record compared with itself, and this would report "in step".
///
/// Same length, mtime put back: nothing but the bytes differ, and no stat can
/// tell. This is the pair the command exists for, and it is why the disk side is
/// scanned against an empty handle rather than the record's.
#[test]
fn hidden_content_drift_is_reported_without_a_flag() {
    let t = temp_root("cs_hidden");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    let before = recs_of(&dir);

    wfile(&dir, "a.txt", b"world");
    restore_recorded_mtime(&dir, "a.txt");

    assert_eq!(
        cmd_compare_self(self_compare(dir.clone()), &log()).unwrap(),
        4,
        "the audit must read the folder, not re-read the record"
    );
    assert_eq!(recs_of(&dir), before, "reading it changes nothing");
}

/// The disk side is cache-free, so a preserved stat means the file is rehashed and
/// that drift is already reported — `--no-trust-cached-hashes` has nothing left to
/// change.
///
/// The flag stays on the CLI because a script passing it everywhere must keep
/// working, which is a claim about *accepting* it, so that is what this asserts:
/// same verdict either way, and still no writes.
#[test]
fn the_no_trust_flag_is_redundant_here_rather_than_a_second_mode() {
    let t = temp_root("cs_flag");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    let before = recs_of(&dir);
    wfile(&dir, "a.txt", b"world");
    restore_recorded_mtime(&dir, "a.txt");

    let mut o = self_compare(dir.clone());
    o.no_trust_cached_hashes = true;
    assert_eq!(
        cmd_compare_self(o, &log()).unwrap(),
        4,
        "accepted, and the same answer the default gives"
    );
    assert_eq!(recs_of(&dir), before, "still writes nothing");
}

/// The records an in-process `compare-self` run reported.
///
/// `cmd_compare_self` returns an exit code, so the records *are* the result, and a
/// case that cares which ones appeared has to read them from somewhere. Parsing
/// the same argv the binary took keeps `--case-sensitive` defaulting to **off**,
/// so this is insensitive mode.
fn records(dir: &Path) -> Vec<serde_json::Value> {
    // This one case asserts the records a `compare-self` run reported, not the
    // cache file. Its fixture warms with `update_mem` so the rows `recs_of` reads
    // are the same shared in-memory entry this run sees.
    let out = crate::common::run_args_mem([
        "compare-self",
        "--dir",
        &dir.display().to_string(),
        "--output",
        "json",
    ]);
    // Exit 4 is the *answer* here, not a failure: it means "the cache has drifted",
    // which is exactly what these fixtures arrange. Only 0 and 4 are success here;
    // anything else is the command refusing to run (3), and there is then no report.
    assert!(
        matches!(out.code, 0 | 4),
        "compare-self failed: {:?}",
        out.error
    );
    crate::common::values(&out)
}

/// The `path` of every `event`, sorted, so an assertion names what was reported
/// without restating the report order.
fn paths(recs: &[serde_json::Value], event: &str) -> Vec<String> {
    let mut v: Vec<String> = recs
        .iter()
        .filter(|r| r["event"] == event)
        .map(|r| r["path"].as_str().unwrap_or_default().to_string())
        .collect();
    v.sort();
    v
}

/// Case-only pairing, insensitive mode. The disk side does not adopt the record's
/// alternate-cased row, so `Case.txt` on disk and `case.txt` in the record are two
/// independent sides of a pair the planner matches by the folded key.
///
/// The content differs at the same length and the mtime is restored, so size and
/// mtime agree and only a digest can decide: the pair is both a `CASE-MISMATCH`
/// *and* `CHANGED`, from the one `diff_maps` pass. Which is why this uses different
/// bytes rather than the identical bytes every other case-only fixture in the
/// suite uses — identical bytes would make the digest agree and prove nothing about
/// the `CHANGED` half.
#[test]
fn a_case_only_pair_with_differing_content_is_changed_as_well_as_case_mismatched() {
    let t = temp_root("cs_case");
    let dir = t.subdir("w");
    wfile(&dir, "case.txt", b"payload");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    let before = recs_of(&dir);

    // A rename on disk plus a same-length rewrite, with the stat put back, so the
    // pair is undecided and the digest is the only thing that can settle it.
    std::fs::rename(dir.join("case.txt"), dir.join("Case.txt")).unwrap();
    wfile(&dir, "Case.txt", b"PAYLOAD");
    restore_recorded_mtime(&dir, "case.txt");

    let recs_out = records(&dir);
    let mismatch: Vec<_> = recs_out
        .iter()
        .filter(|r| r["event"] == "case-mismatch")
        .map(|r| (r["src"].as_str().unwrap(), r["dst"].as_str().unwrap()))
        .collect();
    assert_eq!(
        mismatch,
        vec![("case.txt", "Case.txt")],
        "the casing difference is still reported: {recs_out:?}"
    );
    assert_eq!(
        paths(&recs_out, "changed"),
        vec!["case.txt"],
        "and so is the content disagreement, which only a digest can see"
    );
    assert_eq!(recs_of(&dir), before, "still writes nothing");
}

/// `--hash-all-of none` still means "decide by size+mtime", and it is the only cheap
/// way to run this audit — an in-step folder is otherwise read in full, because
/// every one of its pairs is undecided.
///
/// The contrast with `hidden_content_drift_is_reported_without_a_flag` is the
/// point: on the same fixture the default reports `CHANGED` and this reports
/// clean, and both are correct, because `none` is a request for a
/// stat-only audit rather than a weaker version of the same one.
#[test]
fn hash_none_is_a_stat_only_audit_and_still_runs() {
    let t = temp_root("cs_nonone");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    wfile(&dir, "sub/b.txt", b"world");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    let before = recs_of(&dir);

    // Content drift under a preserved stat: invisible to a stat-only audit.
    wfile(&dir, "a.txt", b"world");
    restore_recorded_mtime(&dir, "a.txt");

    let mut o = self_compare(dir.clone());
    o.common = CommonOpts {
        algos: vec![],
        ..crate::common::opts_mem()
    };
    assert_eq!(
        cmd_compare_self(o, &log()).unwrap(),
        0,
        "size and mtime agree, which is the whole of what was asked for"
    );

    // And it still sees the drift it is meant to see.
    wfile(&dir, "a.txt", b"a much longer body");
    assert_eq!(
        cmd_compare_self(self_compare(dir.clone()), &log()).unwrap(),
        4,
        "a size difference needs no digest either way"
    );
    assert_eq!(recs_of(&dir), before, "still writes nothing");
}

/// A record that cannot supply a digest the run asked for must **fail**, not
/// degrade.
///
/// The degradation is the dangerous part and it is silent: `hashes_differ` skips
/// any algorithm either side lacks, so an uncovered pair falls back to the size
/// and mtime that already agreed, and the audit reports a confident "in step"
/// about content it never read. With the disk side cache-free that silence is not
/// masked by a tautology, so it is visible — and visible as a *wrong answer*,
/// which is worse than an error.
#[test]
fn an_uncovered_record_fails_rather_than_degrading_to_size_and_mtime() {
    let t = temp_root("cs_cover");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    strip_algo(&dir, "a.txt", "md5");

    let err = cmd_compare_self(self_compare(dir.clone()), &log()).unwrap_err();
    let msg = format!("{:#}", err);
    // Four signals, or the user cannot act: which record, how many paths,
    // one example path with the algorithm it lacks, per-algorithm coverage, and
    // a remedy.
    for (what, needle) in [
        ("the record under audit", "girpr-cache"),
        ("an example path", "a.txt"),
        ("the algorithm it lacks", "md5"),
        ("a remedy", "girsync update"),
    ] {
        assert!(msg.contains(needle), "message should name {what}:\n{msg}");
    }
    assert!(
        msg.contains("0/1"),
        "per-algorithm coverage, and it says zero covered:\n{msg}"
    );
}

/// **Scoped to the undecided set**, which is the rule that keeps this check from
/// failing runs that are perfectly answerable.
///
/// The row is stripped of its digest *and* the file is aged, so the pair differs
/// in stat — which means size and mtime have already decided it and no digest was
/// ever required. A whole-record preflight would fail here; the coverage
/// requirement is a property of a (path, side) pair inside the undecided set, never
/// of the record as a whole.
#[test]
fn a_stat_differing_pair_needs_no_coverage_so_a_stripped_row_is_just_changed() {
    let t = temp_root("cs_cover_differ");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    wfile(&dir, "b.txt", b"world");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    // `b.txt` loses its digest *and* its stat, so it is already decided.
    strip_algo(&dir, "b.txt", "md5");
    age(&dir, "b.txt", 60);

    assert_eq!(
        cmd_compare_self(self_compare(dir.clone()), &log()).unwrap(),
        4,
        "b.txt is CHANGED by stat, so the missing digest is not in question"
    );
    assert_eq!(
        recs_of(&dir)["b.txt"].hashes.len(),
        0,
        "and the row is untouched"
    );
}

/// **The failure mode is reachable by an ordinary workflow, and this is the route.**
///
/// `update` the folder, let a file appear, then `sync` the folder *as src*. The
/// sync's phase A has no cached row for the newcomer, so it records the current
/// stat and **no digest** — correctly, because the pair was decided by presence
/// and needed no digest. The row is now stat-only and *fresh*, so nothing will
/// ever fill it in on its own. The next `compare-self` finds a stat-equal,
/// undecided pair on a record that cannot answer it.
///
/// Reporting an uncovered pair as equal is the false-clean this check exists to
/// stop, so the test uses a real `sync` rather than `strip_algo` — a hand-stripped
/// digest is a hypothetical, a stat-only row written by a lazy scan is Tuesday.
#[test]
fn a_lazy_sync_can_leave_a_record_that_cannot_answer_and_that_is_now_an_error() {
    let t = temp_root("cs_lazy_route");
    let src = t.subdir("src");
    let dst = t.subdir("dst");
    for i in 0..2 {
        wfile(&src, &format!("f{i}.txt"), format!("body {i}").as_bytes());
        wfile(&dst, &format!("f{i}.txt"), format!("body {i}").as_bytes());
    }
    sync_mtime(&src.join("f0.txt"), &dst.join("f0.txt"));
    sync_mtime(&src.join("f1.txt"), &dst.join("f1.txt"));
    cmd_update(update_mem(src.clone()), &log()).unwrap();
    // Arrives after the update, so src's cache has no row for it at all.
    wfile(&src, "late.txt", b"late arrival");
    cmd_sync(sync_mem(src.clone(), dst), &log()).unwrap();

    // The row exists, carries the file's current stat, and has no digest. Fresh,
    // because it was taken from disk: this is not a stale entry.
    let late = &recs_of(&src)["late.txt"];
    assert!(
        late.hashes.is_empty(),
        "phase A recorded stat only: {late:?}"
    );
    assert_eq!(late.size, 12, "and the stat it recorded is the file's own");

    let err = cmd_compare_self(self_compare(src.clone()), &log())
        .expect_err("the audit cannot answer for the newcomer, and says so");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("late.txt"),
        "names the one uncovered path:\n{msg}"
    );
    assert!(
        msg.contains("girsync update --dir"),
        "and the remedy is one command:\n{msg}"
    );
    // The folder to run that remedy on is the parent of the record's path, so
    // the message has to name the record *by* that path. A check that the
    // folder's own path appears would be weaker than it looks: the record's
    // path starts with the folder's, so it would hold for any message naming
    // the record at all — including one that named no folder the user could
    // run the command on.
    let want = format!("\n  src: record {}\n", src.join(CACHE_PREFIX).display());
    assert!(
        msg.contains(&want),
        "and the label names the record whose parent is the folder to run it on:\n{msg}"
    );
    // And the remedy names that folder itself, so the line is a command that
    // can be pasted as it stands rather than one with a placeholder in it.
    let remedy = format!("girsync update --dir {}", src.display());
    assert!(
        msg.contains(&remedy),
        "and the remedy names the folder to run it on:\n{msg}"
    );
    // And the covered paths are counted, so the user can see this is 1 of N
    // rather than a whole broken record.
    assert!(msg.contains("2/3"), "per-algorithm coverage:\n{msg}");

    // The remedy works, and this is the point of the test: one command, and the
    // audit answers again.
    cmd_update(update_mem(src.clone()), &log()).unwrap();
    assert_eq!(
        cmd_compare_self(self_compare(src), &log()).unwrap(),
        0,
        "after update the record covers every undecided pair"
    );
}

/// **The same side is named the same way by both commands.** A record side is
/// `record <path>`, and the path says which folder it belongs to: it is
/// `<folder>/girpr-cache`, so the folder is its parent, and the remedy the
/// message ends with is where that folder belongs.
///
/// One spelling, not two, because a user reading two messages about one record
/// has to recognise it as the same record — and a second spelling is a drift
/// they have to notice rather than one they can ignore.
#[test]
fn a_record_side_is_named_the_same_way_by_both_commands() {
    let t = temp_root("cs_label");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    // The row loses the digest the run asks for, so the record is short of it
    // and the coverage error has a side to name.
    strip_algo(&dir, "a.txt", "md5");

    let err = cmd_compare_self(self_compare(dir.clone()), &log()).unwrap_err();
    let msg = format!("{err:#}");
    let want = format!("\n  src: record {}\n", dir.join(CACHE_PREFIX).display());
    assert!(
        msg.contains(&want),
        "compare-self names the record by its path and nothing else:\n{msg}"
    );

    // The same spelling from `compare`, whose record side is another folder's
    // cache read as an input.
    let rec_home = t.subdir("rec");
    let live = t.subdir("live");
    wfile(&rec_home, "a.txt", b"hello");
    wfile(&live, "a.txt", b"hello");
    sync_mtime(&rec_home.join("a.txt"), &live.join("a.txt"));
    cmd_update(update(rec_home.clone()), &log()).unwrap();
    strip_algo(&rec_home, "a.txt", "md5");

    let err = cmd_compare(
        compare_mem(rec_home.join(CACHE_PREFIX), live.clone()),
        &log(),
    )
    .unwrap_err();
    let msg = format!("{err:#}");
    let want = format!(
        "\n  src: record {}\n",
        rec_home.join(CACHE_PREFIX).display()
    );
    assert!(
        msg.contains(&want),
        "compare names the record the same way:\n{msg}"
    );
    // And the remedy names the folder to run it on, from `compare` as well:
    // the folder is the record's parent, whichever command reported it.
    let remedy = format!("girsync update --dir {}", rec_home.display());
    assert!(
        msg.contains(&remedy),
        "and the remedy names the same folder:\n{msg}"
    );
}

/// `--hash-all-of none` is a request for a stat-only audit, not a coverage
/// failure — so the same stripped record that fails above passes here.
///
/// This needs no special case in the planner: an empty request means there is
/// nothing to cover, and the early return for `none` is reached before the
/// coverage check could fire. The test is here because "no special case" is the
/// kind of claim that stops being true without one.
#[test]
fn hash_none_is_not_a_coverage_failure() {
    let t = temp_root("cs_cover_none");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");
    cmd_update(update_mem(dir.clone()), &log()).unwrap();
    strip_algo(&dir, "a.txt", "md5");

    let mut o = self_compare(dir.clone());
    o.common = CommonOpts {
        algos: vec![],
        ..crate::common::opts_mem()
    };
    assert_eq!(
        cmd_compare_self(o, &log()).unwrap(),
        0,
        "nothing was asked for, so nothing is uncovered"
    );
}

#[test]
fn run_compare_self_rejects_a_missing_cache_and_ignore_cache() {
    let t = temp_root("cs_reject");
    let dir = t.subdir("w");
    wfile(&dir, "a.txt", b"hello");

    // No cache yet: an audit with no subject, and creating one would make the
    // first run vacuously clean.
    let err = cmd_compare_self(self_compare_file(dir.clone()), &log()).unwrap_err();
    assert!(
        format!("{:#}", err).contains("update"),
        "the error should say how to make one: {:#}",
        err
    );
    assert!(!dir.join(CACHE_PREFIX).exists(), "nothing was created");

    cmd_update(update(dir.clone()), &log()).unwrap();

    // --ignore-cache would delete the record under audit.
    let mut o = self_compare_file(dir.clone());
    o.common = CommonOpts {
        ignore_cache: true,
        ..crate::common::opts()
    };
    assert!(cmd_compare_self(o, &log()).is_err());
    assert!(dir.join(CACHE_PREFIX).exists(), "the cache survived");

    // Not a folder.
    let file = t.subdir("afile");
    wfile(&file, "x.txt", b"x");
    assert!(cmd_compare_self(self_compare_file(file.join("x.txt")), &log()).is_err());
}
