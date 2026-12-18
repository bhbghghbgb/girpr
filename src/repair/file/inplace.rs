//! The in-place repair path: scan → stage → patch → verify.
//!
//! The bounded download window lives in the `window` submodule, and step
//! 5's verify/redo tail lives in `verify`; this module owns the open, scan,
//! staging and patch steps that hand off to them.

mod verify;
mod window;

use std::io::Write;

use super::mode::{open_inplace, open_rw};
use super::temp::{DownloadedChunk, write_downloaded_chunk};
use super::{
    ChunkStats, FileCtx, FileWrites, Inplace, PlannedFile, copy_within, reusable_verdict, write_at,
    zero_fill,
};
use crate::repair::diagnostics;
use crate::repair::reuse;
use crate::report::{RamOutcome, RamPermit};
use crate::sophon::SophonChunk;
use crate::util;
use anyhow::{Context, Result};
use girpr_chunk_cost::{nonneg, saturating_nonneg_sum};
use girpr_chunk_layout::fits;
use girpr_chunk_verify::{scan_ranges, source_ok_by_chunk, source_ok_by_range};
use girpr_repair_plan::FileId;
use girpr_repair_policy::RepairMode;
use girpr_util_io::CopyWithinEnd;

use verify::verify_and_retry;
use window::window_download_chunks;

pub(super) use verify::FinalDigestMismatch;

/// Repair one file **in place**.
///
/// The file is written where it lies: only the bytes that are wrong are
/// written, at the offsets they belong at, and no `.tmp` file is created.
/// The peak extra disk is the file's *growth* rather than its size, which is
/// the whole point of the path.
///
/// The steps, in order:
///
/// 1. **open** the target `read+write` (created when it is not there),
///    clearing the read-only attribute if that is what stopped the open;
/// 2. **scan** — one read that answers everything: the whole-file MD5 (the
///    skip check), which chunks are already correct where they belong, and
///    which reuse sources are intact. Under `--scan` the plan phase already
///    read the file; when a length and modification-time check proves it has
///    not changed, that verdict is reused instead of reading it again;
/// 3. **stage** — the bytes of the chunks that have to *move* inside the
///    file are read into RAM, so the write order cannot destroy them;
/// 4. **patch** — the wrong chunks are written, ascending: from the staged
///    bytes when there are any, from a download otherwise;
/// 5. **verify** — one read is the gate: the whole-file MD5 decides. Only a
///    mismatch takes a second read, which holds the per-chunk verdicts that
///    name what to redo.
///
/// A target that cannot be opened for writing answers [`Inplace::Unavailable`]
/// and the caller writes that file the other way — through a `.tmp`, which
/// does not need write access to the target.
pub(super) async fn attempt_inplace(
    ctx: &FileCtx,
    id: FileId,
    file: &PlannedFile,
    base: &reqwest::Url,
    final_path: &std::path::Path,
    writes: &mut FileWrites,
) -> Result<Inplace> {
    let mut stats = ChunkStats {
        chunks_total: file.chunks.len() as u64,
        ..Default::default()
    };
    // An abandoned attempt settles nothing: the bytes it fetched were spent
    // (the live figure has them) but they are not part of the install, so the
    // reported `download_bytes` — "the bytes of the files that were actually
    // repaired" — does not count them. The settle happens in the unit
    // executor's fold once the file is repaired.
    attempt_inplace_inner(ctx, id, file, base, final_path, &mut stats, writes).await
}

/// The body of the in-place repair — see [`attempt_inplace`].
async fn attempt_inplace_inner(
    ctx: &FileCtx,
    id: FileId,
    file: &PlannedFile,
    base: &reqwest::Url,
    final_path: &std::path::Path,
    stats: &mut ChunkStats,
    writes: &mut FileWrites,
) -> Result<Inplace> {
    // The reuse candidates: where each chunk's bytes could be copied from.
    let sources = reuse::sources_for(&file.chunks, ctx.local_map.get(&file.rel));

    // The scan's two lists, both parallel to the chunks: where each chunk
    // *belongs*, and where its bytes could be copied from. Only chunks with a
    // candidate get a source range (see `girpr_chunk_verify::scan_ranges`); `source_owner`
    // maps those verdicts back to the chunk they belong to.
    let (dest_ranges, source_ranges, source_owner) = scan_ranges(&file.chunks, &sources);

    // 1 + 2. open, scan (or reuse the plan scan), the skip check, dry-run.
    let (mut handle, mut scan) = match open_and_scan(
        ctx,
        id,
        file,
        final_path,
        &dest_ranges,
        &source_ranges,
        &source_owner,
    )? {
        OpenScan::Finished(outcome) => return Ok(outcome),
        OpenScan::Ready { handle, scan } => (handle, scan),
    };

    // `--repair-mode discard`: the target is deleted and written from scratch.
    (handle, scan) = discard_if_requested(
        ctx,
        final_path,
        handle,
        scan,
        dest_ranges.len(),
        source_ranges.len(),
    )?;

    // The chunks that are not correct where they belong, and the stats that
    // describe them.
    let bad = plan_bad_chunks(file, &mut scan, &source_owner, stats);

    // The eager/deferred trim decision.
    trim_dead_tail(file, &sources, &handle, final_path)?;

    // The layout is pure and read-only: sort and index the chunks once here,
    // then hand the same answer to the patch and the verify/redo tail.
    let layout = file.layout();

    // 3. the tier, and the staging that goes with it. The tier is a function of
    // this file's moving bytes and the per-job cap alone (S§R2); the global pool
    // only decides *when* the charge may be held, never the tier.
    let payload = staged_payload(&file.chunks, &sources, &scan.source_ok, &bad);
    let cap = ctx.job_mem_budget;
    let tier = decide_tier(payload, cap);
    // The banded plan is pure, so it is computed before any charge: its
    // planned peak (never the cap itself) is the permit below. Over-cap is
    // not a demotion - the file is repaired in bands within the cap.
    // `Some(0)` is the "stage nothing" mode: since the T4.2 fold it takes
    // this same banded path at budget 0 (LiveCopy/Download dispositions
    // only, planned peak 0, so no permit below), and the Ordered branch
    // further down stays in the tree but unreachable from `decide_tier`
    // until T4.3 deletes it.
    // `decide_tier` bands only under a `Some` cap, so the wildcard arms
    // are unreachable for a banded tier; they keep the match total without
    // an `expect` (and a banded tier with no plan fails in the patch below).
    let banded_prep = match (tier, cap) {
        (Tier::Banded, Some(budget)) => {
            let usable = handle_len(&handle)
                .with_context(|| format!("stat {} for the banded plan", final_path.display()))?;
            let plan = reuse::banded_plan(
                &bad.iter().map(|&i| &file.chunks[i]).collect::<Vec<_>>(),
                &bad.iter().map(|&i| sources[i]).collect::<Vec<_>>(),
                &bad.iter().map(|&i| scan.source_ok[i]).collect::<Vec<_>>(),
                usable,
                budget,
            );
            // The over-cap banded log line is for a nonzero cap only: the
            // cap=0 path emits no log line (the old Ordered arm's line is
            // gone with its reachability, and nothing replaces it).
            if budget > 0 {
                tracing::info!(
                    file = %file.rel,
                    payload,
                    cap = budget,
                    planned_peak = plan.planned_peak,
                    "the moving bytes do not fit the RAM budget -> banded tier"
                );
            }
            let (salvaged, salvaged_of) = banded_salvaged(
                &plan,
                file,
                &sources,
                &scan.source_ok,
                &bad,
                usable,
                budget == 0,
            );
            Some(BandedPrep {
                plan,
                salvaged,
                salvaged_of,
            })
        }
        _ => None,
    };
    // Tier dispatch, counted once per file entering its tier's in-place patch
    // (attempt-level: a cancelled pool wait below still counts). Cap 0 now
    // dispatches Banded at budget 0 and counts here; the Ordered arm below
    // is unreachable from `decide_tier` and counts nothing.
    match tier {
        Tier::Staged => diagnostics::record_chunk_staged_file(),
        Tier::Banded => diagnostics::record_chunk_banded_file(),
        Tier::Ordered => {}
    }
    // A staged read is a RAM hold, so it takes the gate before allocating: the
    // wait is the pool's, and a stop cancels it (S§R9). A zero payload has
    // nothing to charge, and neither does a banded plan whose planned peak
    // is 0 - the cap=0 plan always is - so the permit is skipped whenever
    // the charge is 0. The banded permit charges the planner's planned peak
    // and is held for the whole attempt (v1: no settle-down on failed
    // precaptures). The permit is held for the rest of the attempt and
    // released on drop (S§R5).
    let charge = match tier {
        Tier::Staged => payload,
        Tier::Banded => banded_prep
            .as_ref()
            .map_or(0, |prep| prep.plan.planned_peak),
        Tier::Ordered => 0,
    };
    let mut permit: Option<RamPermit<'_>> = if charge > 0 {
        match ctx.summary.acquire_ram(charge) {
            RamOutcome::Held(permit) => Some(permit),
            // Not a demotion and not a shortage: the run stopped or aborted
            // while waiting. The retry loop turns this into the stopped path
            // (nothing was written) or the fail-fast fatal path.
            RamOutcome::Cancelled => {
                anyhow::bail!("the RAM wait for {charge} bytes was cancelled by a stop")
            }
        }
    } else {
        None
    };
    let captured = stage_sources(
        file,
        &sources,
        &scan.source_ok,
        &bad,
        tier,
        payload,
        &mut handle,
    )?;
    // S§R3: hold exactly what staging kept. A source that fails its read or
    // hash gate is not staged, so the declared total can overstate; settle down
    // to the captured bytes (settle never increases). Staged only: a banded
    // attempt holds its planned peak for the whole attempt.
    if tier == Tier::Staged
        && let Some(permit) = permit.as_mut()
    {
        let kept: u64 = captured
            .iter()
            .flatten()
            .map(|bytes| bytes.len() as u64)
            .sum();
        permit.settle(kept);
    }
    // The precapture pass, after the permit and before any write: the sources
    // an earlier band would overwrite are read into RAM source-ascending.
    // A capture that fails leaves its entry empty and the chunk downloads.
    let banded = banded_prep.map(|prep| {
        let precaptured = precapture_sources(file, &sources, &bad, &prep.plan, &mut handle);
        BandedPatch {
            plan: prep.plan,
            precaptured,
            salvaged: prep.salvaged,
            salvaged_of: prep.salvaged_of,
        }
    });

    // 4. patch, including the hole fill and the final length.
    patch_chunks(
        ctx,
        writes,
        &mut handle,
        Patch {
            file,
            base,
            final_path,
            sources: &sources,
            source_ok: &scan.source_ok,
            bad: &bad,
            captured: &captured,
            tier,
            layout: &layout,
            banded,
        },
        stats,
    )
    .await?;

    // 5. verify, redo what is still wrong, verify again.
    verify_and_retry(
        ctx,
        writes,
        &mut handle,
        &dest_ranges,
        &layout,
        file,
        base,
        stats,
    )
    .await
}

/// What [`open_and_scan`] ended with.
enum OpenScan {
    /// The attempt is over before any patch: skipped, dry-run, or unavailable.
    Finished(Inplace),
    /// The target is open and scanned; the patch can proceed.
    Ready {
        handle: std::fs::File,
        scan: util::Scan,
    },
}

/// Steps 1 and 2 of the in-place repair: open the target and scan it.
///
/// The scan is one read that answers everything: the whole-file MD5 (the skip
/// check), which chunks are already correct where they belong, and which reuse
/// sources are intact. Under `--scan` the plan phase already took that read;
/// [`reusable_verdict`] decides whether it can be reused.
fn open_and_scan(
    ctx: &FileCtx,
    id: FileId,
    file: &PlannedFile,
    final_path: &std::path::Path,
    dest_ranges: &[util::ScanRange<'_>],
    source_ranges: &[util::ScanRange<'_>],
    source_owner: &[usize],
) -> Result<OpenScan> {
    // 1. open. A dry run changes nothing: no file is created and no
    // attribute is cleared, so the target is only read.
    let mut handle = match open_inplace(ctx, final_path) {
        Ok(Some(f)) => f,
        Ok(None) => {
            // A dry run on a file that is not there: nothing is correct, so
            // the file would be repaired.
            tracing::info!("would repair");
            return Ok(OpenScan::Finished(Inplace::DryRun));
        }
        Err(e) => {
            // The target cannot be opened for writing. That is not a failed
            // file: the temp path does not need write access to the target,
            // so the repair still happens — through the other path. The
            // reason carries the failure itself: the caller's fallback
            // warning is the user's only sight of it, and the chain there
            // is one line ("open for writing <path>: Access is denied"),
            // not a debug-only detail.
            return Ok(OpenScan::Finished(Inplace::Unavailable(format!(
                "the target cannot be opened for writing: {e:#}"
            ))));
        }
    };

    // 2. scan. One read: the whole-file MD5, which chunks are already
    // correct, and which sources are intact. Under `--scan` the plan phase
    // already took that read; reuse it only when the guard proves the file is
    // still the one that was scanned.
    let scan = match reusable_verdict(ctx, id, file, handle.metadata()) {
        Some(v) => {
            // How long ago the plan scan ran, not how old the file's mtime is:
            // the verdict records the latter for the guard, and the two are
            // unrelated.
            let scan_age_secs = ctx
                .scan
                .as_deref()
                .and_then(|report| report.scanned_at)
                .and_then(|started| started.elapsed().ok())
                .map(|age| age.as_secs());
            tracing::debug!(
                file = %file.rel,
                scan_age_secs = ?scan_age_secs,
                "reusing the plan scan in the in-place writer"
            );
            diagnostics::record_plan_scan_reused();
            util::Scan {
                file_md5: v.file_md5,
                file_len: v.file_len,
                dest_ok: v.dest_ok.clone(),
                source_ok: source_ok_by_range(&v.source_ok, source_owner),
            }
        }
        None => util::scan_reader(&mut handle, dest_ranges, source_ranges)
            .with_context(|| format!("scan {}", file.rel))?,
    };
    tracing::debug!(
        actual_md5 = %scan.file_md5,
        expect_md5 = %file.md5,
        on_disk = scan.file_len,
        "scanned"
    );
    // The skip is a declaration match, not a digest match alone: the scan's
    // length must be the declared size. A missing target was created by the
    // open above, so it scans as the empty file; without the length half, a
    // declaration pairing the empty digest with a non-zero size would skip
    // a file that is not there at all.
    if scan.file_len == nonneg(file.size) && scan.file_md5.matches_hex(&file.md5) {
        tracing::debug!(actual_md5 = %scan.file_md5, "check: md5 match -> skip");
        return Ok(OpenScan::Finished(Inplace::Skipped));
    }
    if ctx.dry_run {
        tracing::info!("would repair");
        return Ok(OpenScan::Finished(Inplace::DryRun));
    }
    Ok(OpenScan::Ready { handle, scan })
}

/// `--repair-mode discard`: delete the target and write it from scratch.
///
/// The peak extra disk is the file's growth (0 when the target is already
/// full size), never a second copy, and a full download for the file — the
/// trade the mode exists to offer. The delete happens *after* the skip check,
/// so an intact file is never deleted. Every other mode returns the open
/// handle and its scan unchanged.
fn discard_if_requested(
    ctx: &FileCtx,
    final_path: &std::path::Path,
    handle: std::fs::File,
    scan: util::Scan,
    dest_len: usize,
    source_len: usize,
) -> Result<(std::fs::File, util::Scan)> {
    if ctx.repair_mode != RepairMode::Discard {
        return Ok((handle, scan));
    }
    drop(handle);
    discard_target(final_path)?;
    let handle = open_rw(final_path).with_context(|| format!("create {}", final_path.display()))?;
    // The file is gone: every chunk has to be written, and there is nothing
    // left to reuse from. `absent` is per range, not per chunk, so it is
    // remapped below like every other scan.
    let scan = util::Scan::absent(dest_len, source_len);
    Ok((handle, scan))
}

/// The chunks that are not correct where they belong, plus the kept-chunk
/// accounting the repaired log reports.
fn plan_bad_chunks(
    file: &PlannedFile,
    scan: &mut util::Scan,
    source_owner: &[usize],
    stats: &mut ChunkStats,
) -> Vec<usize> {
    // Back to one source verdict per chunk, in the plan's order: a chunk with
    // no source has no intact source, by definition. Everything below indexes
    // `source_ok` by chunk, and the discard scan is per range like the rest.
    // The scan answers one verdict per source range, so the two lists are the
    // same length here.
    debug_assert_eq!(
        source_owner.len(),
        scan.source_ok.len(),
        "the scan answers one source verdict per source range"
    );
    scan.source_ok = source_ok_by_chunk(file.chunks.len(), source_owner, &scan.source_ok);

    // The chunks that are not correct where they belong. `file.chunks` is
    // sorted by offset (the plan guarantees it), so this list is ascending
    // too — which is the order the patch loop writes in.
    let bad: Vec<usize> = (0..file.chunks.len())
        .filter(|&i| !scan.dest_ok[i])
        .collect();
    stats.chunks_kept = (file.chunks.len() - bad.len()) as u64;
    tracing::debug!(bad = bad.len(), kept = stats.chunks_kept, "in-place plan");
    bad
}

/// The eager trim: when no reuse candidate reaches past the target's end, the
/// tail is dead weight and can be released before a single byte is written.
///
/// **The other half is logged too.** The trim's outcome is not in the output
/// contract — the file ends at the target size either way, and the difference
/// is the *peak* disk usage, which nothing reports. The log is the only place
/// the outcome is visible, so both branches say which one they took.
fn trim_dead_tail(
    file: &PlannedFile,
    sources: &[Option<u64>],
    handle: &std::fs::File,
    final_path: &std::path::Path,
) -> Result<()> {
    let have = handle_len(handle)
        .with_context(|| format!("stat {} before the trim", final_path.display()))?;
    if have > nonneg(file.size) {
        if trim_is_free(file, &file.chunks, sources) {
            tracing::debug!(before = have, after = file.size, "trimming the dead tail");
            diagnostics::record_dead_tail_trimmed();
            handle.set_len(nonneg(file.size))?;
        } else {
            // The deferred trim: a reuse candidate reaches past the target's
            // end, so the tail is not dead weight. The trim waits for the end
            // and the file grows during the repair instead.
            tracing::debug!(
                before = have,
                after = file.size,
                "a reuse candidate reaches past the target's end: the trim is \
                 deferred to the end (the file grows during the repair)"
            );
            diagnostics::record_trim_deferred();
        }
    }
    Ok(())
}

/// Step 3's decision: which way the file is written, from the file's own
/// moving bytes and the per-job cap alone (S§R2).
///
/// `Staged` reads the bytes that have to move into RAM, so **every** source
/// survives and the writes run forward. `Banded` writes the wrong chunks in
/// bands planned within the cap: precaptured and band-captured sources are
/// read into RAM in bounded amounts, live sources are read from the file at
/// the moment they are written, and the rest download. `Ordered` stages
/// nothing and reads each surviving source from the file at write time, in
/// the order that keeps the most of them alive.
///
/// `Some(0)` is the "stage nothing" mode: it goes `Banded` at budget 0 -
/// even a zero payload - where the planner's plan is LiveCopy/Download
/// dispositions only with a planned peak of 0 (the T4.2 fold; `Ordered`
/// below remains in the tree but is unreachable from here until T4.3). A
/// payload over a nonzero cap likewise goes `Banded`, repaired in bands
/// within the cap, never demoted to a cheaper tier. Anything else stages,
/// including a zero payload, which has nothing to charge.
fn decide_tier(payload: u64, cap: Option<u64>) -> Tier {
    match cap {
        Some(0) => Tier::Banded,
        Some(cap) if payload > cap => Tier::Banded,
        _ => Tier::Staged,
    }
}

/// Step 3 continued: read every staged source into RAM, hash-gated.
///
/// Every byte written is hash-gated before it lands, and a staged source is a
/// write's source: gate it here too (see [`capture_source`]).
///
/// Only bad chunks with a scan-verdicted source are captured. The tier and
/// payload gates stay here in the caller, so `capture_source` is the shared
/// per-chunk capture used by Staged, by the banded precapture pass and by
/// band captures.
fn stage_sources(
    file: &PlannedFile,
    sources: &[Option<u64>],
    source_ok: &[bool],
    bad: &[usize],
    tier: Tier,
    payload: u64,
    handle: &mut std::fs::File,
) -> Result<Vec<Option<Vec<u8>>>> {
    let mut captured: Vec<Option<Vec<u8>>> = vec![None; file.chunks.len()];
    if !matches!(tier, Tier::Staged) || payload == 0 {
        return Ok(captured);
    }
    for &i in bad {
        if !source_ok[i] {
            continue;
        }
        let Some(off) = sources[i] else { continue };
        captured[i] = capture_source(handle, &file.rel, &file.chunks[i], off);
    }
    Ok(captured)
}

/// Capture one chunk's source whole into RAM from `off`, hash-gated.
///
/// The scan already verdicts each source range, but this hash is **not** a
/// redundant second computation. The scan's `source_ok` describes the bytes at
/// scan time; the bytes read here are the ones that will actually be written,
/// read after the open, the optional discard/trim and the tier decision. The
/// hash is folded into this single capture read — the bytes are read once and
/// hashed while in hand — and is the TOCTOU re-check that keeps the "no byte is
/// written from an unverified source" invariant. Dropping it in favour of the
/// older verdict would weaken that guard, so it stays deliberately.
///
/// Returns `Some(bytes)` only when the source reads whole and its hash
/// matches. A source that cannot even be read whole (short file, failed seek,
/// unreservable declared size) is left uncaptured — the caller downloads the
/// chunk — with the failure warned and counted, exactly as the temp path's
/// reuse read falls back. Only a hash mismatch is silent bookkeeping: it
/// returns `None` at debug level and is not counted.
fn capture_source(
    handle: &mut std::fs::File,
    rel: &str,
    c: &SophonChunk,
    off: u64,
) -> Option<Vec<u8>> {
    let bytes = match util::read_range(handle, off, nonneg(c.uncompressed_size)) {
        Ok(bytes) => bytes,
        Err(e) => {
            // A source that cannot be read whole — a short file, a
            // failed seek, or a declared size that cannot be reserved —
            // leaves the chunk uncaptured, so the caller downloads it: the
            // same fallback the temp reuse read takes. The failure stays
            // visible at WARN and counted, unlike a hash mismatch below,
            // which is the expected "candidate did not verify" outcome.
            tracing::warn!(
                chunk = %c.id,
                file = %rel,
                error = %format!("{e:#}"),
                "staged source cannot be read -> download"
            );
            diagnostics::record_reuse_io_fallback();
            return None;
        }
    };
    let h = util::md5::md5_digest(&bytes);
    if !h.matches_hex(&c.uncompressed_md5) {
        tracing::debug!(chunk = %c.id, "staged bytes do not match -> download");
        return None;
    }
    Some(bytes)
}

/// The banded tier's `record_order` figures (see
/// [`crate::repair::diagnostics::RepairDiagnostics::salvaged`]): the planned
/// retained count over its denominator. Over a nonzero cap the denominator
/// is the sourceful bad chunks - *sourceful* is the planner's eligibility
/// predicate, a scan-verified source that fits inside the usable file
/// length, and every retained (non-download) disposition is sourceful by
/// the planner's construction.
///
/// At budget 0 (`zero_budget`) the denominator is instead **every** bad
/// chunk considered, download-only chunks included - the Ordered tier's
/// denominator, pinned in T4.1 (`banded_b0_*`) so the B=0 figures
/// reproduce byte-identically (kept chunks never enter `bad`, so they are
/// excluded either way). The numerator is the planner's retained count at
/// B=0 - its live (LiveCopy) count under the bytes direction pick, which
/// on a divergent geometry deliberately differs from Ordered's live-count
/// pick (the accepted B1(c) consequence, 2026-12-19).
fn banded_salvaged(
    plan: &reuse::BandedPlan,
    file: &PlannedFile,
    sources: &[Option<u64>],
    source_ok: &[bool],
    bad: &[usize],
    usable: u64,
    zero_budget: bool,
) -> (u64, u64) {
    let salvaged_of = if zero_budget {
        bad.len() as u64
    } else {
        bad.iter()
            .filter(|&&i| {
                source_ok[i]
                    && sources[i]
                        .is_some_and(|r| fits(r, nonneg(file.chunks[i].uncompressed_size), usable))
            })
            .count() as u64
    };
    let salvaged = plan
        .dispositions
        .iter()
        .filter(|&&d| d != reuse::BandedDisposition::Download)
        .count() as u64;
    (salvaged, salvaged_of)
}

/// The banded precapture pass: read every `Precaptured` chunk's source whole
/// into RAM, hash-gated, in source-ascending order (free before any write;
/// merges into sequential runs). Indexed by bad-chunk position. A capture
/// that fails leaves its entry empty, so the chunk downloads at its write -
/// the downgrade-only semantics of [`patch_banded_chunks`].
fn precapture_sources(
    file: &PlannedFile,
    sources: &[Option<u64>],
    bad: &[usize],
    plan: &reuse::BandedPlan,
    handle: &mut std::fs::File,
) -> Vec<Option<Vec<u8>>> {
    let mut captured: Vec<Option<Vec<u8>>> = vec![None; bad.len()];
    let mut positions: Vec<usize> = (0..bad.len())
        .filter(|&k| plan.dispositions[k] == reuse::BandedDisposition::Precaptured)
        .collect();
    positions.sort_by_key(|&k| sources[bad[k]].unwrap_or(u64::MAX));
    for k in positions {
        let i = bad[k];
        let Some(off) = sources[i] else { continue };
        captured[k] = capture_source(handle, &file.rel, &file.chunks[i], off);
        if let Some(bytes) = &captured[k] {
            diagnostics::record_banded_precaptured_bytes(bytes.len() as u64);
        }
    }
    captured
}

/// What one ordered-tier in-file copy ended with.
#[derive(Debug)]
enum OrderedCopy {
    /// The source was read whole and every piece landed.
    Copied,
    /// The source could not be read whole, so the caller downloads the
    /// chunk instead.
    SourceUnreadable,
}

/// Copy one live ordered-tier source from inside the file.
///
/// The scan verdict said this source was intact, and the salvage order kept
/// it alive — but the bytes are read again here, at write time, and that
/// read can still fail: the file may have been cut short since the scan, or
/// the storage may refuse it now. A source-side failure therefore takes the
/// staged tier's fallback exactly: warned, counted as a reuse I/O fallback,
/// and left for the caller to download — never an aborted attempt. Pieces
/// that landed before the failure stay charged and settled, and the download
/// rewrites the whole chunk over them, the same accounting the temp path's
/// reuse-copy fallback makes.
///
/// A write failure or a refused charge/settle is not a source failure and
/// keeps propagating as the `Err` it always was: no download answers a
/// destination that cannot be written, and a ceiling refusal must stop.
fn copy_ordered_source(
    ctx: &FileCtx,
    writes: &mut FileWrites,
    handle: &mut std::fs::File,
    scratch: &mut Vec<u8>,
    src: u64,
    c: &SophonChunk,
    rel: &str,
) -> Result<OrderedCopy> {
    match copy_within(
        ctx,
        writes,
        handle,
        scratch,
        src,
        nonneg(c.offset),
        nonneg(c.uncompressed_size),
    )? {
        CopyWithinEnd::Complete => Ok(OrderedCopy::Copied),
        CopyWithinEnd::Failed(e) => {
            tracing::warn!(
                chunk = %c.id,
                file = %rel,
                error = %e,
                "ordered source cannot be read -> download"
            );
            diagnostics::record_reuse_io_fallback();
            Ok(OrderedCopy::SourceUnreadable)
        }
        CopyWithinEnd::Short { have, want } => {
            tracing::warn!(
                chunk = %c.id,
                file = %rel,
                error = %format!("in-file copy ended after {have} of {want} bytes"),
                "ordered source cannot be read -> download"
            );
            diagnostics::record_reuse_io_fallback();
            Ok(OrderedCopy::SourceUnreadable)
        }
    }
}

/// The banded plan before its precapture pass: the planner's plan and the
/// `record_order` figures it implies.
struct BandedPrep {
    plan: reuse::BandedPlan,
    salvaged: u64,
    salvaged_of: u64,
}

/// The banded tier's plan-side state: the planner's plan, the precaptured
/// sources (indexed by bad-chunk position, dropped as written), and the
/// `record_order` figures the plan implies.
struct BandedPatch {
    plan: reuse::BandedPlan,
    precaptured: Vec<Option<Vec<u8>>>,
    salvaged: u64,
    salvaged_of: u64,
}

/// The plan-side inputs to [`patch_chunks`]: what is wrong, where its bytes
/// come from, and the write tier the patch runs in.
struct Patch<'a> {
    file: &'a PlannedFile,
    base: &'a reqwest::Url,
    final_path: &'a std::path::Path,
    sources: &'a [Option<u64>],
    source_ok: &'a [bool],
    bad: &'a [usize],
    captured: &'a [Option<Vec<u8>>],
    tier: Tier,
    layout: &'a girpr_repair_plan::Layout,
    banded: Option<BandedPatch>,
}

/// Step 4: write the wrong chunks, fill the holes, and end at the target size.
async fn patch_chunks(
    ctx: &FileCtx,
    writes: &mut FileWrites,
    handle: &mut std::fs::File,
    patch: Patch<'_>,
    stats: &mut ChunkStats,
) -> Result<()> {
    let Patch {
        file,
        base,
        final_path,
        sources,
        source_ok,
        bad,
        captured,
        tier,
        layout,
        banded,
    } = patch;
    // The layout is the disjointness proof. With no overlap, each chunk owns a
    // byte range no other chunk ever writes, so its download can be fetched,
    // decoded and written independently of the others. An overlap, the banded
    // tier (its window would write at destinations before later bands read
    // their sources) or the ordered tier keeps the strict sequential order:
    // a source the order keeps alive can live inside another chunk's range.
    let disjoint_downloads = tier == Tier::Staged && layout.overlaps.is_empty();

    // The order (ordered tier only): the direction that keeps the most
    // sources alive, and which sources those are. Only the sources the scan
    // found intact can be salvaged — the rest have to be downloaded. The
    // banded tier's order and dispositions come from its planner instead.
    // This Ordered arm is unreachable from `decide_tier` since T4.2 routed
    // cap 0 through Banded at budget 0; it remains until T4.3 deletes it.
    let order = match tier {
        Tier::Staged | Tier::Banded => None,
        Tier::Ordered => {
            let chunks: Vec<&SophonChunk> = bad.iter().map(|&i| &file.chunks[i]).collect();
            let srcs: Vec<Option<u64>> = bad
                .iter()
                .map(|&i| if source_ok[i] { sources[i] } else { None })
                .collect();
            let usable = handle_len(handle)
                .with_context(|| format!("stat {} for the salvage order", final_path.display()))?;
            let o = reuse::salvage_order_refs(&chunks, &srcs, usable);
            tracing::info!(
                file = %file.rel,
                ascending = o.ascending,
                salvaged = o.live_count(),
                of = chunks.len(),
                "ordered tier"
            );
            diagnostics::record_order(o.ascending, o.live_count() as u64, chunks.len() as u64);
            Some(o)
        }
    };

    // For a disjoint staged layout, fetch+decode the download chunks in a
    // bounded window before the write loop. Each task streams into its own
    // handle at the chunk's offset; results are folded in chunk order so the
    // per-file accounting and the first error are deterministic even though
    // the network work overlaps. Every task is drained, so a reservation made
    // by an in-flight chunk is settled even when an earlier one fails.
    if disjoint_downloads {
        let idxs: Vec<usize> = bad
            .iter()
            .copied()
            .filter(|&i| captured[i].is_none())
            .collect();
        if !idxs.is_empty() {
            window_download_chunks(ctx, file, base, final_path, &idxs, stats, writes).await?;
        }
    }

    // The banded tier writes band by band in plan order; downloads inside a
    // band run sequentially through the streamed seam (no download window:
    // a window write would land before later bands read their sources).
    // The hole fill and final length below are shared with the other tiers.
    if tier == Tier::Banded {
        match banded {
            Some(mut banded) => {
                patch_banded_chunks(
                    ctx,
                    writes,
                    handle,
                    file,
                    base,
                    sources,
                    bad,
                    &mut banded,
                    stats,
                )
                .await?;
            }
            // Unreachable by `decide_tier`'s invariant; fail the attempt
            // rather than guess a write order without a plan.
            None => anyhow::bail!("a banded tier reached the patch without its plan"),
        }
    } else {
        // Ascending in the staged tier (forward writes), in the salvage order in
        // the ordered tier. One scratch buffer serves the whole patch: the chunks
        // written on this handle are written one at a time, so the copy pieces
        // reuse it.
        let mut scratch = Vec::new();
        let mut write_order: Vec<usize> = (0..bad.len()).collect();
        if let Some(o) = &order
            && !o.ascending
        {
            write_order.reverse();
        }
        for k in write_order {
            let i = bad[k];
            let c = &file.chunks[i];
            let dst = nonneg(c.offset);
            if let Some(bytes) = &captured[i] {
                // A staged source: the bytes are already verified.
                write_at(ctx, writes, handle, dst, bytes)?;
                stats.chunks_reused += 1;
            } else if disjoint_downloads {
                // Already fetched, decoded, written and accounted for by the
                // bounded window.
                continue;
            } else {
                // The source survives the order: copy it from inside the file.
                // A source that can no longer be read whole falls back to the
                // download below, exactly as an unstaged staged source does.
                let mut needs_download = true;
                if let Some(o) = &order
                    && o.live[k]
                    && let Some(src) = sources[i]
                    && matches!(
                        copy_ordered_source(ctx, writes, handle, &mut scratch, src, c, &file.rel)?,
                        OrderedCopy::Copied
                    )
                {
                    stats.chunks_reused += 1;
                    needs_download = false;
                }
                if needs_download {
                    write_downloaded_chunk(DownloadedChunk {
                        ctx,
                        base,
                        c,
                        out: &mut *handle,
                        stats: &mut *stats,
                        writes: &mut *writes,
                    })
                    .await?;
                }
            }
        }
    }

    // A hole in the chunk coverage would keep the old file's stale bytes,
    // so it is zero-filled. The fill happens **after** the writes: in the
    // ordered tier a hole can still hold a source that a later chunk needs.
    for (offset, len) in &layout.gaps {
        zero_fill(ctx, writes, handle, *offset, *len)?;
    }

    // The file must end at its manifest size: shorter means the tail is
    // missing, longer means it is dead weight.
    handle.set_len(nonneg(file.size))?;
    handle.flush()?;
    Ok(())
}

/// Step 4, banded tier: write the bad chunks band by band, in plan order.
///
/// Per band: capture the band's `BandCaptured` sources (source-ascending via
/// [`capture_source`]), write the band in plan order, then drop the band's
/// captures. `Precaptured` entries drop as written. The executor is
/// downgrade-only: a precapture or band capture that failed (empty entry)
/// and a live copy whose source cannot be read whole all land on a download
/// at the same destination in the same order - the semantics
/// [`copy_ordered_source`] establishes. Downloads run sequentially through
/// the streamed seam; there is no download window in the banded tier.
#[allow(clippy::too_many_arguments)] // one banded patch's inputs: context, handle, plan sources and stats
async fn patch_banded_chunks(
    ctx: &FileCtx,
    writes: &mut FileWrites,
    handle: &mut std::fs::File,
    file: &PlannedFile,
    base: &reqwest::Url,
    sources: &[Option<u64>],
    bad: &[usize],
    banded: &mut BandedPatch,
    stats: &mut ChunkStats,
) -> Result<()> {
    use reuse::BandedDisposition;

    diagnostics::record_order(banded.plan.ascending, banded.salvaged, banded.salvaged_of);
    let mut scratch = Vec::new();
    // This band's captures, indexed by bad-chunk position, cleared per band.
    let mut band_captures: Vec<Option<Vec<u8>>> = vec![None; bad.len()];
    for band in &banded.plan.bands {
        diagnostics::record_banded_band();
        // Capture source-ascending, before any write in this band, so no
        // write in the band can clobber a source another chunk still needs.
        let mut capture_order: Vec<usize> = band
            .iter()
            .copied()
            .filter(|&k| banded.plan.dispositions[k] == BandedDisposition::BandCaptured)
            .collect();
        capture_order.sort_by_key(|&k| sources[bad[k]].unwrap_or(u64::MAX));
        for k in capture_order {
            let i = bad[k];
            if let Some(off) = sources[i] {
                band_captures[k] = capture_source(handle, &file.rel, &file.chunks[i], off);
            }
        }
        // Write the band in plan order.
        for &k in band {
            let i = bad[k];
            let c = &file.chunks[i];
            let dst = nonneg(c.offset);
            let mut reused = false;
            match banded.plan.dispositions[k] {
                BandedDisposition::Precaptured => {
                    if let Some(bytes) = banded.precaptured[k].take() {
                        write_at(ctx, writes, handle, dst, &bytes)?;
                        reused = true;
                    }
                }
                BandedDisposition::BandCaptured => {
                    if let Some(bytes) = band_captures[k].take() {
                        write_at(ctx, writes, handle, dst, &bytes)?;
                        reused = true;
                    }
                }
                BandedDisposition::LiveCopy => {
                    if let Some(src) = sources[i]
                        && matches!(
                            copy_ordered_source(
                                ctx,
                                writes,
                                handle,
                                &mut scratch,
                                src,
                                c,
                                &file.rel
                            )?,
                            OrderedCopy::Copied
                        )
                    {
                        reused = true;
                    }
                }
                BandedDisposition::Download => {}
            }
            if reused {
                stats.chunks_reused += 1;
            } else {
                // Planned download, or a runtime downgrade (failed capture or
                // unreadable live source): download at this destination, in
                // this order.
                write_downloaded_chunk(DownloadedChunk {
                    ctx,
                    base,
                    c,
                    out: &mut *handle,
                    stats,
                    writes,
                })
                .await?;
            }
        }
        // Drop this band's captures before the next band captures its own.
        for &k in band {
            band_captures[k] = None;
        }
    }
    Ok(())
}

/// The handle's current length, with the stat error preserved.
///
/// The shared classifier keeps both error states' original `io::Error`, so
/// this is the same `io::Result` the two sites got from `handle.metadata()?`
/// and the `?` path — and the failed-file outcome behind it — is unchanged.
fn handle_len(handle: &std::fs::File) -> std::io::Result<u64> {
    match util::classify_metadata(handle.metadata()) {
        util::MetadataFact::Found { len, .. } => Ok(len),
        util::MetadataFact::Absent(e) | util::MetadataFact::Unreadable(e) => Err(e),
    }
}

/// Is trimming the file's dead tail free?
///
/// The tail past the manifest's size is dead weight, and releasing it before
/// a single byte is written is the whole point of the eager trim. It is only
/// free when no **reuse candidate** reaches past the target's end: a source
/// the trim would delete is a source that is gone.
///
/// **The candidates are the plan's sources, not every entry in the local reuse
/// map.** The map carries one entry per *distinct chunk identity* of the file,
/// so an entry the repair never reads is in it too — and the map's last entry
/// always ends at the old file's end, because the file's chunks tile it. With
/// the map's rule the tail is therefore never dead weight: the eager trim
/// could not fire for **any** file, and the branch was dead code.
///
/// The plan's sources are the map entries the repair actually reads — one per
/// chunk, the first match for its identity — and a chunk with no candidate has
/// none. That is the same set the salvage rule uses, and it is exactly what
/// "no reuse candidate has `r + s > size`" says.
///
/// The test is still **conservative** where it matters: the sources are read
/// from the file the trim shortens, so every one of them has to be inside the
/// target's end, and a candidate that is not is a candidate the trim would
/// destroy.
pub(super) fn trim_is_free(
    file: &PlannedFile,
    chunks: &[SophonChunk],
    sources: &[Option<u64>],
) -> bool {
    let size = nonneg(file.size);
    chunks.iter().zip(sources).all(|(c, src)| {
        let Some(r) = *src else { return true };
        let s = nonneg(c.uncompressed_size);
        // An overflowing end is unrepresentable and therefore certainly past
        // any real target: treat it as outside, never as inside.
        fits(r, s, size)
    })
}

/// The bytes the staged tier would have to hold in RAM: the sum of the
/// server-declared uncompressed sizes of the bad chunks that still have an
/// intact salvage source.
///
/// `uncompressed_size` is server-controlled and only clamped at zero, not
/// bounded. Three chunks at `i64::MAX` do not fit a `u64`: a plain `.sum()`
/// wraps to `0` in release — the "stage nothing" sentinel with no RAM
/// reservation at all — and panics in debug. Saturate like every other
/// server-size estimate, so a corrupt manifest fails the reservation and
/// falls back to the ordered tier instead of bypassing the budget.
fn staged_payload(
    chunks: &[SophonChunk],
    sources: &[Option<u64>],
    source_ok: &[bool],
    bad: &[usize],
) -> u64 {
    saturating_nonneg_sum(
        bad.iter()
            .filter(|&&i| sources[i].is_some() && source_ok[i])
            .map(|&i| chunks[i].uncompressed_size),
    )
}

/// Delete the target for `--repair-mode discard`.
///
/// `NotFound` is success: the file is already gone, which is what the mode
/// wanted. Every other error is fatal: a refused delete (read-only
/// attribute, ACL, sharing violation) must not become a later
/// `create <path>: access denied` or silently keep old bytes while every
/// chunk is treated as missing.
fn discard_target(path: &std::path::Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("discard {}", path.display())),
    }
}

/// Which way the file is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    /// The bytes that have to move inside the file are staged in RAM, so
    /// every source survives and the writes run forward.
    Staged,
    /// The moving bytes exceed a nonzero cap, or the cap is 0: the wrong
    /// chunks are written in bands planned within the cap (precapture, band
    /// captures, live copies, downloads), so no source a band can save is
    /// given up. At budget 0 the plan is live copies and downloads only.
    Banded,
    /// No staging: the sources are read from the file at the moment they are
    /// written, and the write order is the one that keeps the most of them
    /// alive. Unreachable from `decide_tier` since the T4.2 fold routed
    /// cap 0 through `Banded` at budget 0; kept in the tree until T4.3
    /// deletes it.
    #[allow(dead_code)] // constructed by no path until T4.3 deletes the arm
    Ordered,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    use girpr_chunk_verify::{Verdict, Verified, verify_in_place};

    use super::super::{COARSE_MTIME_TICK, mtime_predates_scan};
    use super::*;
    use crate::repair::scan::ScanReport;
    use crate::report::Summary;
    use crate::retry::BackoffPolicy;
    use crate::test_support::stamp_ago;
    use crate::util::Md5;
    use girpr_repair_plan::LocalChunkMap;
    use girpr_repair_plan::RepairPlan;

    /// R-4: a failed delete in discard mode must be reported as the delete,
    /// not ignored and then blamed on the re-open. A directory at the target
    /// is the portable way to make `remove_file` fail while the path exists.
    #[test]
    fn a_refused_discard_names_the_delete() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "discard_refused");
        let target = dir.join("foo.dat");
        std::fs::create_dir_all(&target).unwrap();
        let err = discard_target(&target).expect_err("a directory cannot be removed as a file");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("discard") && chain.contains(&target.display().to_string()),
            "the delete is the failing step and must be named: {chain}"
        );
        assert!(target.exists(), "a refused delete leaves the path alone");
    }

    /// The skip check is a size check as well as a digest check. A missing
    /// target is created by the open, so it scans as the empty file; a
    /// declaration that pairs the empty digest with a non-zero size must not
    /// be reported skipped for it. A genuinely empty declaration still
    /// skips.
    #[test]
    fn a_missing_file_is_not_skipped_on_the_empty_digest_alone() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "declared_size_skip");
        let missing = dir.join("missing.dat");
        let file = PlannedFile {
            rel: "missing.dat".into(),
            size: 100,
            md5: Md5::EMPTY.to_hex(),
            url_prefix: Arc::from(""),
            chunks: Vec::new(),
        };
        let mut ctx = test_ctx(None);
        ctx.dry_run = false;
        match open_and_scan(&ctx, FileId::new(0), &file, &missing, &[], &[], &[])
            .expect("opening and scanning a missing target is not an error")
        {
            OpenScan::Finished(Inplace::Skipped) => {
                panic!("an empty scan must not skip a file declared at 100 bytes")
            }
            OpenScan::Finished(Inplace::DryRun) => panic!("a non-dry-run scan is not a dry run"),
            OpenScan::Finished(Inplace::Unavailable(_)) => {
                panic!("the target opened for writing")
            }
            OpenScan::Finished(Inplace::Repaired(_)) => panic!("nothing was repaired yet"),
            OpenScan::Ready { scan, .. } => {
                assert_eq!(scan.file_len, 0);
                assert_eq!(scan.file_md5, Md5::EMPTY);
            }
        }

        let empty = dir.join("empty.dat");
        std::fs::write(&empty, b"").unwrap();
        let file = PlannedFile {
            size: 0,
            ..file.clone()
        };
        match open_and_scan(&ctx, FileId::new(0), &file, &empty, &[], &[], &[])
            .expect("opening and scanning an empty target is not an error")
        {
            OpenScan::Finished(Inplace::Skipped) => {}
            _ => panic!("a declared empty file with the empty digest is skipped"),
        }
    }

    /// The fallback reason the caller warns with carries the open failure
    /// itself, not just that the target could not be opened: a directory
    /// where the file belongs cannot be opened for writing on any host,
    /// and the chain names the path that refused.
    #[test]
    fn an_unopenable_target_names_the_failure_in_the_fallback_reason() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "unavailable_reason");
        let target = dir.join("foo.dat");
        std::fs::create_dir_all(&target).unwrap();
        let file = PlannedFile {
            rel: "foo.dat".into(),
            size: 10,
            md5: Md5::EMPTY.to_hex(),
            url_prefix: Arc::from(""),
            chunks: Vec::new(),
        };
        let mut ctx = test_ctx(None);
        ctx.dry_run = false;
        match open_and_scan(&ctx, FileId::new(0), &file, &target, &[], &[], &[]) {
            Ok(OpenScan::Finished(Inplace::Unavailable(reason))) => {
                assert!(
                    reason.contains("the target cannot be opened for writing"),
                    "{reason}"
                );
                assert!(
                    reason.contains(&target.display().to_string()),
                    "the reason names the refusing path: {reason}"
                );
            }
            Ok(_) => panic!("a directory cannot be opened for writing"),
            Err(e) => panic!("an unopenable target falls back, not fails: {e:#}"),
        }
    }

    /// A dry run opens the target read-only, and a read-only open of a
    /// special file blocks: a present non-regular target is refused before
    /// the open, so the attempt falls back instead of parking the slot.
    /// A directory is the portable stand-in; the FIFO itself is pinned on
    /// Unix in the scan and temp suites.
    #[test]
    fn a_dry_run_never_opens_a_non_regular_target() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "dry_run_non_regular");
        let target = dir.join("foo.dat");
        std::fs::create_dir_all(&target).unwrap();
        let file = PlannedFile {
            rel: "foo.dat".into(),
            size: 10,
            md5: Md5::EMPTY.to_hex(),
            url_prefix: Arc::from(""),
            chunks: Vec::new(),
        };
        let mut ctx = test_ctx(None);
        ctx.dry_run = true;
        match open_and_scan(&ctx, FileId::new(0), &file, &target, &[], &[], &[]) {
            Ok(OpenScan::Finished(Inplace::Unavailable(reason))) => {
                assert!(
                    reason.contains("not a regular file"),
                    "the reason names the refusal: {reason}"
                );
            }
            Ok(_) => panic!("a directory must not open for a dry run"),
            Err(e) => panic!("a non-regular target falls back, not fails: {e:#}"),
        }
    }

    /// A target that disappeared between the open and the delete still gives
    /// discard mode what it asked for.
    #[test]
    fn an_already_absent_discard_target_is_not_an_error() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "discard_absent");
        discard_target(&dir.join("gone.dat")).expect("absent is the desired state");
    }

    /// P-2: the two in-place stat sites used a bare `handle.metadata()?`, so
    /// the failure arm could only be read. The shared classifier keeps the
    /// error itself, and `handle_len` hands it back to the caller's `?`, which
    /// still fails the file (exit `3`) with the site's path context.
    #[test]
    fn a_failed_inplace_stat_preserves_the_error() {
        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        match util::classify_metadata(Err(denied)) {
            util::MetadataFact::Unreadable(e) => {
                assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
                assert_eq!(e.to_string(), "denied");
            }
            other => panic!("an ACL failure is a stat failure, not a length: {other:?}"),
        }
    }

    /// The length half of the same classifier: the handle's metadata is what
    /// the trim and the salvage order consume.
    #[test]
    fn an_inplace_stat_reports_the_handle_length() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "stat_len");
        let path = dir.join("foo.dat");
        std::fs::write(&path, b"12345").unwrap();
        let handle = std::fs::File::open(&path).unwrap();
        assert_eq!(handle_len(&handle).unwrap(), 5);
    }

    fn chunk(id: &str, size: i64) -> SophonChunk {
        chunk_at(id, &format!("md5-{id}"), 0, size)
    }

    pub(super) fn chunk_at(id: &str, md5: &str, offset: i64, size: i64) -> SophonChunk {
        SophonChunk {
            id: id.into(),
            uncompressed_md5: md5.into(),
            offset,
            compressed_size: size,
            uncompressed_size: size,
            unknown: 0,
            compressed_md5: String::new(),
        }
    }

    /// S-2: the payload is the one server-size sum that did not saturate. Three
    /// chunks at `i64::MAX` overflow a `u64` (`2*MAX = u64::MAX - 1`), so the
    /// old `.sum()` panicked here in debug and wrapped to `0` in release —
    /// selecting the staged tier with no RAM charge.
    #[test]
    fn an_overflowing_staged_payload_saturates() {
        let chunks = vec![
            chunk("a", i64::MAX),
            chunk("b", i64::MAX),
            chunk("c", i64::MAX),
        ];
        let sources = vec![Some(0), Some(0), Some(0)];
        let ok = vec![true, true, true];
        let bad = vec![0, 1, 2];
        assert_eq!(staged_payload(&chunks, &sources, &ok, &bad), u64::MAX);
    }

    /// The exact boundary: `2 * i64::MAX + 1 == u64::MAX`, and one more byte
    /// saturates rather than wrapping or panicking.
    #[test]
    fn the_staged_payload_boundary_saturates() {
        let mut chunks = vec![chunk("a", i64::MAX), chunk("b", i64::MAX)];
        let mut sources = vec![Some(0), Some(0)];
        let mut ok = vec![true, true];

        chunks.push(chunk("c", 1));
        sources.push(Some(0));
        ok.push(true);
        let bad = vec![0, 1, 2];
        assert_eq!(
            staged_payload(&chunks, &sources, &ok, &bad),
            u64::MAX,
            "the sum reaches the u64 ceiling exactly"
        );

        chunks.push(chunk("d", 1));
        sources.push(Some(0));
        ok.push(true);
        let bad = vec![0, 1, 2, 3];
        assert_eq!(
            staged_payload(&chunks, &sources, &ok, &bad),
            u64::MAX,
            "anything past the ceiling saturates"
        );
    }

    /// A staged source that cannot be read whole — the file ends inside the
    /// source range, or the declared size cannot be reserved — falls back to
    /// a download and is counted, like the temp reuse path's read failures.
    /// It must not abort the file: the download is the repair the streaming
    /// path would have made anyway. A hash mismatch stays the expected
    /// outcome: unstaged, but not counted.
    #[test]
    fn an_unreadable_staged_source_falls_back_to_download() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "staged_short");
        let path = dir.join("f.dat");
        std::fs::write(&path, b"1234").unwrap();
        let file_for = |size: i64| PlannedFile {
            rel: "f.dat".into(),
            size,
            md5: "m".into(),
            url_prefix: Arc::from(""),
            chunks: vec![chunk_at("c0", "whatever", 0, size)],
        };

        // Short read: 8 declared bytes, 4 on disk.
        let file = file_for(8);
        let mut handle = std::fs::File::open(&path).unwrap();
        crate::repair::diagnostics::take();
        let captured = stage_sources(
            &file,
            &[Some(0)],
            &[true],
            &[0],
            Tier::Staged,
            8,
            &mut handle,
        )
        .expect("a short staged read falls back instead of failing the file");
        assert!(
            captured[0].is_none(),
            "the unreadable source is left unstaged so the patch downloads it"
        );
        assert_eq!(
            crate::repair::diagnostics::take().reuse_io_fallbacks,
            1,
            "the staged read failure is counted like a reuse read failure"
        );

        // Unreservable size: the declared length cannot be allocated.
        let file = file_for(i64::MAX);
        crate::repair::diagnostics::take();
        let captured = stage_sources(
            &file,
            &[Some(0)],
            &[true],
            &[0],
            Tier::Staged,
            i64::MAX as u64,
            &mut handle,
        )
        .expect("an unreservable staged source falls back instead of failing the file");
        assert!(captured[0].is_none());
        assert_eq!(crate::repair::diagnostics::take().reuse_io_fallbacks, 1);

        // Hash mismatch: read whole, wrong bytes — unstaged, not counted.
        let file = file_for(4);
        crate::repair::diagnostics::take();
        let captured = stage_sources(
            &file,
            &[Some(0)],
            &[true],
            &[0],
            Tier::Staged,
            4,
            &mut handle,
        )
        .expect("a mismatching staged source is unstaged, not an error");
        assert!(captured[0].is_none());
        assert_eq!(
            crate::repair::diagnostics::take().reuse_io_fallbacks,
            0,
            "a hash mismatch is the expected outcome, not a read failure"
        );
    }

    /// An ordered source the scan found intact but that cannot be read whole
    /// at write time — the file was cut short after the scan, here a source
    /// starting past the end of the file — falls back to a download and is
    /// counted, exactly like a staged source that cannot be read. It must
    /// not abort the attempt. A refused write charge is not a source
    /// failure: it still propagates, and is not counted.
    #[test]
    fn an_unreadable_ordered_source_falls_back_and_a_write_refusal_does_not() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "ordered_short");
        let path = dir.join("f.dat");
        std::fs::write(&path, b"12345678").unwrap();
        let mut ctx = test_ctx(None);
        let mut writes = FileWrites::default();
        let mut scratch = Vec::new();

        // Unreadable: the source starts past the end of the file, so the
        // first piece read fails before anything is charged or landed.
        let mut handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let c = chunk_at("c0", "whatever", 0, 8);
        crate::repair::diagnostics::take();
        let outcome =
            copy_ordered_source(&ctx, &mut writes, &mut handle, &mut scratch, 8, &c, "f.dat")
                .expect("an unreadable ordered source falls back instead of failing the file");
        assert!(
            matches!(outcome, OrderedCopy::SourceUnreadable),
            "the unreadable source is left for the patch to download"
        );
        assert_eq!(
            crate::repair::diagnostics::take().reuse_io_fallbacks,
            1,
            "the ordered read failure is counted like a staged read failure"
        );
        assert_eq!(
            writes.settled, 0,
            "the failed first read charged and settled nothing"
        );

        // Readable: the copy lands and settles exactly its own bytes.
        let c = chunk_at("c1", "whatever", 4, 4);
        crate::repair::diagnostics::take();
        let outcome =
            copy_ordered_source(&ctx, &mut writes, &mut handle, &mut scratch, 0, &c, "f.dat")
                .expect("a readable ordered source copies");
        assert!(matches!(outcome, OrderedCopy::Copied));
        assert_eq!(crate::repair::diagnostics::take().reuse_io_fallbacks, 0);
        assert_eq!(writes.settled, 4);
        drop(handle);
        assert_eq!(&std::fs::read(&path).unwrap()[4..8], b"1234");

        // A refused write charge propagates as the error it always was, and
        // is not counted as a source fallback.
        let mut handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        Arc::get_mut(&mut ctx.summary)
            .expect("the test context owns its summary")
            .set_write_limit(Some(0));
        crate::repair::diagnostics::take();
        let err = copy_ordered_source(&ctx, &mut writes, &mut handle, &mut scratch, 0, &c, "f.dat")
            .expect_err("a refused write charge must not fall back to a download");
        assert!(
            format!("{err:#}").contains("write-bytes ceiling reached"),
            "{err:#}"
        );
        assert_eq!(crate::repair::diagnostics::take().reuse_io_fallbacks, 0);
    }

    /// A chunk without a salvage source is downloaded, so it is not staged and
    /// must not be in the charge.
    #[test]
    fn the_staged_payload_counts_only_salvageable_chunks() {
        let chunks = vec![chunk("a", 10), chunk("b", 20), chunk("c", 40)];
        let sources = vec![Some(0), None, Some(0)];
        let ok = vec![true, true, false];
        let bad = vec![0, 1, 2];
        assert_eq!(staged_payload(&chunks, &sources, &ok, &bad), 10);
    }

    /// The tier decision, as a table: a pure function of the payload and the
    /// per-job cap, and "stage nothing" is a mode (`Some(0)`), not a shortage.
    #[test]
    fn the_tier_decision_table_is_pinned() {
        // No cap: always staged, even with nothing to stage.
        assert_eq!(decide_tier(0, None), Tier::Staged);
        assert_eq!(decide_tier(10, None), Tier::Staged);
        // `--max-job-mem-budget-bytes 0` is a mode: banded at budget 0 even
        // when there is nothing to stage, and regardless of the payload.
        assert_eq!(decide_tier(0, Some(0)), Tier::Banded);
        assert_eq!(decide_tier(10, Some(0)), Tier::Banded);
        // Exactly at the cap stages; one byte over bands within the cap.
        assert_eq!(decide_tier(10, Some(10)), Tier::Staged);
        assert_eq!(decide_tier(11, Some(10)), Tier::Banded);
        // One byte under the cap stages too.
        assert_eq!(decide_tier(9, Some(10)), Tier::Staged);
        // A zero payload stages under any nonzero cap: nothing to charge.
        assert_eq!(decide_tier(0, Some(10)), Tier::Staged);
    }

    /// The bad-chunk plan, as a table: the list is the chunks that are not
    /// correct where they belong, the kept count is the complement, and the
    /// per-range source verdicts are folded back onto chunks (chunk 1 has no
    /// source range, so it can never be reused).
    #[test]
    fn the_bad_chunk_plan_is_the_wrong_chunks_with_the_kept_count() {
        let chunks = vec![chunk("a", 10), chunk("b", 20), chunk("c", 30)];
        let file = PlannedFile {
            rel: "f.dat".into(),
            size: 60,
            md5: "m".into(),
            url_prefix: Arc::from(""),
            chunks,
        };
        let mut stats = ChunkStats {
            chunks_total: 3,
            ..Default::default()
        };
        let mut scan = util::Scan {
            file_md5: Md5::EMPTY,
            file_len: 60,
            dest_ok: vec![true, false, true],
            source_ok: vec![true, false],
        };
        let bad = plan_bad_chunks(&file, &mut scan, &[0, 2], &mut stats);
        assert_eq!(bad, vec![1], "only the wrong chunk is patched");
        assert_eq!(stats.chunks_kept, 2, "the correct chunks are kept");
        assert_eq!(
            scan.source_ok,
            vec![true, false, false],
            "range 0 belongs to chunk 0; chunk 2's range was not intact and \
             chunk 1 has no range"
        );
    }

    /// The in-place scan must not invent a source at offset 0 for a chunk
    /// that has none. The same content sits at the head of the file under a
    /// different layout, so a coerced source range would verify there and the
    /// writer would believe it can copy the chunk instead of downloading it.
    #[test]
    fn an_inplace_scan_never_checks_a_source_less_chunk_at_offset_zero() {
        let x = vec![0x58u8; 10];
        let y = vec![0x59u8; 10];
        let md5_x = util::md5::md5_digest(&x).to_hex();
        let mut bytes = x.clone();
        bytes.extend_from_slice(&y);
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "no_source_offset");
        std::fs::write(dir.join("a.dat"), &bytes).unwrap();
        let chunks = vec![chunk_at("c0", &md5_x, 10, 10)];

        let (dest, source, owner) = scan_ranges(&chunks, &[None]);
        assert!(
            source.is_empty(),
            "a chunk with no source contributes no source range"
        );
        assert!(owner.is_empty());
        let scan = util::scan_file(&dir.join("a.dat"), &dest, &source).unwrap();
        assert_eq!(
            scan.dest_ok,
            vec![false],
            "the destination is the other copy"
        );
        assert_eq!(
            source_ok_by_chunk(chunks.len(), &owner, &scan.source_ok),
            vec![false],
            "the in-place path must not invent an intact source"
        );
    }

    /// `--repair-mode discard` replaces a real scan with `Scan::absent`
    /// over the range lists `scan_ranges` built, so its `source_ok` is per
    /// **range**, not per chunk. The remap has to land each verdict on the
    /// chunk that owns the range, and a source-less chunk stays false.
    #[test]
    fn the_discard_scan_remaps_its_absent_source_verdicts_by_chunk() {
        let chunks = vec![
            chunk_at("c0", "md5-c0", 0, 10),
            chunk_at("c1", "md5-c1", 10, 20),
        ];
        let (dest, source, owner) = scan_ranges(&chunks, &[None, Some(30)]);
        assert_eq!(owner, vec![1], "only the second chunk has a source range");
        let scan = util::Scan::absent(dest.len(), source.len());
        assert_eq!(
            scan.source_ok.len(),
            1,
            "absent is per range, not per chunk"
        );
        assert_eq!(
            source_ok_by_chunk(chunks.len(), &owner, &scan.source_ok),
            vec![false, false],
            "the deleted target has no intact source, and chunk 0 has none anyway"
        );

        // The same remap must carry a verdict to the chunk that owns it, so a
        // later per-chunk leak cannot pass by simply keeping everything false.
        assert_eq!(
            source_ok_by_chunk(chunks.len(), &owner, &[true]),
            vec![false, true]
        );
    }

    /// The coarse tick containing `t`, used to model a store that truncates
    /// modification times to 2 s.
    ///
    /// The tick stays on the Unix epoch's 2 s grid, where a real coarse store
    /// truncates, but it is found by subtracting the offset into the tick
    /// rather than by rebuilding a time from epoch seconds. A clock on either
    /// side of the epoch therefore gets the tick at or before it, and a
    /// subtraction the platform cannot represent leaves `t` unchanged instead
    /// of panicking.
    fn coarse_tick_of(t: SystemTime) -> SystemTime {
        let tick = COARSE_MTIME_TICK.as_nanos();
        let since_epoch = match t.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(since) => since.as_nanos() as i128,
            Err(before) => -(before.duration().as_nanos() as i128),
        };
        // The non-negative remainder is the distance back to the tick, whether
        // the stamp is before or after the epoch.
        let into_tick = since_epoch.rem_euclid(tick as i128) as u64;
        t.checked_sub(Duration::from_nanos(into_tick)).unwrap_or(t)
    }

    /// The coarse tick is the epoch-aligned 2 s boundary at or before the
    /// stamp, on either side of the epoch, and truncating it again is a no-op.
    #[test]
    fn coarse_tick_is_at_or_before_the_stamp_on_either_side_of_the_epoch() {
        let cases = [
            SystemTime::UNIX_EPOCH + Duration::from_millis(1500),
            SystemTime::UNIX_EPOCH + Duration::from_secs(10),
            SystemTime::UNIX_EPOCH - Duration::from_millis(1500),
            SystemTime::UNIX_EPOCH - Duration::from_secs(10),
        ];
        for t in cases {
            let tick = coarse_tick_of(t);
            let into_tick = t
                .duration_since(tick)
                .expect("the tick is at or before the stamp");
            assert!(
                into_tick < COARSE_MTIME_TICK,
                "the tick starts less than one tick before {t:?}"
            );
            assert_eq!(
                coarse_tick_of(tick),
                tick,
                "a tick is stable under truncation"
            );
        }
        assert_eq!(
            coarse_tick_of(SystemTime::UNIX_EPOCH + Duration::from_millis(1500)),
            SystemTime::UNIX_EPOCH
        );
        assert_eq!(
            coarse_tick_of(SystemTime::UNIX_EPOCH - Duration::from_millis(1500)),
            SystemTime::UNIX_EPOCH - COARSE_MTIME_TICK
        );
        for boundary in [
            SystemTime::UNIX_EPOCH + COARSE_MTIME_TICK * 4,
            SystemTime::UNIX_EPOCH - COARSE_MTIME_TICK * 4,
        ] {
            assert_eq!(
                coarse_tick_of(boundary),
                boundary,
                "a boundary is its own tick"
            );
        }
    }

    /// A stamp a given age before the current clock, or `None` after
    /// reporting the skip when this host cannot represent that age.
    ///
    /// The fixture asserts the age the test needs instead of silently running
    /// with a younger stamp: on a host that cannot represent it, the caller
    /// returns without having exercised the age rule, using the clock-skip
    /// reason the shared helper prints.
    fn ago(age: Duration) -> Option<SystemTime> {
        let stamp = stamp_ago(age);
        if stamp.is_none() {
            crate::clock_support::skip_pre_epoch("the fixture's age, a day before the clock");
        }
        stamp
    }

    /// The natural coarse-timestamp window: the recorded mtime must share a
    /// tick with the scan, and a same-length rewrite right after the scan can
    /// then present the same recorded mtime. When the plan scan found the file
    /// **intact**, the digest is the skip check, so accepting that verdict
    /// would report the rewritten file skipped and leave it unrepaired. The
    /// age guard refuses a verdict recorded that recently and re-reads instead.
    #[test]
    fn a_same_tick_rewrite_of_an_intact_file_is_rescanned() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "same_tick_intact");
        let path = dir.join("f.dat");
        let good: Vec<u8> = (0..8u8).map(|b| b'a' + b).collect();
        let md5_0 = util::md5::md5_digest(&good[..4]).to_hex();
        let md5_1 = util::md5::md5_digest(&good[4..]).to_hex();

        // The scan starts inside the tick that holds the file's mtime.
        let scanned_at = SystemTime::now();
        let recorded = coarse_tick_of(scanned_at);
        std::fs::write(&path, &good).unwrap();
        girpr_tempdir::test_support::set_mtime(&path, recorded);
        let recorded = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(
            scanned_at.duration_since(recorded).unwrap() <= COARSE_MTIME_TICK,
            "the setup must put the scan in the recorded tick"
        );

        let file = PlannedFile {
            rel: "f.dat".into(),
            size: good.len() as i64,
            md5: util::md5::md5_digest(&good).to_hex(),
            url_prefix: Arc::from(""),
            chunks: vec![chunk_at("c0", &md5_0, 0, 4), chunk_at("c1", &md5_1, 4, 4)],
        };
        let verdict = Verdict {
            file_md5: util::md5::md5_digest(&good),
            dest_ok: vec![true, true],
            source_ok: vec![true, true],
            file_len: good.len() as u64,
            modified: Some(recorded),
        };
        let plan = RepairPlan::from_files("", vec![file.clone()]);
        let report = ScanReport::for_test_at(&plan, vec![Some(verdict)], scanned_at);
        let mut ctx = test_ctx_with_plan(plan, Some(Arc::new(report)));
        ctx.dry_run = false;

        // Same length, and the coarse store truncates the rewrite back onto
        // the recorded tick.
        let mut changed = good.clone();
        changed[1] ^= 0xff;
        std::fs::write(&path, &changed).unwrap();
        girpr_tempdir::test_support::set_mtime(&path, recorded);

        let sources = [None, None];
        let (dest, src, owner) = scan_ranges(&file.chunks, &sources);
        let OpenScan::Ready { scan, .. } =
            open_and_scan(&ctx, FileId::new(0), &file, &path, &dest, &src, &owner).unwrap()
        else {
            panic!("a same-tick rewrite of an intact file must not be reported skipped");
        };
        assert!(
            !scan.file_md5.matches_hex(&file.md5),
            "the writer must have taken a fresh scan and seen the rewrite"
        );
        assert_ne!(std::fs::read(&path).unwrap(), good);
    }

    /// Even when a store preserves the recorded mtime across a write (the
    /// residual limit on [`reusable_verdict`]), a stale verdict that found the
    /// file **damaged** cannot make the writer skip: its digest is not the
    /// manifest's, so the patch runs and the whole-file digest stays the gate.
    /// It fails, and the extra range scan names the chunks to redo.
    #[test]
    fn a_stale_damaged_verdict_never_makes_the_writer_skip() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "stale_damaged");
        let path = dir.join("f.dat");
        let good: Vec<u8> = (0..8u8).map(|b| b'a' + b).collect();
        let md5_0 = util::md5::md5_digest(&good[..4]).to_hex();
        let md5_1 = util::md5::md5_digest(&good[4..]).to_hex();

        // What the plan scan saw: chunk 1 already wrong, and the file's mtime.
        let mut damaged = good.clone();
        damaged[5] ^= 0xff;
        std::fs::write(&path, &damaged).unwrap();
        let Some(stamp) = ago(Duration::from_secs(24 * 60 * 60)) else {
            return;
        };
        girpr_tempdir::test_support::set_mtime(&path, stamp);
        let recorded = std::fs::metadata(&path).unwrap().modified().unwrap();
        let scanned_at = SystemTime::now();
        assert!(
            mtime_predates_scan(recorded, Some(scanned_at)),
            "this store is the one that keeps an old mtime across a write"
        );

        let file = PlannedFile {
            rel: "f.dat".into(),
            size: good.len() as i64,
            md5: util::md5::md5_digest(&good).to_hex(),
            url_prefix: Arc::from(""),
            chunks: vec![chunk_at("c0", &md5_0, 0, 4), chunk_at("c1", &md5_1, 4, 4)],
        };
        let verdict = Verdict {
            file_md5: util::md5::md5_digest(&damaged),
            dest_ok: vec![true, false],
            source_ok: vec![true, true],
            file_len: good.len() as u64,
            modified: Some(recorded),
        };
        let plan = RepairPlan::from_files("", vec![file.clone()]);
        let report = ScanReport::for_test_at(&plan, vec![Some(verdict)], scanned_at);
        let mut ctx = test_ctx_with_plan(plan, Some(Arc::new(report)));
        ctx.dry_run = false;

        // Both chunks change, the length stays the same, and the mtime is
        // restored the way this store preserves it.
        let mut changed = good.clone();
        changed[1] ^= 0xff;
        changed[5] ^= 0xff;
        std::fs::write(&path, &changed).unwrap();
        girpr_tempdir::test_support::set_mtime(&path, recorded);

        let sources = [None, None];
        let (dest, src, owner) = scan_ranges(&file.chunks, &sources);
        let OpenScan::Ready { mut handle, scan } =
            open_and_scan(&ctx, FileId::new(0), &file, &path, &dest, &src, &owner).unwrap()
        else {
            panic!("a stale damaged verdict must not make the writer skip");
        };
        assert!(
            !scan.file_md5.matches_hex(&file.md5),
            "the guard reused a verdict whose digest is not the manifest's"
        );
        assert_ne!(std::fs::read(&path).unwrap(), good);

        let dest: Vec<util::ScanRange<'_>> = vec![(0, 4, &md5_0), (4, 4, &md5_1)];
        match verify_in_place(
            &dest,
            |ranges| util::scan_reader(&mut handle, ranges, &[]),
            2,
            &file.md5,
        )
        .unwrap()
        {
            Verified::Mismatch { still_bad, .. } => assert_eq!(
                still_bad,
                vec![0, 1],
                "the digest gate names both rewritten chunks for the redo"
            ),
            Verified::Matches(md5) => panic!("a rewritten file must not match, got {md5}"),
        }
    }

    /// A verdict that does not describe this file's chunk layout is not
    /// reusable, even when length and mtime still match: the per-chunk lists
    /// are positional, so a differently shaped verdict would be indexed with
    /// the wrong meaning. A verdict with no recorded mtime is not reusable
    /// either.
    #[test]
    fn the_guard_rejects_a_verdict_that_does_not_describe_the_file() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "guard_shape");
        let path = dir.join("a.dat");
        let bytes = b"abcdef";
        std::fs::write(&path, bytes).unwrap();
        let Some(stamp) = ago(Duration::from_secs(24 * 60 * 60)) else {
            return;
        };
        girpr_tempdir::test_support::set_mtime(&path, stamp);
        let recorded = std::fs::metadata(&path).unwrap().modified().unwrap();

        let file = PlannedFile {
            rel: "a.dat".into(),
            size: bytes.len() as i64,
            md5: util::md5::md5_digest(bytes).to_hex(),
            url_prefix: Arc::from(""),
            chunks: vec![chunk_at("c0", "m0", 0, bytes.len() as i64)],
        };
        let id = FileId::new(0);
        let handle = std::fs::File::open(&path).unwrap();

        let wrong_shape = Verdict {
            file_md5: Md5::parse_hex(&file.md5).unwrap(),
            dest_ok: vec![true, true],
            source_ok: vec![true, true],
            file_len: bytes.len() as u64,
            modified: Some(recorded),
        };
        let plan = RepairPlan::from_files("", vec![file.clone()]);
        let report = ScanReport::for_test(&plan, vec![Some(wrong_shape)]);
        let ctx = test_ctx_with_plan(plan, Some(Arc::new(report)));
        assert!(
            reusable_verdict(&ctx, id, &file, handle.metadata()).is_none(),
            "a verdict for another chunk layout is not this file's verdict"
        );

        let no_time = Verdict {
            file_md5: Md5::parse_hex(&file.md5).unwrap(),
            dest_ok: vec![true],
            source_ok: vec![true],
            file_len: bytes.len() as u64,
            modified: None,
        };
        let plan = RepairPlan::from_files("", vec![file.clone()]);
        let report = ScanReport::for_test(&plan, vec![Some(no_time)]);
        let ctx = test_ctx_with_plan(plan, Some(Arc::new(report)));
        assert!(
            reusable_verdict(&ctx, id, &file, handle.metadata()).is_none(),
            "without a recorded mtime the guard cannot prove the file unchanged"
        );
    }

    pub(super) fn test_ctx(scan: Option<Arc<ScanReport>>) -> FileCtx {
        test_ctx_with_plan(RepairPlan::from_files("", Vec::new()), scan)
    }

    fn test_ctx_with_plan(plan: RepairPlan, scan: Option<Arc<ScanReport>>) -> FileCtx {
        FileCtx {
            game_dir: std::path::PathBuf::new(),
            root: None,
            http: reqwest::Client::new(),
            decoders: Arc::new(girpr_fetch::sophon::DecodePool::new()),
            plan: Arc::new(plan),
            local_map: Arc::new(LocalChunkMap::new()),
            staging: None,
            patch_candidates: Arc::new(std::collections::HashMap::new()),
            patch_slices: Arc::new(std::collections::HashMap::new()),
            disk: None,
            scan,
            summary: Arc::new(Summary::new()),
            job_mem_budget: None,
            recorder: None,
            dry_run: true,
            repair_mode: RepairMode::Inplace,
            chunk_window: crate::repair::file::CHUNK_FETCH_WINDOW,
            backoff: BackoffPolicy::none(),
        }
    }

    /// The plan scan is reusable only when the open file is still the one the
    /// scan saw: the same length and an exactly equal modification time. Any
    /// uncertainty falls back to a fresh read.
    #[test]
    fn the_guard_reuses_only_an_unchanged_plan_scan() {
        use std::time::{Duration, SystemTime};

        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "reuse_guard");
        let path = dir.join("a.dat");
        let bytes = b"abcdef";
        std::fs::write(&path, bytes).unwrap();
        let Some(stamp) = ago(Duration::from_secs(24 * 60 * 60)) else {
            return;
        };
        girpr_tempdir::test_support::set_mtime(&path, stamp);
        let recorded = std::fs::metadata(&path).unwrap().modified().unwrap();

        let file = PlannedFile {
            rel: "a.dat".into(),
            size: bytes.len() as i64,
            md5: util::md5::md5_digest(bytes).to_hex(),
            url_prefix: Arc::from(""),
            chunks: Vec::new(),
        };
        let verdict = Verdict {
            file_md5: Md5::parse_hex(&file.md5).unwrap(),
            dest_ok: Vec::new(),
            source_ok: Vec::new(),
            file_len: bytes.len() as u64,
            modified: Some(recorded),
        };
        let plan = RepairPlan::from_files("", vec![file.clone()]);
        let report = ScanReport::for_test_at(&plan, vec![Some(verdict)], SystemTime::now());
        let ctx = test_ctx_with_plan(plan, Some(Arc::new(report)));
        let id = FileId::new(0);

        let handle = std::fs::File::open(&path).unwrap();
        assert!(
            reusable_verdict(&ctx, id, &file, handle.metadata()).is_some(),
            "an old mtime with the same length is the one reusable shape"
        );

        // A changed modification time, with the length held fixed.
        girpr_tempdir::test_support::set_mtime(&path, recorded + Duration::from_secs(1));
        let handle = std::fs::File::open(&path).unwrap();
        assert!(
            reusable_verdict(&ctx, id, &file, handle.metadata()).is_none(),
            "a different mtime means a different snapshot"
        );

        // A changed length, with the recorded mtime restored.
        std::fs::write(&path, b"abcdefg").unwrap();
        girpr_tempdir::test_support::set_mtime(&path, recorded);
        let handle = std::fs::File::open(&path).unwrap();
        assert!(
            reusable_verdict(&ctx, id, &file, handle.metadata()).is_none(),
            "a different length is never reused"
        );

        // The same file again, but the report has no verdict for it.
        std::fs::write(&path, bytes).unwrap();
        girpr_tempdir::test_support::set_mtime(&path, recorded);
        let handle = std::fs::File::open(&path).unwrap();
        let no_verdict = test_ctx(Some(Arc::new(ScanReport::default())));
        assert!(
            reusable_verdict(&no_verdict, id, &file, handle.metadata()).is_none(),
            "a missing verdict is not reusable"
        );

        // And without a scan there is nothing to reuse.
        let no_scan = test_ctx(None);
        assert!(reusable_verdict(&no_scan, id, &file, handle.metadata()).is_none());
    }

    /// The age rule, as a table: only a recorded mtime more than one coarse
    /// tick before the scan is trusted. A missing scan time, a future mtime,
    /// and the exact boundary all mean "read it again".
    #[test]
    fn the_reuse_age_rule_requires_more_than_one_coarse_tick() {
        let Some(recorded) = ago(Duration::from_secs(24 * 60 * 60)) else {
            return;
        };
        assert!(
            !mtime_predates_scan(recorded, None),
            "a report with no scan time cannot prove the window is closed"
        );
        assert!(!mtime_predates_scan(recorded, Some(recorded)));
        assert!(
            !mtime_predates_scan(recorded, Some(recorded + COARSE_MTIME_TICK)),
            "the boundary itself is still within the coarse tick"
        );
        assert!(mtime_predates_scan(
            recorded,
            Some(recorded + COARSE_MTIME_TICK + Duration::from_millis(1))
        ));
        assert!(mtime_predates_scan(
            recorded,
            Some(recorded + COARSE_MTIME_TICK * 2)
        ));
        assert!(
            !mtime_predates_scan(recorded + COARSE_MTIME_TICK, Some(recorded)),
            "a recorded mtime after the scan is uncertain, not reusable"
        );
    }

    /// An overflowing candidate end is unrepresentable, so it cannot be
    /// inside the target: the eager trim is deferred and the source survives.
    /// The non-overflow boundaries keep their old answers.
    #[test]
    fn an_overflowing_trim_candidate_is_not_free() {
        let small = chunk("c0", 10);
        let chunks = vec![small.clone()];
        let file = PlannedFile {
            rel: "f.dat".into(),
            size: 10,
            md5: "m".into(),
            url_prefix: Arc::from(""),
            chunks: chunks.clone(),
        };
        assert!(
            trim_is_free(&file, &chunks, &[Some(0)]),
            "the end is exactly the target's"
        );
        assert!(
            !trim_is_free(&file, &chunks, &[Some(1)]),
            "one past the target is not free"
        );
        assert!(
            trim_is_free(&file, &chunks, &[None]),
            "no candidate loses nothing"
        );

        let huge = vec![chunk("c0", i64::MAX)];
        let huge_file = PlannedFile {
            rel: "f.dat".into(),
            size: 10,
            ..file
        };
        assert!(
            !trim_is_free(&huge_file, &huge, &[Some(u64::MAX)]),
            "a source that overflows r + s is outside the target, never inside"
        );
    }
}
