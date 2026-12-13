//! The `PLAN` line and the `--plan-out` document.
//!
//! `--dry-run` does not cover this and cannot be bent into covering it, for
//! three separate reasons:
//!
//! 1. **Cost.** `repair_one_file` runs `util::file_len` *then*
//!    `util::md5::md5_file` and only *then* hits
//!    `if ctx.dry_run { return DryRun }`.
//!    So `--dry-run` on a real install full-file-MD5s every planned file —
//!    precisely the cost the limitation exists to avoid. `--print-plan` stops
//!    before the unit window and pays none of it.
//! 2. **Plane.** `--dry-run` answers on stderr / the log file via `tracing`.
//!    The stdout data plane (`REPORT`/`PROGRESS`/`SUMMARY`) exists so a caller
//!    can parse it; the plan belongs there.
//! 3. **Totals.** `--dry-run` emits no aggregate at all: there is no way to ask
//!    "how many files, how many bytes" without scraping per-file log lines and
//!    summing them by hand.
//!
//! **It is not an offline mode and does not pretend to be.** The plan *is* the
//! manifest — there is no plan without it — so `--print-plan` fetches, logs at
//! the usual level, and the flag help says so.

use std::path::{Path, PathBuf};

use anyhow::Context;
use girpr_chunk_cost::{nonneg, projected_download_bytes};
use girpr_repair_policy::{Mode, RepairMode, resolve_mode_from_target};
use serde::Serialize;

use crate::report::Record;
use crate::util;
use girpr_repair_plan::{FileId, PurgePlan, RepairPlan};

/// How one planned file would be written, and what it costs in disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileDisk {
    /// `inplace` or `temp`.
    pub mode: &'static str,
    /// The extra disk this file needs beyond the install.
    pub extra_bytes: u64,
}

/// The disk figures behind the `PLAN` line and the `--plan-out` document.
///
/// Two numbers and a per-file table:
///
/// - `est_write_bytes` — the bytes a repair of the whole plan writes into
///   the install. An **upper bound**: the in-place path writes only the
///   wrong chunks, and which chunks those are is known only by reading the
///   files (that is what `--scan` is for). For the temp path it is exact.
/// - `est_extra_bytes` — the free space the run needs **beyond** the
///   install: the peak extra disk of a single file, times the number of
///   files in flight. Zero for a same-size in-place repair; the file's growth
///   for an in-place or `discard` repair of a truncated file (discard deletes
///   the target first, so it never holds a second copy); `jobs × largest
///   file` for the temp path.
///
/// The per-file table is what the two modes really differ on, and it is what
/// the `--plan-out` document carries.
/// Deliberately no `Default`: an empty disk plan cannot cover a non-empty
/// repair plan, and [`PlanDocument::new`] reads one entry per planned file.
/// The only constructors are [`DiskPlan::new`] (one entry per planned file,
/// in plan order) and the module-private `from_figures` it folds through, so
/// coverage is a property of construction rather than a caller obligation.
#[derive(Debug, Clone)]
pub struct DiskPlan {
    /// The bytes a repair of the whole plan writes into the install.
    pub est_write_bytes: u64,
    /// The free space the run needs beyond the install.
    pub est_extra_bytes: u64,
    /// Per planned file, in `plan.files` order.
    per_file: Vec<FileDisk>,
}

impl DiskPlan {
    /// The disk figures for a plan, against what is on disk.
    ///
    /// One `stat` per planned file ([`std::fs::symlink_metadata`]): its length
    /// is what turns "the file is this big" into "the file has to *grow* by
    /// this much", and its file-vs-directory-vs-symlink bit is the same one
    /// [`girpr_repair_policy::resolve_mode`] uses to pick the temp path. Both
    /// facts are handed to [`DiskPlan::from_figures`]: this method is the I/O
    /// wrapper, that one is the arithmetic. `resolve_mode` itself is untouched
    /// — its decision is measured here and injected as data.
    ///
    /// `root` is the run's cached install root. `None` means the base itself
    /// could not be resolved, and each file falls back to [`util::contained_join`].
    pub fn new(
        game_dir: &Path,
        root: Option<&util::PathRoot>,
        plan: &RepairPlan,
        requested: RepairMode,
        jobs: usize,
    ) -> Self {
        let figures = plan.iter().map(|(_, f)| {
            let joined = util::resolve_rel(game_dir, root, &f.rel);
            let path = match joined {
                Ok(p) => p,
                Err(e) => {
                    // `build_plan` refused an escaping rel; defence in depth.
                    // Omitting the file silently would understate the disk
                    // estimate with nothing to explain it.
                    tracing::warn!(
                        file = %f.rel,
                        error = %format!("{e:#}"),
                        "disk plan: path escapes the game dir; file omitted from the estimate"
                    );
                    return DiskFigure::Unresolved;
                }
            };
            // One stat supplies both facts. `symlink_metadata` is the very
            // probe `resolve_mode` makes, so a directory or symlink comes back
            // as not in-place-capable and takes the temp path — the semantics
            // the estimate must share with the repair. The length is charged
            // only on the in-place path, where there is no symlink to follow,
            // so reading it from this stat does not change any figure.
            // This is the one caller that uses `symlink_metadata` rather than
            // following links, to share `resolve_mode`'s target decision. The
            // shared classifier answers both facts from that one stat; its
            // absent/unreadable split is unchanged.
            let fact = util::classify_metadata(std::fs::symlink_metadata(&path));
            let in_place = fact.is_file();
            let len = fact.file_len();
            DiskFigure::Measured(len, in_place, path)
        });
        Self::from_figures(plan, figures, requested, jobs)
    }

    /// The disk figures for a plan from injected per-file facts, with no I/O.
    ///
    /// Each [`DiskFigure::Measured`] carries the two measurements [`Self::new`]
    /// takes — the on-disk length probe and whether `resolve_mode` would take
    /// the in-place path (its symlink/dir → temp decision, *not* the
    /// `requested == Temp` shortcut, which is applied here) — plus the display
    /// path used only for the unreadable-stat warning. The arithmetic, the
    /// saturation and the one-entry-per-file invariant are identical to the
    /// original inline loop; only the measurement source is injected.
    fn from_figures(
        plan: &RepairPlan,
        figures: impl IntoIterator<Item = DiskFigure>,
        requested: RepairMode,
        jobs: usize,
    ) -> Self {
        let mut out = DiskPlan {
            est_write_bytes: 0,
            est_extra_bytes: 0,
            per_file: Vec::new(),
        };
        let mut peak = 0u64;
        for ((_, f), figure) in plan.iter().zip(figures) {
            let (len, in_place, path) = match figure {
                DiskFigure::Measured(len, in_place, path) => (len, in_place, path),
                DiskFigure::Unresolved => {
                    out.per_file.push(FileDisk {
                        mode: "inplace",
                        extra_bytes: 0,
                    });
                    continue;
                }
            };
            let on_disk = planned_on_disk(len, &f.rel, &path);
            let size = nonneg(f.size);
            // `requested == Temp` forces the temp path; otherwise the injected
            // verdict decides. A directory/symlink is `in_place == false`.
            // The rule itself lives in the repair-policy leaf, so this seam
            // and the writer cannot disagree about which path a file takes.
            let mode = resolve_mode_from_target(requested, in_place);
            let (mode, extra) = match mode {
                // The temp path duplicates the whole file: the target and the
                // temp exist side by side for as long as the repair takes.
                Mode::Temp => (Mode::Temp, size),
                // The in-place path only needs the file's *growth*; a file
                // that is already the right size needs nothing at all.
                // `discard` is the in-place path with the target deleted first,
                // so it never holds a second copy either: a full-size target
                // needs 0, while a truncated one still grows by `size - on_disk`.
                // Reporting 0 for that growth would understate the free space
                // the run needs before it starts.
                Mode::Inplace => (Mode::Inplace, size.saturating_sub(on_disk)),
            };
            // Manifest sizes are server data. Three files at `i64::MAX` do not
            // fit in a `u64`; a debug-build panic (or a release wrap that makes
            // the `PLAN` line lie) is not an answer to a corrupt manifest.
            out.est_write_bytes = out.est_write_bytes.saturating_add(size);
            peak = peak.max(extra);
            out.per_file.push(FileDisk {
                mode: match mode {
                    Mode::Inplace => "inplace",
                    Mode::Temp => "temp",
                },
                extra_bytes: extra,
            });
        }
        // The peak is per file, and `jobs` files are in flight at once.
        out.est_extra_bytes = peak.saturating_mul(jobs.max(1) as u64);
        out
    }

    /// The figures for one planned file, or `None` when `id` is not from this
    /// disk plan. There is no plausible default: the plan is the only input,
    /// and an id it does not cover has no figures.
    pub fn for_id(&self, id: FileId) -> Option<FileDisk> {
        self.per_file.get(id.index()).copied()
    }
}

/// The per-file facts [`DiskPlan::from_figures`] folds, measured by
/// [`DiskPlan::new`] or injected by tests.
pub(crate) enum DiskFigure {
    /// A resolved file: its length probe, whether `resolve_mode` would take the
    /// in-place path (the directory/symlink case is `false` → temp), and the
    /// display path used only when the stat was unreadable.
    Measured(util::FileLen, bool, PathBuf),
    /// Path resolution refused the rel: keep the slot, charge nothing, and
    /// report `inplace`/`0` exactly as the old inline escape arm did.
    Unresolved,
}

/// The on-disk length the disk plan charges for one file.
///
/// [`util::file_len`] keeps an absent file (`NotFound`) distinct from a stat
/// that failed for another reason. Only absence is zero; an unreadable file is
/// warned with its path and the I/O error and charged as absent, which is the
/// safe overestimate (the whole file as growth) rather than pretending it is
/// already the right size. Split from the caller so the injected error arm is
/// testable without a deny-ACL fixture.
fn planned_on_disk(len: util::FileLen, rel: &str, path: &Path) -> u64 {
    match len {
        util::FileLen::Present(n) => n,
        util::FileLen::Absent => 0,
        util::FileLen::Unreadable(e) => {
            tracing::warn!(
                file = rel,
                path = %path.display(),
                error = %e,
                "disk plan: cannot stat the file; estimating it as absent"
            );
            0
        }
    }
}

/// The aggregated numbers behind the `PLAN` line, and behind `PLAN` in JSON
/// mode. Computed from the two finished plans; no I/O.
pub struct PlanTotals {
    pub files: u64,
    pub est_download_bytes: u64,
    pub purge_files: u64,
    pub purge_bytes: u64,
    pub max_chunk_bytes: u64,
    pub scoped: bool,
    /// The bytes a repair of the whole plan writes into the install. An
    /// **upper bound**: the in-place path writes only the wrong chunks, and
    /// which chunks those are is known only by reading the files (`--scan`).
    pub est_write_bytes: u64,
    /// The free space the run needs **beyond** the install: the peak extra
    /// disk, times the number of files in flight.
    ///
    /// Zero for a same-size in-place repair, and `jobs × largest file` for
    /// the temp path — which is the number `README.md`, Write modes and disk use, has always stated.
    pub est_extra_bytes: u64,
    /// The bytes the `--scan` read. `None` when no scan was asked for, and
    /// the key is then absent: the figure is the scan's own, and a run that
    /// did not scan has none to report.
    pub scan_bytes: Option<u64>,
    /// Flag-only persistent totals. `None` on an unflagged run, so the `PLAN`
    /// line and `--plan-out` keep their bytes exactly.
    pub persistent: Option<PersistentPlanTotals>,
    /// Flag-only staged totals: distinct blobs the staging store already
    /// holds for this (filtered) plan. `None` unless `--staging-dir` was
    /// configured, so an unflagged `PLAN` line is unchanged.
    pub staged: Option<StagedPlanTotals>,
}

/// The flag-only staged part of a plan: what the store already holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StagedPlanTotals {
    /// Distinct plan chunk identities present in the store at plan time
    /// (first occurrence per identity, locally reusable chunks included).
    pub chunks: u64,
    /// Saturating Σ of the first occurrence's `compressed_size` per such
    /// identity.
    pub bytes: u64,
}

/// The flag-only persistent part of a plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersistentPlanTotals {
    pub files: u64,
    pub bytes: u64,
    /// `--scan` reads only base files; their full-file digest gate is the
    /// check. This says so on the data plane instead of leaving the omission
    /// implicit.
    pub scan_excludes_persistent: bool,
    /// The same status word the `SUMMARY persistent=` key carries.
    pub status: &'static str,
    /// Cleaned rels of planned persistent assets, in plan order.
    pub assets: Vec<String>,
    /// Cleaned rels of the marker block.
    pub markers: Vec<String>,
    /// Cleaned rels of the three manifest mirrors.
    pub mirrors: Vec<String>,
}

impl PlanTotals {
    pub fn new(
        plan: &RepairPlan,
        purge: Option<&PurgePlan>,
        est_download_bytes: u64,
        scoped: bool,
        disk: &DiskPlan,
        scan_bytes: Option<u64>,
        persistent: Option<PersistentPlanTotals>,
    ) -> Self {
        Self {
            files: plan.len() as u64,
            est_download_bytes,
            purge_files: purge.map_or(0, |p| p.files.len() as u64),
            purge_bytes: purge.map_or(0, |p| p.total_bytes),
            // The largest single chunk is what bounds peak RAM (a whole chunk is
            // buffered compressed + uncompressed) and, multiplied by
            // `jobs`, transient disk. Worth reporting even though nothing
            // enforces it: it is the number a `--max-chunk-bytes` ceiling would
            // take, and it is one line to print.
            max_chunk_bytes: plan
                .iter()
                .flat_map(|(_, f)| f.chunks.iter())
                .map(|c| nonneg(c.compressed_size))
                .max()
                .unwrap_or(0),
            scoped,
            est_write_bytes: disk.est_write_bytes,
            est_extra_bytes: disk.est_extra_bytes,
            scan_bytes,
            persistent,
            // Set by the publisher when a staging store was configured;
            // this constructor has no staging input of its own.
            staged: None,
        }
    }
}

/// The one-line `PLAN` summary. Key order is fixed so two runs diff cleanly.
///
/// A [`Record`], like every other stdout line, so `--print-plan --output json`
/// emits a `{"event":"plan",…}` object: one object per event, so the stream
/// parses as JSON.
///
/// `scoped` is an integer here for the same reason it is one on `SUMMARY`: one
/// key name carries one type across the whole stream.
pub fn plan_record(t: &PlanTotals) -> Record {
    let rec = Record::keyed("PLAN")
        .put("files", t.files)
        .put("est_download_bytes", t.est_download_bytes)
        .put("est_write_bytes", t.est_write_bytes)
        .put("est_extra_bytes", t.est_extra_bytes);
    // The scan's own figure, and only when there was a scan: a run that did
    // not read the install has no bytes to report.
    let rec = match t.scan_bytes {
        Some(n) => rec.put("scan_bytes", n),
        None => rec,
    };
    let rec = rec
        .put("purge_files", t.purge_files)
        .put("purge_bytes", t.purge_bytes)
        .put("max_chunk_bytes", t.max_chunk_bytes)
        .put("scoped", u64::from(t.scoped));
    let rec = if let Some(p) = &t.persistent {
        rec.put("persistent_files", p.files)
            .put("persistent_bytes", p.bytes)
            .put(
                "scan_excludes_persistent",
                u64::from(p.scan_excludes_persistent),
            )
    } else {
        rec
    };
    // The staged group follows the persistent group, when a store was
    // configured: what the store already holds for this target.
    if let Some(s) = &t.staged {
        rec.put("staged_chunks", s.chunks)
            .put("staged_bytes", s.bytes)
    } else {
        rec
    }
}

/// The `--plan-out` document.
///
/// **JSON**: `girsync --output json` and the whole artifact side of this repo
/// (`gircap`'s bundle, `patchmaps/<id>.json`) are JSON, and a parser that reads
/// `SUMMARY` *and* the plan wants one `serde_json` reader. The `key=value` plane
/// keeps its own job: one line per fact, greppable, no nesting.
#[derive(Debug, Serialize)]
pub struct PlanDocument<'a> {
    /// Every planned file: what it is, how big, what it would cost.
    pub repair: Vec<RepairEntry<'a>>,
    /// Every file the files-cleanup would delete.
    pub purge: Vec<PurgeEntry<'a>>,
    /// The persistent tier, present only under `--with-persistent`. Skipped
    /// by the serializer when absent, so an unflagged document has the old
    /// shape and bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persistent: Option<PersistentDocument>,
    /// The staged section, present only when `--staging-dir` was
    /// configured. Skipped by the serializer when absent, so an
    /// unflagged document has the old shape and bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staging: Option<StagingDocument>,
}

/// The `--plan-out` staging section: the distinct blobs the store already
/// holds for this plan, at plan time.
#[derive(Debug, Serialize, Default, PartialEq, Eq)]
pub struct StagingDocument {
    pub chunks: u64,
    pub bytes: u64,
}

/// The `--plan-out` persistent section. It is a listing: no marker,
/// mirror or hotfix byte is written by this half of the run.
#[derive(Debug, Serialize, Default, PartialEq, Eq)]
pub struct PersistentDocument {
    pub files: u64,
    pub bytes: u64,
    /// `--scan` does not read persistent files; the full-file digest gate is
    /// the check, and this flag makes the exclusion visible to a reader.
    pub scan_excludes_persistent: bool,
    /// `suppressed` means an in-scope hotfix was out of scope, so the marker
    /// block and mirrors will be withheld.
    pub scope: &'static str,
    pub assets: Vec<String>,
    pub markers: Vec<String>,
    pub mirrors: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct RepairEntry<'a> {
    pub rel: &'a str,
    pub size: i64,
    pub chunks_total: u64,
    /// Chunks this run will download for this file, by compressed size — this
    /// file's share of the plan's `est_download_bytes`.
    pub est_download_bytes: u64,
    /// How this file would be written: `inplace` or `temp`.
    pub mode: &'static str,
    /// The extra disk this file needs beyond the install: the growth for an
    /// in-place repair, the whole file for the temp path.
    pub extra_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct PurgeEntry<'a> {
    pub rel: &'a str,
    pub size: u64,
}

impl<'a> PlanDocument<'a> {
    /// `est_by_file` is the **same** per-file split the `PLAN` line's total was
    /// folded from, parallel to `plan.files`. It is not re-derived here: a
    /// second derivation (Σ `compressed_size`) disagrees with the scan on every
    /// chunk the scan proved reusable, and reconciling the two in one direction
    /// only is what made the document lie.
    ///
    /// A caller whose slice is short (a bug, not server data) falls back to the
    /// over-approximation for the missing file, never to zero.
    ///
    /// `disk` must cover every file in `plan`: both are built from the same
    /// plan by the publisher (`DiskPlan` has no `Default` and no other public
    /// constructor, so a covering table is the only kind a caller outside
    /// this module can build). A missing entry — reachable only from a
    /// hand-built table inside this module — falls back to the unresolved
    /// figure (`inplace`/`0`, the same one `from_figures` records for an
    /// unresolvable path) instead of printing another file's figures at
    /// this position or panicking.
    pub fn new(
        plan: &'a RepairPlan,
        purge: Option<&'a PurgePlan>,
        est_by_file: &[u64],
        disk: &DiskPlan,
    ) -> Self {
        // `disk` and `plan` share one source: the publisher builds the disk
        // plan with `DiskPlan::new`, which pushes exactly one entry per file
        // from `plan.iter()`, in plan order. Coverage is therefore an
        // invariant of that construction rather than a caller obligation;
        // the fallback below keeps a hand-built short table (constructible
        // only inside this module) from panicking or shifting figures in
        // any profile.
        Self {
            persistent: None,
            staging: None,
            repair: plan
                .iter()
                .map(|(id, f)| {
                    let est = est_by_file.get(id.index()).copied().unwrap_or_else(|| {
                        // Every chunk is a download in the fallback; the
                        // shared fold clamps and saturates the server sizes.
                        projected_download_bytes(f.chunks.iter().map(|c| (c.compressed_size, true)))
                    });
                    let d = disk.for_id(id).unwrap_or(FileDisk {
                        mode: "inplace",
                        extra_bytes: 0,
                    });
                    RepairEntry {
                        rel: &f.rel,
                        size: f.size,
                        chunks_total: f.chunks.len() as u64,
                        est_download_bytes: est,
                        mode: d.mode,
                        extra_bytes: d.extra_bytes,
                    }
                })
                .collect(),
            purge: purge
                .map(|p| {
                    p.files
                        .iter()
                        .map(|c| PurgeEntry {
                            rel: &c.rel,
                            size: c.bytes,
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// The flagged form: the same document with a persistent section.
    pub fn with_persistent(mut self, section: PersistentDocument) -> Self {
        self.persistent = Some(section);
        self
    }

    /// The flagged form: the same document with a staging section.
    pub fn with_staging(mut self, section: StagingDocument) -> Self {
        self.staging = Some(section);
        self
    }

    /// Render to the file named by `--plan-out`.
    ///
    /// The document is serialized into a temp file beside the target and then
    /// renamed, so a full disk or a crash cannot leave a truncated plan where
    /// the caller asked for a parseable one. The plan is an advisory artifact,
    /// so it is published without a durable sync.
    ///
    /// The rename replaces whatever is at `path` wholesale. Two consequences
    /// are deliberate for an output artifact: a symlink at `path` is replaced
    /// by a regular file instead of writing through to its target, and the
    /// published file gets the new file's default mode rather than the old
    /// target's. Preserving either would mean following a link whose target the
    /// caller did not name, and inheriting a mode from a file this write is
    /// about to replace. A caller that needs the link or the mode preserved
    /// owns that decision; the plan writer's contract is "the bytes you asked
    /// for are at this exact path, all or nothing".
    pub fn write_to(&self, path: &Path) -> anyhow::Result<()> {
        util::atomic::write_atomic_with(path, false, |writer| {
            serde_json::to_writer_pretty(&mut *writer, self).context("serialize plan")?;
            writer.write_all(b"\n").context("serialize plan")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{Summary, summary_record};
    #[cfg(unix)]
    use crate::test_support::FixtureRefusal;
    #[cfg(unix)]
    use crate::util::symlink_support::{
        require_symlink, symlink_fixture_decision, try_symlink_dir,
    };
    use girpr_repair_plan::{FileId, PlannedFile, PurgeCandidate};
    use std::sync::Arc;

    /// The names left in a directory, so a test can assert that no temp file
    /// outlives a publish without knowing the temp name the crate picked.
    fn entries(path: &std::path::Path) -> Vec<String> {
        girpr_tempdir::test_support::entry_names_with(path, |_| true)
    }

    fn chunk(id: &str, size: i64) -> crate::sophon::SophonChunk {
        crate::sophon::SophonChunk {
            id: id.into(),
            uncompressed_md5: format!("md5-{id}"),
            offset: 0,
            compressed_size: size,
            uncompressed_size: size,
            unknown_field6: 0,
            compressed_md5: String::new(),
        }
    }

    fn plan() -> RepairPlan {
        RepairPlan::from_files(
            "9.9",
            vec![
                PlannedFile {
                    rel: "game/foo.dat".into(),
                    size: 128,
                    md5: "a".into(),
                    url_prefix: Arc::from("http://x"),
                    chunks: vec![chunk("c0", 10), chunk("c1", 20)],
                },
                PlannedFile {
                    rel: "game/bar.dat".into(),
                    size: 64,
                    md5: "b".into(),
                    url_prefix: Arc::from("http://x"),
                    chunks: vec![chunk("c2", 30)],
                },
                PlannedFile {
                    rel: "game/empty.dat".into(),
                    size: 0,
                    md5: "c".into(),
                    url_prefix: Arc::from("http://x"),
                    chunks: vec![],
                },
            ],
        )
    }

    /// A disk plan that covers every file with no on-disk I/O: the tests that
    /// only exercise the document's shape use this instead of stat-ing a
    /// fixture.
    fn plain_disk(plan: &RepairPlan) -> DiskPlan {
        DiskPlan {
            est_write_bytes: 0,
            est_extra_bytes: 0,
            per_file: vec![
                FileDisk {
                    mode: "inplace",
                    extra_bytes: 0,
                };
                plan.len()
            ],
        }
    }

    /// A zeroed disk plan for the totals tests, which read only the two
    /// aggregate figures. `DiskPlan` has no `Default` any more (an empty
    /// plan cannot cover a repair plan), so the totals tests build the
    /// zero they mean.
    fn zero_disk() -> DiskPlan {
        DiskPlan {
            est_write_bytes: 0,
            est_extra_bytes: 0,
            per_file: Vec::new(),
        }
    }

    /// A disk table shorter than the plan cannot panic the document: the
    /// covered file keeps its figure, and uncovered files fall back to the
    /// unresolved `inplace`/`0` figure instead of borrowing a neighbour's.
    #[test]
    fn a_short_disk_table_falls_back_per_file_instead_of_panicking() {
        let plan = plan();
        let short = DiskPlan {
            est_write_bytes: 0,
            est_extra_bytes: 0,
            per_file: vec![FileDisk {
                mode: "temp",
                extra_bytes: 11,
            }],
        };
        let doc = PlanDocument::new(&plan, None, &[30, 30, 0], &short);
        assert_eq!(doc.repair.len(), 3);
        assert_eq!(doc.repair[0].mode, "temp");
        assert_eq!(doc.repair[0].extra_bytes, 11);
        assert_eq!(doc.repair[1].mode, "inplace");
        assert_eq!(doc.repair[1].extra_bytes, 0);
        assert_eq!(doc.repair[2].mode, "inplace");
    }

    /// An injected per-file figure for the pure `from_figures` seam. The
    /// display path is irrelevant here: none of these figures is unreadable,
    /// so the warning that uses it never fires.
    fn measured(len: util::FileLen, in_place: bool) -> DiskFigure {
        DiskFigure::Measured(len, in_place, PathBuf::from("<injected>"))
    }

    fn purge_plan() -> PurgePlan {
        PurgePlan {
            files: vec![PurgeCandidate {
                rel: "stray/orphan.dat".into(),
                path: "stray/orphan.dat".into(),
                bytes: 4096,
            }],
            dirs: vec![],
            total_bytes: 4096,
            hidden: 3,
            errors: 0,
        }
    }

    #[test]
    fn the_plan_line_has_a_fixed_key_order() {
        let t = PlanTotals::new(
            &plan(),
            Some(&purge_plan()),
            60,
            true,
            &zero_disk(),
            None,
            None,
        );
        let rec = plan_record(&t);
        assert_eq!(
            rec.text(),
            "PLAN files=3 est_download_bytes=60 est_write_bytes=0 est_extra_bytes=0 \
             purge_files=1 purge_bytes=4096 max_chunk_bytes=30 scoped=1"
        );
        // No purge flag: the purge fields are zero, not absent.
        let t = PlanTotals::new(&plan(), None, 60, false, &zero_disk(), None, None);
        assert_eq!(
            plan_record(&t).text(),
            "PLAN files=3 est_download_bytes=60 est_write_bytes=0 est_extra_bytes=0 \
             purge_files=0 purge_bytes=0 max_chunk_bytes=30 scoped=0"
        );
    }

    /// One record per event, on either plane. The JSON keys are the same names the
    /// text line uses — `files`, not `plan` — so a parser reads one vocabulary.
    #[test]
    fn the_plan_is_one_record_on_either_plane() {
        let t = PlanTotals::new(
            &plan(),
            Some(&purge_plan()),
            60,
            true,
            &zero_disk(),
            None,
            None,
        );
        let rec = plan_record(&t);
        let json = rec.json();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["event"], "plan");
        assert_eq!(v["files"], 3);
        assert_eq!(v["est_download_bytes"], 60);
        assert_eq!(v["est_write_bytes"], 0);
        assert_eq!(v["est_extra_bytes"], 0);
        assert_eq!(v["purge_files"], 1);
        assert_eq!(v["purge_bytes"], 4096);
        assert_eq!(v["max_chunk_bytes"], 30);
        assert_eq!(v.as_object().unwrap().len(), 9, "{json}");
        // `scoped` is an integer here for the same reason it is one on
        // `SUMMARY`: one key name carries one type across the whole stream.
        assert_eq!(v["scoped"], 1);
        assert!(v["scoped"].is_i64(), "{json}");
    }

    #[test]
    fn a_plan_that_is_not_scoped_reports_zero_not_a_boolean() {
        let t = PlanTotals::new(&plan(), None, 60, false, &zero_disk(), None, None);
        let v: serde_json::Value = serde_json::from_str(&plan_record(&t).json()).unwrap();
        assert_eq!(v["scoped"], 0);
        assert!(!v["scoped"].is_boolean(), "{v}");
    }

    /// The persistent keys are flag-only: an unflagged plan line is unchanged,
    /// while a flagged one appends the two totals and the scan exclusion after
    /// `scoped`, on both planes.
    #[test]
    fn persistent_totals_are_flag_only_on_the_plan_line_and_document() {
        let plain = plan_record(&PlanTotals::new(
            &plan(),
            None,
            60,
            false,
            &zero_disk(),
            None,
            None,
        ));
        let line = plain.text();
        assert!(!line.contains("persistent"), "{line}");
        assert_eq!(plain.json().matches("persistent").count(), 0);

        let section = PersistentPlanTotals {
            files: 4,
            bytes: 128,
            scan_excludes_persistent: true,
            status: "published",
            assets: vec!["a.blk".into()],
            markers: vec!["m".into()],
            mirrors: vec!["r".into()],
        };
        let flagged = plan_record(&PlanTotals::new(
            &plan(),
            None,
            60,
            false,
            &zero_disk(),
            None,
            Some(section.clone()),
        ));
        assert!(flagged.text().ends_with(
            "scoped=0 persistent_files=4 persistent_bytes=128 scan_excludes_persistent=1"
        ));
        let v: serde_json::Value = serde_json::from_str(&flagged.json()).unwrap();
        assert_eq!(v["persistent_files"], 4);
        assert_eq!(v["persistent_bytes"], 128);
        assert_eq!(v["scan_excludes_persistent"], 1);

        let plan = plan();
        let disk = plain_disk(&plan);
        let doc = PlanDocument::new(&plan, None, &[30, 30, 0], &disk).with_persistent(
            PersistentDocument {
                files: section.files,
                bytes: section.bytes,
                scan_excludes_persistent: true,
                scope: "published",
                assets: section.assets.clone(),
                markers: section.markers.clone(),
                mirrors: section.mirrors.clone(),
            },
        );
        let json = serde_json::to_string(&doc).unwrap();
        assert!(json.contains("\"persistent\""), "{json}");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["persistent"]["files"], 4);
        assert_eq!(v["persistent"]["assets"][0], "a.blk");
        assert_eq!(v["persistent"]["scope"], "published");
    }

    /// The staged keys are flag-only like the persistent group: absent on
    /// an unflagged plan (both planes, document included), and appended
    /// after that group when a store was configured.
    #[test]
    fn staged_totals_are_flag_only_on_the_plan_line_and_document() {
        let plain = PlanTotals::new(&plan(), None, 60, false, &zero_disk(), None, None);
        let line = plan_record(&plain).text();
        assert!(!line.contains("staged"), "{line}");

        let mut flagged = PlanTotals::new(
            &plan(),
            None,
            60,
            false,
            &zero_disk(),
            None,
            Some(PersistentPlanTotals {
                files: 4,
                bytes: 128,
                scan_excludes_persistent: true,
                status: "published",
                assets: vec!["a.blk".into()],
                markers: vec!["m".into()],
                mirrors: vec!["r".into()],
            }),
        );
        flagged.staged = Some(StagedPlanTotals {
            chunks: 7,
            bytes: 512,
        });
        let rec = plan_record(&flagged);
        assert!(
            rec.text().ends_with(
                "persistent_files=4 persistent_bytes=128 scan_excludes_persistent=1 \
                 staged_chunks=7 staged_bytes=512"
            ),
            "{}",
            rec.text()
        );
        let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
        assert_eq!(v["staged_chunks"], 7);
        assert_eq!(v["staged_bytes"], 512);

        // The document: no `staging` key unflagged (byte-identical), the
        // section present when configured.
        let plan = plan();
        let disk = plain_disk(&plan);
        let unflagged =
            serde_json::to_string(&PlanDocument::new(&plan, None, &[30, 30, 0], &disk)).unwrap();
        assert!(!unflagged.contains("\"staging\""), "{unflagged}");
        let doc =
            PlanDocument::new(&plan, None, &[30, 30, 0], &disk).with_staging(StagingDocument {
                chunks: 7,
                bytes: 512,
            });
        let json = serde_json::to_string(&doc).unwrap();
        assert!(json.contains("\"staging\""), "{json}");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["staging"]["chunks"], 7);
        assert_eq!(v["staging"]["bytes"], 512);
    }

    #[test]
    fn max_chunk_bytes_is_the_largest_compressed_chunk() {
        // Peak RAM per active chunk is roughly compressed + uncompressed, and
        // peak transient disk is jobs x that.
        let t = PlanTotals::new(&plan(), None, 60, false, &zero_disk(), None, None);
        assert_eq!(t.max_chunk_bytes, 30);
        let t = PlanTotals::new(
            &RepairPlan::from_files("9.9", vec![]),
            None,
            0,
            false,
            &zero_disk(),
            None,
            None,
        );
        assert_eq!(t.max_chunk_bytes, 0, "an empty plan has no chunks");
    }

    #[test]
    fn the_disk_plan_says_what_each_file_costs() {
        // A file that is already the right size needs nothing beyond the
        // install; a file that is not there needs all of it; the temp path
        // always needs all of it. The two measurements are injected — no temp
        // dir, no fixture file, no stat.
        let plan = plan();
        let figures = || {
            [
                measured(util::FileLen::Present(128), true),
                measured(util::FileLen::Absent, true),
                measured(util::FileLen::Absent, true),
            ]
        };
        let disk = DiskPlan::from_figures(&plan, figures(), RepairMode::Auto, 4);
        assert_eq!(disk.for_id(FileId::new(0)).unwrap().mode, "inplace");
        assert_eq!(
            disk.for_id(FileId::new(0)).unwrap().extra_bytes,
            0,
            "a file that is already the right size needs nothing"
        );
        assert_eq!(
            disk.for_id(FileId::new(1)).unwrap().extra_bytes,
            64,
            "a file that is not there has to be created"
        );
        // The peak, times the files in flight.
        assert_eq!(disk.est_extra_bytes, 64 * 4);
        // The bytes a full rewrite of the plan writes: every planned file's
        // size (the third one is empty, so it adds nothing).
        assert_eq!(disk.est_write_bytes, 128 + 64);

        // The temp path duplicates every file. `requested` is still applied
        // on top of the same injected figures.
        let disk = DiskPlan::from_figures(&plan, figures(), RepairMode::Temp, 4);
        assert_eq!(disk.for_id(FileId::new(0)).unwrap().mode, "temp");
        assert_eq!(disk.for_id(FileId::new(0)).unwrap().extra_bytes, 128);
        assert_eq!(disk.est_extra_bytes, 128 * 4);
    }

    /// A directory or symlink is not a regular file, so `resolve_mode` sends
    /// it to the temp path even under Auto. The injected "in-place-capable"
    /// boolean carries that decision (false); `from_figures` must not
    /// second-guess it from the length. This pins the report's stated risk —
    /// symlink/dir → temp — with no symlink fixture or temp dir at all.
    #[test]
    fn a_non_regular_target_is_charged_the_temp_path_even_in_auto_mode() {
        let disk = DiskPlan::from_figures(
            &plan(),
            [
                measured(util::FileLen::Present(4096), false), // a dir/symlink
                measured(util::FileLen::Absent, true),
                measured(util::FileLen::Absent, true),
            ],
            RepairMode::Auto,
            1,
        );
        assert_eq!(
            disk.for_id(FileId::new(0)).unwrap(),
            FileDisk {
                mode: "temp",
                extra_bytes: 128,
            },
            "a non-regular target is replaced through the temp path"
        );
        assert_eq!(disk.for_id(FileId::new(1)).unwrap().mode, "inplace");
        assert_eq!(disk.est_extra_bytes, 128);
    }

    /// An id outside the per-file table has no figures: there is no default
    /// that could be mistaken for a real measurement.
    #[test]
    fn a_disk_plan_has_no_figures_for_an_id_outside_it() {
        let plan = plan();
        let disk = plain_disk(&plan);
        assert!(disk.for_id(FileId::new(0)).is_some());
        assert!(
            disk.for_id(FileId::new(plan.len())).is_none(),
            "an id the disk plan does not cover is not a file with zero extra disk"
        );
    }

    /// A path that cannot be resolved keeps its place in the per-file table:
    /// dropping it would shift every later file onto the wrong id.
    #[test]
    fn the_disk_plan_keeps_its_place_when_a_path_cannot_be_resolved() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_disk", "aligned");
        let mut files: Vec<PlannedFile> = plan().iter().map(|(_, f)| f.clone()).collect();
        files.truncate(2);
        files[1].rel = "../escape.dat".into();
        let plan = RepairPlan::from_files("9.9", files);

        let disk = DiskPlan::new(&dir, None, &plan, RepairMode::Temp, 1);
        assert_eq!(disk.for_id(FileId::new(0)).unwrap().mode, "temp");
        assert_eq!(
            disk.for_id(FileId::new(1)).unwrap(),
            FileDisk {
                mode: "inplace",
                extra_bytes: 0,
            },
            "the unresolved file still occupies its own slot"
        );
    }

    /// E-2: `discard` deletes the target before writing, so it never needs a
    /// second copy (that is `temp`'s cost). For a target that is already the
    /// right size, the extra disk is 0; a truncated target still has to grow by
    /// `size - on_disk`, exactly like an in-place repair. Reporting 0 for that
    /// growth would understate the free space the run needs before it starts.
    #[test]
    fn discard_needs_the_growth_but_never_a_second_copy() {
        // foo.dat is full size; bar.dat is 16 of 64 bytes. Both lengths (and
        // the in-place verdict) are injected.
        let disk = DiskPlan::from_figures(
            &plan(),
            [
                measured(util::FileLen::Present(128), true),
                measured(util::FileLen::Present(16), true),
                measured(util::FileLen::Absent, true),
            ],
            RepairMode::Discard,
            4,
        );
        assert_eq!(
            disk.for_id(FileId::new(0)).unwrap().extra_bytes,
            0,
            "a full-size target is deleted and rewritten in place: no second copy"
        );
        assert_eq!(
            disk.for_id(FileId::new(1)).unwrap().extra_bytes,
            64 - 16,
            "a truncated target still grows to its manifest size"
        );
        assert_eq!(disk.est_extra_bytes, (64 - 16) * 4);
        // The whole file is rewritten, so the write figure is still the plan's
        // total size (the empty third file adds nothing).
        assert_eq!(disk.est_write_bytes, 128 + 64);
    }

    /// E-3: a stat that failed for anything but `NotFound` is not a
    /// zero-length file. Charging it as absent is the safe overestimate, but
    /// it must be logged with the path and the I/O error so the plan does not
    /// silently claim a disk requirement it never measured.
    #[test]
    fn an_unreadable_stat_is_charged_as_the_whole_file_and_warned() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_disk", "unreadable_stat");
        let path = dir.join("f.dat");
        std::fs::write(&path, b"12345").unwrap();
        assert_eq!(planned_on_disk(util::file_len(&path), "f.dat", &path), 5);
        let missing = dir.join("missing.dat");
        assert_eq!(
            planned_on_disk(util::file_len(&missing), "missing.dat", &missing),
            0,
            "only NotFound is an absent file"
        );

        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        let mut charged = None;
        let logs = crate::repair::test_support::logs_of(|| {
            charged = Some(planned_on_disk(
                util::FileLen::Unreadable(denied),
                "f.dat",
                &path,
            ));
        });
        assert_eq!(
            charged,
            Some(0),
            "an unreadable stat is charged as absent, the safe full-size estimate"
        );
        assert!(
            logs.contains("disk plan: cannot stat the file"),
            "the failed stat is logged: {logs}"
        );
        assert!(
            logs.contains("f.dat") && logs.contains("denied"),
            "the log names the file and the I/O error: {logs}"
        );
    }

    #[test]
    fn the_document_carries_the_mode_and_the_extra_bytes_of_each_file() {
        let plan = plan();
        let disk = DiskPlan::from_figures(
            &plan,
            [
                measured(util::FileLen::Present(128), true),
                measured(util::FileLen::Absent, true),
                measured(util::FileLen::Absent, true),
            ],
            RepairMode::Auto,
            1,
        );
        let doc = PlanDocument::new(&plan, None, &[30, 30, 0], &disk);
        assert_eq!(doc.repair[0].mode, "inplace");
        assert_eq!(doc.repair[0].extra_bytes, 0);
        assert_eq!(doc.repair[1].mode, "inplace");
        assert_eq!(doc.repair[1].extra_bytes, 64);
    }

    #[test]
    fn the_document_lists_every_file_and_the_estimates_sum_to_the_plan() {
        let (plan, purge) = (plan(), purge_plan());
        let doc = PlanDocument::new(&plan, Some(&purge), &[30, 30, 0], &plain_disk(&plan));
        assert_eq!(doc.repair.len(), 3);
        assert_eq!(doc.repair[0].rel, "game/foo.dat");
        assert_eq!(doc.repair[0].chunks_total, 2);
        assert_eq!(doc.repair[0].est_download_bytes, 30);
        assert_eq!(doc.repair[2].est_download_bytes, 0, "no chunks, no bytes");
        let sum: u64 = doc.repair.iter().map(|e| e.est_download_bytes).sum();
        assert_eq!(sum, 60, "the document must agree with the PLAN line");

        assert_eq!(doc.purge.len(), 1);
        assert_eq!(doc.purge[0].rel, "stray/orphan.dat");
        assert_eq!(doc.purge[0].size, 4096);
    }

    #[test]
    fn the_document_takes_the_scanned_downward_estimate_not_the_naive_sum() {
        // The `--scan` case: one of foo.dat's two chunks is already reusable,
        // so the plan total is 10, not the naive Σ compressed_size (60). The
        // document must carry the same split the total was folded from — the
        // old reconciliation only handled `summed < est`, which is the
        // direction that never occurs under `--scan`.
        let plan = plan();
        let doc = PlanDocument::new(&plan, None, &[10, 0, 0], &plain_disk(&plan));
        assert_eq!(doc.repair[0].est_download_bytes, 10);
        assert_eq!(doc.repair[1].est_download_bytes, 0);
        let sum = doc
            .repair
            .iter()
            .fold(0u64, |n, e| n.saturating_add(e.est_download_bytes));
        assert_eq!(sum, 10, "the document agrees with the PLAN line");
    }

    #[test]
    fn an_overflowing_write_estimate_saturates_instead_of_panicking() {
        // `size` is server manifest data. Three files at `i64::MAX` do not
        // fit in a `u64`: the debug build must not panic and a release build
        // must not wrap a smaller "estimate" onto the PLAN line.
        let plan = RepairPlan::from_files(
            "9.9",
            ["a.dat", "b.dat", "c.dat"]
                .into_iter()
                .map(|rel| PlannedFile {
                    rel: rel.into(),
                    size: i64::MAX,
                    md5: "m".into(),
                    url_prefix: Arc::from(""),
                    chunks: vec![],
                })
                .collect(),
        );
        let disk = DiskPlan::from_figures(
            &plan,
            [0; 3].map(|_| measured(util::FileLen::Absent, true)),
            RepairMode::Auto,
            3,
        );
        assert_eq!(disk.est_write_bytes, u64::MAX);
        // The peak is the largest single file (`i64::MAX`); three files in
        // flight overflow the multiplication, so that fold must saturate too.
        assert_eq!(disk.est_extra_bytes, u64::MAX);
    }

    #[test]
    fn a_short_estimate_slice_falls_back_to_a_saturating_per_file_estimate() {
        // The caller supplies the same split the total was folded from. A
        // short slice is a caller bug; the fallback over-approximates and
        // saturates, rather than inventing a zero or overflowing.
        let plan = RepairPlan::from_files(
            "9.9",
            vec![PlannedFile {
                rel: "game/huge.dat".into(),
                size: 192,
                md5: "m".into(),
                url_prefix: Arc::from(""),
                chunks: vec![
                    chunk("c0", i64::MAX),
                    chunk("c1", i64::MAX),
                    chunk("c2", i64::MAX),
                ],
            }],
        );
        let doc = PlanDocument::new(&plan, None, &[], &plain_disk(&plan));
        assert_eq!(doc.repair[0].est_download_bytes, u64::MAX);
        let sum = doc
            .repair
            .iter()
            .fold(0u64, |n, e| n.saturating_add(e.est_download_bytes));
        assert_eq!(sum, u64::MAX);
    }

    #[test]
    fn the_document_is_valid_json_with_the_documented_shape() {
        let (plan, purge) = (plan(), purge_plan());
        let doc = PlanDocument::new(&plan, Some(&purge), &[30, 30, 0], &plain_disk(&plan));
        let v: serde_json::Value = serde_json::from_str(&serde_json::to_string(&doc).unwrap())
            .expect("the document must be valid JSON");
        assert_eq!(v["repair"].as_array().unwrap().len(), 3);
        assert_eq!(v["repair"][0]["rel"], "game/foo.dat");
        assert!(v["repair"][0].get("est_download_bytes").is_some());
        assert_eq!(v["purge"][0]["rel"], "stray/orphan.dat");
    }

    #[test]
    fn writing_creates_the_parent_directory() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_plan_out", "creates_parent");
        let path = dir.join("nested").join("plan.json");
        let plan = plan();
        let doc = PlanDocument::new(&plan, None, &[30, 30, 0], &plain_disk(&plan));
        doc.write_to(&path).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("game/foo.dat"), "{written}");
        assert!(
            written.ends_with('\n'),
            "a text document ends with a newline"
        );
    }

    #[test]
    fn the_written_document_is_valid_json_ending_in_one_newline() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_plan_out", "written_shape");
        let path = dir.join("plan.json");
        let (plan, purge) = (plan(), purge_plan());
        let doc = PlanDocument::new(&plan, Some(&purge), &[30, 30, 0], &plain_disk(&plan));
        doc.write_to(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            bytes.iter().rev().take_while(|b| **b == b'\n').count(),
            1,
            "exactly one trailing newline"
        );
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).expect("the written plan must be valid JSON");
        assert_eq!(v["repair"].as_array().unwrap().len(), 3);
        assert_eq!(v["repair"][0]["rel"], "game/foo.dat");
        assert!(v["repair"][0].get("est_download_bytes").is_some());
        assert_eq!(v["purge"][0]["rel"], "stray/orphan.dat");
        assert_eq!(
            entries(&dir),
            ["plan.json"],
            "the temp is renamed away, not left beside the plan"
        );
    }

    #[test]
    fn a_failed_publish_leaves_no_temp() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_plan_out", "failed_publish");
        let path = dir.join("plan.json");
        // A directory in place of the target makes the publish fail.
        std::fs::create_dir(&path).unwrap();
        let plan = plan();
        let doc = PlanDocument::new(&plan, None, &[30, 30, 0], &plain_disk(&plan));
        let err = doc.write_to(&path).unwrap_err();
        assert!(format!("{err:#}").contains("publish"), "{err:#}");
        assert_eq!(
            entries(&dir),
            ["plan.json"],
            "a failed publish must not leave the temp behind"
        );
    }

    #[test]
    fn an_alias_shaped_plan_target_is_refused_without_touching_the_plan() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_plan_out", "keeps_target");
        let kept = dir.join("plan.json");
        let previous = b"{\"previous\":true}\n";
        std::fs::write(&kept, previous).unwrap();
        // A trailing dot aliases `plan.json` on Windows, so the shared name
        // guard refuses it before any temp is created or byte is written.
        let target = dir.join("plan.json.");
        let plan = plan();
        let doc = PlanDocument::new(&plan, None, &[30, 30, 0], &plain_disk(&plan));
        let err = doc.write_to(&target).unwrap_err();
        assert!(
            format!("{err:#}").contains("Windows-trailing dot or space"),
            "{err:#}"
        );
        assert_eq!(
            std::fs::read(&kept).unwrap(),
            previous.as_slice(),
            "the plan keeps its old contents when the target is refused"
        );
    }

    /// A target with no file name is refused before the publish names a temp:
    /// there is no name to publish under. Nothing is written anywhere.
    #[test]
    fn a_target_without_a_file_name_publishes_nothing_and_leaves_no_temp() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_plan_out", "no_file_name");
        let path = dir.join("..");
        assert!(path.file_name().is_none(), "the fixture names no file");
        let plan = plan();
        let doc = PlanDocument::new(&plan, None, &[30, 30, 0], &plain_disk(&plan));
        let err = doc.write_to(&path).unwrap_err();
        assert!(
            format!("{err:#}").contains("publish target has no file name"),
            "{err:#}"
        );
        assert!(path.is_dir(), "the directory target is untouched");
        assert!(entries(&dir).is_empty(), "no temp is written anywhere");
    }

    /// The documented publish trade, pinned: a symlink at the plan path is
    /// replaced by a regular file and the file it pointed at keeps its bytes.
    /// The case needs a symlink, and a host that provably refuses one cannot
    /// confirm the trade, so the case is skipped with the reason rather than
    /// failed — unless `GIRPR_TEST_REQUIRE_SYMLINK` says it must run. Every
    /// other failure is a broken test environment and fails loudly.
    #[cfg(unix)]
    #[test]
    fn publishing_over_a_symlink_replaces_the_link_not_its_target() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_plan_out", "symlink");
        let real = dir.join("real.json");
        std::fs::write(&real, b"old\n").unwrap();
        let path = dir.join("plan.json");
        if let Err(e) = try_symlink_dir(&real, &path) {
            // The shared decision: a proven host refusal skips the case, and
            // every other failure fails it loudly.
            symlink_fixture_decision(e, require_symlink(), FixtureRefusal::Host);
            return;
        }

        let plan = plan();
        let doc = PlanDocument::new(&plan, None, &[30, 30, 0], &plain_disk(&plan));
        doc.write_to(&path).unwrap();

        assert!(
            !std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the publish replaces the link with a regular file"
        );
        assert_eq!(
            std::fs::read(&real).unwrap(),
            b"old\n",
            "the link target is not written through"
        );
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("game/foo.dat"),
            "the requested path holds the plan"
        );
    }

    #[test]
    fn the_summary_a_plan_run_returns_is_untouched() {
        // `--print-plan` reports the plan, not a repair: no counter moves.
        let mut s = Summary::default();
        s.flags.scoped = true;
        s.total = 3;
        s.plan_file_count = 3;
        let line = summary_record(&s, 0).text();
        assert!(line.contains("skipped=0 repaired=0 failed=0"), "{line}");
        assert!(line.contains("scoped=1"), "{line}");
    }
}
