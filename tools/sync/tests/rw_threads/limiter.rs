//! The limiter itself, contended.
//!
//! Every setting must resolve the same trees to the same effective maps and the same
//! `ScanStats`. Compared whole rather than field by field, so a counter added later
//! cannot diverge between settings without this noticing.

use super::*;
use girsync::commands::side_label;
use girsync::effective::side_folder;

/// Remove both caches so the next resolution is a cold run over the *same* bytes.
///
/// The alternative — build a fresh pair per setting — would make the whole test
/// vacuous: `wfile` stamps each file at write time, so two "identical" fixtures
/// have different mtimes, and `EffRec` carries `mtime_ns`. The maps would then
/// differ for a reason that has nothing to do with the limiter, and a loose
/// assertion would wave it through. One pair, re-resolved cold, is the only shape
/// in which map equality means what it says.
fn drop_caches(src: &Path, dst: &Path) {
    for dir in [src, dst] {
        let cache = dir.join(CACHE_PREFIX);
        // Both stores: the suite runs on the memory backend, whose rows are not a
        // file, and `remove_file` on a path that was never written is a no-op.
        CacheDb::forget_memory_cache(&cache);
        std::fs::remove_file(cache).ok();
    }
}

/// Plan both sides, the way `cmd_compare` does.
fn plan_both<'a>(
    so: &'a OpenSide,
    do_: &'a OpenSide,
    common: &CommonOpts,
    s: &girsync::effective::Side,
    d: &girsync::effective::Side,
) -> girsync::planner::PairPlan {
    // Built by the same helper the commands use, so a test cannot keep a second
    // spelling of how a side is named.
    let (s_label, d_label) = (side_label(s), side_label(d));
    plan_pairs(
        SideRequest {
            entries: &so.phase_a.map,
            algos: &common.algos,
            no_trust: false,
            cap: so.cap,
            label: &s_label,
            repopulate: side_folder(s),
        },
        SideRequest {
            entries: &do_.phase_a.map,
            algos: &common.algos,
            no_trust: false,
            cap: do_.cap,
            label: &d_label,
            repopulate: side_folder(d),
        },
        CasePairing::from(common.case_sensitive),
        common.hash_mode,
        common.stat,
    )
    .unwrap_or_else(|e| panic!("two folders cannot fail coverage: {e:#}"))
}

const OPEN_MODE: ScanMode = ScanMode::new(false, false);

/// Resolve both sides at once, exactly as `cmd_compare` does, under `limits`.
fn resolve_overlapping(
    src: &Path,
    dst: &Path,
    common: &CommonOpts,
    limits: RwLimits,
) -> (Resolved, Resolved) {
    let rw = RwRuntime::new(limits).unwrap();
    let (s, d) = (classify(src), classify(dst));
    ensure_distinct_sides(&s, &d).unwrap();
    let mut so = open_side(&s, common, OPEN_MODE).unwrap();
    let mut do_ = open_side(&d, common, OPEN_MODE).unwrap();
    let plans = plan_both(&so, &do_, common, &s, &d);
    let (src_res, dst_res) = resolve_sides_concurrently(
        || resolve_side(&mut so, OPEN_MODE, &plans.src, RwSide::Src, &rw),
        || resolve_side(&mut do_, OPEN_MODE, &plans.dst, RwSide::Dst, &rw),
    );
    let sm = src_res.unwrap_or_else(|e| panic!("resolving src: {e:#}"));
    let dm = dst_res.unwrap_or_else(|e| panic!("resolving dst: {e:#}"));
    ((sm.map, sm.stats), (dm.map, dm.stats))
}

/// Resolve one side after the other, under a serial runtime.
fn resolve_sequential(src: &Path, dst: &Path, common: &CommonOpts) -> (Resolved, Resolved) {
    let rw = serial_rw();
    let (s, d) = (classify(src), classify(dst));
    ensure_distinct_sides(&s, &d).unwrap();
    let mut so = open_side(&s, common, OPEN_MODE).unwrap();
    let mut do_ = open_side(&d, common, OPEN_MODE).unwrap();
    let plans = plan_both(&so, &do_, common, &s, &d);
    let sm = resolve_side(&mut so, OPEN_MODE, &plans.src, RwSide::Src, &rw).unwrap();
    let dm = resolve_side(&mut do_, OPEN_MODE, &plans.dst, RwSide::Dst, &rw).unwrap();
    ((sm.map, sm.stats), (dm.map, dm.stats))
}

/// **Every rw setting answers the same question.**
///
/// One fixture, re-resolved cold at every shape, and for each: the two effective
/// maps — digests included — and the two `ScanStats`, compared whole against the
/// serial run.
///
/// Comparing maps rather than printed verdicts is the stronger claim and the
/// deliberate one. Two runs can agree on every `CHANGED` line while having hashed
/// a different set of files and reached the same conclusion by luck; the maps hold
/// the digests themselves, so they cannot agree that way.
#[test]
fn every_rw_setting_answers_the_same_question() {
    let t = temp_root("rw_same");
    let (src, dst) = fixture(&t);
    let common = crate::common::opts_mem();

    drop_caches(&src, &dst);
    let baseline = resolve_overlapping(&src, &dst, &common, RwLimits::default());
    // Proportional to the pad count (the old guard was >50 of 96 pads). Every
    // pad is a stat-equal pair that only a digest can settle, so this still
    // demands that a real majority of them were hashed on the src side.
    assert!(
        baseline.0.1.hashed > pad_count() / 2,
        "the fixture must force real hashing (src hashed {}), or the comparison \
         below is vacuous",
        baseline.0.1.hashed
    );

    for (name, limits) in settings() {
        drop_caches(&src, &dst);
        let got = resolve_overlapping(&src, &dst, &common, limits);
        assert_eq!(got.0.0, baseline.0.0, "{name}: src effective map differs");
        assert_eq!(got.1.0, baseline.1.0, "{name}: dst effective map differs");
        assert_eq!(
            got.0.1, baseline.0.1,
            "{name}: src counters differ, so this setting read a different set of \
             files"
        );
        assert_eq!(got.1.1, baseline.1.1, "{name}: dst counters differ");
    }
}

/// **An overlapping resolve agrees with a sequential one.**
///
/// Distinct from the test above on purpose. That varies the *limits* with the call
/// shape fixed; this varies the *call shape* — the commands' overlapping
/// `resolve_sides_concurrently` against a straight sequential resolve — with the
/// limits fixed. Pinning only the limits would leave the threading itself
/// unasserted, and a scheduling change is exactly the kind that leaves the answer
/// intact.
///
/// Two `redb::WriteTransaction`s are also open against two caches at the same
/// time here, which is the only place in the test suite that happens.
#[test]
fn an_overlapping_resolve_agrees_with_a_sequential_one() {
    let t = temp_root("rw_overlap");
    let (src, dst) = fixture(&t);
    let common = crate::common::opts_mem();

    drop_caches(&src, &dst);
    let concurrent = resolve_overlapping(
        &src,
        &dst,
        &common,
        RwLimits::Split {
            src: nz(4),
            dst: nz(4),
        },
    );

    drop_caches(&src, &dst);
    let sequential = resolve_sequential(&src, &dst, &common);

    assert_eq!(
        concurrent.0.0, sequential.0.0,
        "src map is the same either way"
    );
    assert_eq!(
        concurrent.1.0, sequential.1.0,
        "dst map is the same either way"
    );
    assert_eq!(
        concurrent.0.1, sequential.0.1,
        "src counters are the same either way"
    );
    assert_eq!(
        concurrent.1.1, sequential.1.1,
        "dst counters are the same either way"
    );
}

/// **Every hashed row is persisted, with the digest the run returned.**
///
/// The other half of "same question", aimed at the cache side of the resolve. A
/// row lost on the way to the shared batch handle would still produce a correct map
/// for *this* run and a stale cache for the *next* one — invisible to any test that
/// only reads the run's output.
///
/// So this asserts the persisted rows rather than the returned map, under wide
/// enough limits that the mutex is genuinely contended rather than exercised by a
/// single worker.
#[test]
fn every_hashed_row_is_persisted_with_its_digest() {
    let t = temp_root("rw_rows");
    let (src, dst) = fixture(&t);
    // The rows are the subject, not the redb file: `recs_of` reads the same
    // shared memory cache the resolve wrote.
    let common = crate::common::opts_mem();

    drop_caches(&src, &dst);
    let ((smap, _), _) = resolve_overlapping(
        &src,
        &dst,
        &common,
        RwLimits::Split {
            src: nz(4),
            dst: nz(4),
        },
    );

    let rows = recs_of(&src);
    for (rel, rec) in &smap {
        let row = rows
            .get(rel)
            .unwrap_or_else(|| panic!("{rel} was hashed but left no cache row"));
        assert_eq!(
            rec.hashes, row.hashes,
            "{rel}: the persisted row disagrees with the map the run returned"
        );
        assert_eq!(rec.size, row.size, "{rel}: size disagrees");
        assert_eq!(rec.mtime_ns, row.mtime_ns, "{rel}: mtime disagrees");
    }
    // And nothing the tree does not hold was invented.
    for rel in rows.keys() {
        assert!(
            smap.contains_key(rel),
            "{rel} has a cache row but is not in the resolved map"
        );
    }
}

/// **Concurrent two-permit acquisition terminates, and admits only what it should.**
///
/// `split(1,1)` is the only shape in which a copy has to take *two* permits, src
/// before dst, and therefore the only one in which this crate can block a thread
/// on another's progress. If the acquisition order in
/// [`RwLimiter::acquire_copy`](girsync::rw::RwLimiter::acquire_copy) ever inverted,
/// this would hang rather than fail — so it guards a property nothing else can
/// observe.
///
/// The arrangement matters. Every thread reaches a barrier **before** asking for
/// its permit, so all eight are genuinely contending rather than accidentally
/// serialised by scheduling, and each holds what it took briefly so the others
/// have to wait. A barrier *after* acquiring would be a different test entirely:
/// under these limits exactly one thread can get past it, so it would deadlock
/// rather than measure anything.
///
/// The counter turns "it finished" into "it let everyone through". A run that
/// deadlocked would hang; one that quietly degraded to a single-permit copy would
/// let `peak` reach 2 and fail here.
#[test]
fn concurrent_copies_admit_only_what_the_limits_allow() {
    let threads = 8usize;
    let rw = RwRuntime::new(RwLimits::Split {
        src: nz(1),
        dst: nz(1),
    })
    .unwrap();
    assert_eq!(rw.limits().pool_size(), 2, "one worker per permit, no more");

    let start = Barrier::new(threads);
    let in_flight = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let rw = &rw;
        for _ in 0..threads {
            let (start, in_flight, peak) = (&start, &in_flight, &peak);
            scope.spawn(move || {
                start.wait();
                let _copy = rw.acquire_copy();
                let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(5));
                in_flight.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });

    assert_eq!(
        peak.load(Ordering::SeqCst),
        1,
        "split(1,1) admits exactly one copy: it needs both permits, and there is \
         one of each"
    );
    assert_eq!(
        rw.limiter().in_flight(RwSide::Src),
        0,
        "every permit came back, or the next copy would wait forever"
    );
    assert_eq!(rw.limiter().in_flight(RwSide::Dst), 0);
}

/// **A copy is bounded by its tighter side, because it draws on both.**
///
/// Under `split(2,1)` one copy leaves a spare src permit and no dst permit, so a
/// second copy cannot start even though src has room — the dst budget is what
/// binds. That is the observable consequence of a copy consuming *both* permits,
/// and it is what makes `--rw-dual-drive` (`split(1,1)`) run copies one at a time
/// while letting the two sides' hash phases overlap.
///
/// The *order* those two permits are taken in is not observable from here — no
/// external probe can tell `src → dst` from `dst → src` without instrumenting the
/// limiter. It is a structural invariant stated at
/// [`RwLimiter::acquire_copy`](girsync::rw::RwLimiter::acquire_copy), and what is
/// testable about it is that the wait-for graph it creates terminates, which is
/// what `concurrent_copies_admit_only_what_the_limits_allow` does.
#[test]
fn a_copy_is_bounded_by_its_tighter_side() {
    let rw = RwRuntime::new(RwLimits::Split {
        src: nz(2),
        dst: nz(1),
    })
    .unwrap();

    let _first = rw.acquire_copy();
    assert_eq!(rw.limiter().in_flight(RwSide::Src), 1, "src permit spent");
    assert_eq!(rw.limiter().in_flight(RwSide::Dst), 1, "dst permit spent");
    assert!(
        rw.limiter().try_acquire(RwSide::Src).is_some(),
        "src has a spare permit, so src is not what is binding"
    );
    assert!(
        rw.limiter().try_acquire(RwSide::Dst).is_none(),
        "dst is exhausted, so a second copy cannot start however much src has left"
    );

    drop(_first);
    assert!(
        rw.limiter().try_acquire(RwSide::Src).is_some(),
        "and both permits came back"
    );
    assert!(rw.limiter().try_acquire(RwSide::Dst).is_some());
}
