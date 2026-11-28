//! **Phase C** — hash what the planner asked for, and finalize the map.
//!
//! The only phase that opens a file, and it opens exactly the ones
//! [`HashPlan`] names. Three entry points, because a side is not one thing:
//! [`resolve_folder`] reads, [`resolve_record`] does not have anything to read,
//! and [`resolve_side`] picks between them.

use anyhow::{Context, Result, anyhow};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use tracing::{debug, info, trace};

use girsync_leaves::heartbeat::Heartbeat;

use crate::cache::{CacheDb, CacheWrite};
use crate::config::ScanMode;
use crate::hash::{CHUNK, DigestSet, hash_file_with_buf};
use crate::planner::HashPlan;
use crate::rw::{RwRuntime, RwSide};
use crate::util::elapsed_s;

use super::entry::{EffRec, ScanStats, SideEntry, SideScan, merge_row};
use super::side::{OpenSide, Side};

/// Diagnostic view of a hash result's known algorithm names.
///
/// `trace!` is lazy, but when it is on this ran once per hashed file. The old
/// field collected a `Vec<HashAlg>` inside `Result::map`; this writes the names
/// straight into the record instead. The spelling stays exactly the one the
/// `Result` had — `Ok(["md5", ...])` or `Err(...)` — so a log grep cannot tell
/// the difference.
struct AlgoNames<'a, E>(std::result::Result<&'a DigestSet, &'a E>);

impl<E: std::fmt::Debug> std::fmt::Debug for AlgoNames<'_, E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Ok(set) => {
                f.write_str("Ok(")?;
                let mut list = f.debug_list();
                for (algo, _) in set.iter() {
                    list.entry(&algo);
                }
                list.finish()?;
                f.write_str(")")
            }
            Err(e) => f.debug_tuple("Err").field(&e).finish(),
        }
    }
}

/// **Phase C.** Hash what the plan asked for, and finalize each path's map entry.
///
/// This is the only phase that opens a file, and it opens exactly the ones
/// [`HashPlan`] names — no more, so a stat-mismatch short circuit in the planner
/// is worth real I/O; no fewer, so a digest the diff will compare is always
/// present on both sides.
///
/// A path the plan leaves alone is finalized from what phase A carried, and
/// costs no write: its row is already correct. A path that is hashed is written
/// through `merge_row`, which is the same write rule phase A used, so the two
/// phases cannot spell it differently.
///
/// ## Reads in parallel, each row written as its hash lands
///
/// [`crate::cache::CacheWrite`] owns a live `redb::WriteTransaction`, so it is not
/// `Sync`. The phase wraps it in a mutex — the same shape the copy phase uses — and
/// each worker writes its own row as soon as its hash verifies:
///
/// 1. the worker hashes one path, holding one permit on `side`'s counter;
/// 2. it releases the permit, takes the mutex, writes the row through the batch
///    handle, and inserts the `EffRec` into the map.
///
/// A `put` is one table insert, so the hand-off is per file rather than a queue, and
/// [`crate::cache::CommitLimits`] is checked on every completed digest instead of
/// once per window of them. At most one digest per pool thread is in flight, so the
/// hand-off buffer is bounded by the pool; the map the phase returns is tree-sized,
/// as it has to be.
///
/// The permit is released before the mutex is taken. A worker waiting on the cache
/// lock therefore holds no permit, and the cache lock is never nested with another;
/// the rw wait-for graph is unchanged.
///
/// **Write order is not a promise.** Rows land in completion order. That cannot
/// change a decision: the effective map is a `HashMap` and the planner looks paths
/// up by key, and the cache is a keyed table, so a later read sees the same rows
/// whatever order they were inserted in. What it does drop is byte-for-byte
/// reproducibility of `girpr-cache`: redb's physical layout can depend on insertion
/// order. Nothing consumes those bytes as a contract — the byte-identity promises
/// are about dry runs doing no writes at all.
///
/// A failure is the first one to finish rather than the lowest path: the run aborts,
/// and the rows in the uncommitted batch are dropped with it.
pub fn resolve_folder(
    root: &Path,
    cache: &CacheDb,
    mode: ScanMode,
    phase_a: &SideScan<SideEntry>,
    plan: &HashPlan,
    side: RwSide,
    rw: &RwRuntime,
) -> Result<SideScan> {
    let ScanMode { dry_run, .. } = mode;
    let t_eff = std::time::Instant::now();
    // The plan's own pending list: the paths this side still owes a digest for,
    // already filtered and already sorted.
    //
    // **Sorted even though writes are completion-ordered**: it gives the pool the
    // same starting order every run, so which paths are in flight when a failure
    // aborts the run does not depend on `HashMap` iteration order.
    //
    // **The plan names files this side's map holds.** Every entry the planner
    // writes comes from a file in `phase_a.map` — a directory is never planned,
    // and a path the map does not hold is not a path this side could read — so
    // the plan's pending list and the map's unsettled files are the same set.
    // The assertion below is that invariant said out loud, rather than assumed.
    let pending = plan.pending();
    debug_assert!(
        pending
            .iter()
            .all(|rel| phase_a.map.get(rel.as_str()).is_some_and(|e| e.is_file())),
        "every planned path is a file this side's map holds"
    );
    // The message names the phase. Both phases report a start, a progress and
    // a done, so the phase is the only thing that tells these three events
    // from the other three — and it is named the same way in all six of
    // them: by its letter.
    info!(
        root = %root.display(),
        pending = pending.len(),
        digests = plan.digest_count(),
        "effective start: phase c"
    );

    // What the workers share: the batch handle, the map they are building, and the
    // heartbeat that drives progress. One mutex covers all three because a row
    // being on disk and the map holding its `EffRec` is one commit, not two.
    struct Sink<'a, F> {
        batch: Option<CacheWrite<'a>>,
        map: HashMap<String, EffRec>,
        hashed: usize,
        heartbeat: Heartbeat<F>,
    }

    let total = pending.len();
    let sink = std::sync::Mutex::new(Sink {
        batch: if dry_run {
            None
        } else {
            Some(cache.begin_write()?)
        },
        map: HashMap::new(),
        hashed: 0,
        // This phase's cadence is its own: every hundredth digest, the final
        // digest so the run ends on a progress event, or five seconds since
        // the last one when the pool is slow. The shared heartbeat owns the
        // gap clock and its reset; this closure is the policy.
        heartbeat: Heartbeat::new(move |count, since_last| {
            count.is_multiple_of(100) || count == total || since_last >= Duration::from_secs(5)
        }),
    });
    let pool = rw.pool()?;
    let outcome = pool.install(|| {
        use rayon::prelude::*;
        // One scratch buffer per worker, allocated once and reused for every file
        // that worker hashes. The old shape allocated and zeroed a 512 KiB `Vec`
        // per file; `try_for_each_init` ties the buffer to the worker's fold
        // instead, so the allocation is bounded by the pool, not the tree.
        pending.par_iter().try_for_each_init(
            || vec![0u8; CHUNK],
            |buf, rel| -> Result<()> {
                // The permit covers the read. The row write is cache work, which the
                // gate deliberately does not cover, and taking the mutex while holding
                // a permit would put an fsync inside the rw wait-for graph.
                let computed = {
                    let _permit = rw.acquire(side);
                    let path = root.join(rel);
                    let algos = plan.get(rel);
                    debug!(rel = %rel, path = %path.display(), algos = ?algos, "hashing");
                    let r = hash_file_with_buf(&path, &algos, buf)
                        .with_context(|| format!("hash {}", path.display()));
                    trace!(
                        rel = %rel,
                        algos = ?AlgoNames(r.as_ref()),
                        "hashed"
                    );
                    r?
                };
                let e = &phase_a.map[*rel];
                let row = merge_row(e.size, e.mtime_ns, computed, e.prior().as_ref());
                let mut sink = sink
                    .lock()
                    .map_err(|_| anyhow!("resolve lock is poisoned"))?;
                if let Some(w) = sink.batch.as_mut() {
                    w.put(rel, &row)?;
                }
                sink.map.insert(
                    (*rel).clone(),
                    EffRec {
                        kind: "file".into(),
                        size: row.size,
                        mtime_ns: row.mtime_ns,
                        hashes: row.hashes,
                        is_link: e.is_link,
                    },
                );
                sink.hashed += 1;
                // Logged under the lock so the `done` counts appear in the order they
                // were reached rather than the order workers got scheduled to log.
                //
                // The message names the phase. Two phases report progress under one
                // name, and the fields do not tell them apart: the phase that
                // reads no bytes reports `hashed = 0` for the whole run, so a
                // reader (or a parser) that cannot say which phase an event came
                // from cannot say anything about it. The name says, and it says
                // it the way this phase's start and done events say it.
                // Read the count before the tick: the heartbeat borrows the
                // sink mutably to rearm its clock, and the event below still
                // reads the sink's other fields.
                let hashed = sink.hashed;
                if let Some(elapsed) = sink.heartbeat.tick(hashed) {
                    info!(
                        root = %root.display(),
                        done = sink.hashed,
                        total,
                        hashed = sink.hashed,
                        cache_hit = 0,
                        elapsed_s = elapsed,
                        "effective progress: phase c"
                    );
                }
                Ok(())
            },
        )
    });
    outcome?;

    let Sink {
        batch,
        mut map,
        hashed: n_hashed,
        ..
    } = sink
        .into_inner()
        .map_err(|_| anyhow!("resolve lock is poisoned"))?;
    if let Some(w) = batch {
        w.commit()?;
    }

    // Everything the plan settled: a file, a dir, and no read.
    let mut n_cache_hit = 0usize;
    let mut n_stat_only = 0usize;
    for (rel, e) in &phase_a.map {
        if map.contains_key(rel) {
            continue;
        }
        if !e.is_file() {
            map.insert(rel.clone(), EffRec::dir(e.is_link));
            continue;
        }
        if e.cached.is_empty() {
            n_stat_only += 1;
            trace!(rel = %rel, "stat-only");
        } else {
            n_cache_hit += 1;
            trace!(rel = %rel, "cache-hit");
        }
        map.insert(
            rel.clone(),
            EffRec {
                kind: "file".into(),
                size: e.size,
                mtime_ns: e.mtime_ns,
                hashes: e.cached.clone(),
                is_link: e.is_link,
            },
        );
    }

    let stats = ScanStats {
        hashed: n_hashed,
        cache_hit: n_cache_hit,
        stat_only: n_stat_only,
        // Phase A owns `files`, `dirs`, `pruned` and `alt_lookups` — it is the
        // only phase that walks the tree, so it is the only one that can count
        // them. Carried across explicitly: a `..ScanStats::default()` here would
        // silently reset `pruned` to 0 on every run, and the log line (which
        // reads phase A directly) would then disagree with the returned stats.
        files: phase_a.stats.files,
        dirs: phase_a.stats.dirs,
        pruned: phase_a.stats.pruned,
        live: phase_a.stats.live,
        alt_lookups: phase_a.stats.alt_lookups,
    };
    // The message names the phase. The map is finished in two phases and each
    // of them says so, because the fields do not: only the phase that hashes
    // reports the stat-only count, so an event without that field is the other
    // phase's — a thing a reader has to know to read the log at all. The
    // phase is named by its letter, the way its start and progress events
    // name it.
    info!(
        root = %root.display(),
        files = phase_a.stats.files,
        dirs = phase_a.stats.dirs,
        hashed = stats.hashed,
        cache_hit = stats.cache_hit,
        stat_only = stats.stat_only,
        pruned = phase_a.stats.pruned,
        elapsed_s = elapsed_s(t_eff),
        "effective done: phase c"
    );
    Ok(SideScan { map, stats })
}

/// **Phase C** for a record side: no filesystem access, so it can only hand back
/// what it already had.
///
/// It does not check that the plan was answerable — the planner never asks it to
/// be, because [`crate::planner::plan_pairs`] only plans work for a side that can
/// hash from disk. So this function copies phase A's rows verbatim and there is
/// nothing here for it to fail on.
///
/// The *coverage* check does exist, and it is in the planner rather than here for
/// two reasons: the planner is the only place that holds both sides, so it can
/// report every uncovered path in one message rather than stopping at the first;
/// and a shortfall is a property of a (path, side) pair inside the undecided set,
/// never of the record as a whole — which a preflight over the record itself could
/// not tell. See `plan_pairs`' module docs.
pub fn resolve_record(phase_a: &SideScan<SideEntry>) -> SideScan<EffRec> {
    let map = phase_a
        .map
        .iter()
        .map(|(rel, e)| {
            (
                rel.clone(),
                EffRec {
                    kind: e.kind.clone(),
                    size: e.size,
                    mtime_ns: e.mtime_ns,
                    hashes: e.cached.clone(),
                    is_link: e.is_link,
                },
            )
        })
        .collect();
    SideScan::of_map(map)
}

/// **Phase C**: produce what `plan` asked for, and finalize the map.
///
/// Dispatches on what the side *is*, not on whether its handle can write: a
/// read-only folder still hashes freely, and a record cannot hash at all.
///
/// `side` is which side of the pair this is, and is only consulted under a split
/// limit — under one shared counter both sides draw on the same gate. It is
/// threaded in rather than inferred, because a [`Side::Record`] never reaches the
/// hashing path that would need it.
pub fn resolve_side(
    opened: &mut OpenSide,
    mode: ScanMode,
    plan: &HashPlan,
    side: RwSide,
    rw: &RwRuntime,
) -> Result<SideScan> {
    match &opened.side {
        Side::Folder(root) => {
            let root = root.clone();
            resolve_folder(&root, opened.cache(), mode, &opened.phase_a, plan, side, rw)
        }
        Side::Record(_) => Ok(resolve_record(&opened.phase_a)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The field is still rendered as `Ok(["md5", ...])` / `Err(...)`, the two
    /// spellings the `Result` had before the Vec was removed, so a grep of the
    /// existing "hashed" records keeps working.
    #[test]
    fn algo_names_debug_keeps_the_pinned_log_spelling() {
        let mut set = DigestSet::default();
        set.insert_named("md5", &[1u8; 16]);
        set.insert_named("sha256", &[2u8; 32]);
        let ok: std::result::Result<&DigestSet, &anyhow::Error> = Ok(&set);
        assert_eq!(format!("{:?}", AlgoNames(ok)), "Ok([\"md5\", \"sha256\"])");
        let err = anyhow::anyhow!("hash failed");
        assert_eq!(format!("{:?}", AlgoNames(Err(&err))), "Err(hash failed)");
    }
}
