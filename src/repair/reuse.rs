//! The salvage order: which reuse source survives, and in which direction.
//!
//! A chunk's reuse source `R_i = [r_i, r_i+s_i)` and its destination
//! `W_i = [o_i, o_i+s_i)` are both inside the *same* file. The writer may only
//! copy from a source that has not already been overwritten, so the question
//! is which sources a given write order destroys.
//!
//! The caller lists the chunks that will be written, in plan order. The
//! ascending direction writes them in that order, the descending one in
//! reverse, so before chunk `i` is written the bytes already overwritten are
//! exactly the destinations of the chunks before it in that sequence — the
//! **union of the earlier writes**. `R_i` survives only if it lies inside
//! the file and meets none of those destinations. Its own destination does
//! not count against it: its copy reads each piece before writing that
//! piece, so a source overlapping its own destination is read intact.
//!
//! Alongside the union check the rule keeps the directional shorthand:
//! ascending `r_i ≥ o_i`, descending `r_i ≤ o_i`. That shorthand is exact
//! only for a layout whose earlier writes form the whole prefix `[0, o_i)`
//! (ascending) or the whole suffix after `W_i` (descending) — a disjoint
//! layout that tiles. `r_i == o_i` counts for both (the chunk is already
//! correct where it belongs). A source that reaches past the end of the
//! file counts for neither: those bytes are not there to be copied.
//!
//! The two directions are not symmetric. A uniform upward shift of the
//! content is the descending case, a downward shift is the ascending one, and
//! a file whose chunking re-flowed has sources in both directions and keeps
//! the larger half.
//!
//! # What the rule assumes, and what it survives
//!
//! Plan-time validation bounds each destination inside the declared file
//! size and warns when a layout does not tile; it does not make the
//! destinations disjoint. A hole is zero-filled and a partial overlap is
//! settled by the later chunk winning the shared bytes, judged by the
//! whole-file digest, so the earlier writes need not be a prefix or a
//! suffix: a long earlier chunk can reach past a later chunk's offset
//! (written ascending, A[0,100) stands before C[60,70) and has overwritten
//! a C source at 90, although 90 ≥ 60). The directional shorthand alone
//! would call that source live, so the union check is load-bearing exactly
//! where destinations overlap.
//!
//! The conjunction stays **conservative**: when the layout has a hole, or
//! a chunk that was already correct is not in the list at all, the region
//! actually written is a subset of the prefix or suffix the shorthand
//! pictures, so a source the shorthand rejects may really have survived.
//! Never wrong, occasionally pessimistic. The rule does not need to know
//! which other chunks will not be written: an untouched region destroys
//! fewer sources, not more.
//!
//! # Why the source is read before it is overwritten
//!
//! A write can only destroy a source that has **not** been read yet. A chunk
//! reads its source as part of its own copy, so writes after its turn —
//! wherever they land, even on top of the source — cannot hurt it. That is
//! why the rule only has to look at the region written *before* the chunk.
//!
//! # The deferred optimum
//!
//! A full interval-graph optimum - a topological order over "chunk `j`'s
//! write clobbers chunk `i`'s source", breaking cycles by downloading - is
//! possible and is not implemented. The order is produced by
//! this one pure function precisely so that it can be swapped without
//! touching the writer. The banded planner ([`banded_plan`]) is the current
//! swap point for the bounded tier: it reuses the same direction and
//! written-union machinery, and a future topological planner would replace
//! it there without touching the writer.

use std::collections::BTreeMap;

use girpr_chunk_cost::nonneg;
use girpr_chunk_layout::fits;

use crate::sophon::{FileReuse, SophonChunk};

/// The reuse source of each chunk, in the same order as the chunks: the
/// offset in the same file the chunk's bytes could be copied from, or `None`
/// when there is no candidate.
pub type Sources = Vec<Option<u64>>;

/// The order the writer must use, and which sources survive it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    /// `true` = write the chunks from the lowest offset up; `false` = from
    /// the highest down.
    pub ascending: bool,
    /// Per chunk, in the order given: does this chunk's reuse source survive
    /// the order? A `false` means the chunk has to be downloaded.
    pub live: Vec<bool>,
}

impl Order {
    /// How many chunks this order keeps.
    #[cfg(test)]
    pub fn live_count(&self) -> usize {
        self.live.iter().filter(|b| **b).count()
    }
}

/// The order that preserves the most reuse, and which sources survive it.
///
/// `chunks` and `sources` are parallel: `sources[i]` is where chunk `i`'s
/// bytes live. `usable_len` is the length of the file being read from — a
/// source that reaches past it is not there to be copied.
///
/// A tie goes to **ascending**: both directions are valid then, and the
/// ascending one writes forward, which is the friendlier pattern for a
/// spinning disk.
#[cfg(test)]
pub fn salvage_order(chunks: &[SophonChunk], sources: &[Option<u64>], usable_len: u64) -> Order {
    order_from(chunks.iter(), sources, usable_len)
}

/// `salvage_order` over borrowed chunks.
///
/// Callers that already hold a selection of chunks (the scan's bad chunks, or
/// the in-place path's indices into `file.chunks`) can order them without
/// cloning them first. `sources[i]` is where `chunks[i]`'s bytes live. The
/// listed chunks are the ones that will be written, in plan order: ascending
/// writes them in that order and descending reverses it, exactly as the
/// in-place patch loop does with its bad chunks.
pub fn salvage_order_refs(
    chunks: &[&SophonChunk],
    sources: &[Option<u64>],
    usable_len: u64,
) -> Order {
    order_from(chunks.iter().copied(), sources, usable_len)
}

/// Both directions through the one sweep in [`survives`], so the count that
/// picks the direction and the vector that reports it cannot disagree about
/// which sources are live.
fn order_from<'a>(
    chunks: impl Iterator<Item = &'a SophonChunk> + Clone,
    sources: &[Option<u64>],
    usable_len: u64,
) -> Order {
    let chunks: Vec<&SophonChunk> = chunks.collect();
    let ascending_live = survives(&chunks, sources, usable_len, true);
    let descending_live = survives(&chunks, sources, usable_len, false);
    let ascending = descending_live.iter().filter(|b| **b).count()
        <= ascending_live.iter().filter(|b| **b).count();
    Order {
        ascending,
        live: if ascending {
            ascending_live
        } else {
            descending_live
        },
    }
}

/// Which sources survive one direction, swept in write order.
///
/// A source survives when it is inside the file, meets the directional
/// shorthand, and meets **no destination written before it** in this
/// direction. The sweep carries those earlier destinations as merged
/// half-open intervals (`start -> end`, disjoint and sorted); a chunk's own
/// destination joins the set only after its source has been judged, because
/// its copy reads before it writes. Every listed chunk joins the set whether
/// its source turned out live or not — a chunk that is not salvaged is
/// downloaded, and a download writes its destination all the same, so it can
/// destroy a later source just as a copy can.
fn survives(
    chunks: &[&SophonChunk],
    sources: &[Option<u64>],
    usable_len: u64,
    ascending: bool,
) -> Vec<bool> {
    let mut live = vec![false; chunks.len()];
    let mut written: BTreeMap<u64, u64> = BTreeMap::new();
    let mut step = 0;
    while step < chunks.len() {
        let i = if ascending {
            step
        } else {
            chunks.len() - 1 - step
        };
        step += 1;
        let c = chunks[i];
        let o = nonneg(c.offset);
        let s = nonneg(c.uncompressed_size);
        if let Some(r) = sources.get(i).copied().flatten() {
            // The source must be inside the file being read from. The leaf
            // owns the bounds check so the same unsigned range rule is used
            // by the writer.
            //
            // The directional shorthand pictures the already-written region
            // as the whole prefix `[0, o)` (ascending) or the whole suffix
            // after this chunk (descending): the source has to start at or
            // after the destination, respectively at or before it.
            //
            // The union check is the part the shorthand cannot see when
            // destinations overlap: an earlier chunk may reach past `o`
            // (ascending), or a source reaching up may run into an earlier
            // chunk's range (descending), and only the written set says so.
            live[i] = fits(r, s, usable_len)
                && (if ascending { r >= o } else { r <= o })
                && !meets_written(&written, r, s);
        }
        insert_written(&mut written, o, o.saturating_add(s));
    }
    live
}

/// Does `[start, start+len)` meet any interval in the merged written set?
/// An empty source meets nothing, and intervals that only touch the source
/// at an endpoint do not meet it either: both are half-open.
fn meets_written(written: &BTreeMap<u64, u64>, start: u64, len: u64) -> bool {
    if len == 0 {
        return false;
    }
    let end = start.saturating_add(len);
    // The interval starting at or before the source: it meets the source
    // exactly when it reaches past the source's first byte.
    if let Some((&_st, &en)) = written.range(..=start).next_back()
        && en > start
    {
        return true;
    }
    // The next interval to the right: it meets the source exactly when it
    // starts inside it.
    written.range(start..end).next().is_some()
}

/// Add `[start, end)` to the merged written set, coalescing every interval
/// it overlaps or touches so the set stays disjoint and sorted.
fn insert_written(written: &mut BTreeMap<u64, u64>, start: u64, end: u64) {
    if start >= end {
        return;
    }
    let mut lo = start;
    let mut hi = end;
    if let Some((&st, &en)) = written.range(..=start).next_back()
        && en >= start
    {
        lo = st;
        hi = hi.max(en);
        written.remove(&st);
    }
    while let Some((&st, &en)) = written.range(lo..).next() {
        if st > hi {
            break;
        }
        hi = hi.max(en);
        written.remove(&st);
    }
    written.insert(lo, hi);
}

/// One bad chunk's fate in a [`BandedPlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BandedDisposition {
    /// Captured before any write, because an earlier band would overwrite
    /// its source.
    Precaptured,
    /// Captured at its band's start, before any write in that band.
    BandCaptured,
    /// Copied live at its write: its source meets no earlier scheduled write.
    LiveCopy,
    /// Its bytes come from the server.
    Download,
}

/// A pure plan for repairing the bad chunks within a RAM budget: bands in
/// write order, one disposition per input chunk, and the accounting the
/// executor charges against the budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BandedPlan {
    /// `true` = write the chunks from the lowest offset up; `false` = from
    /// the highest down.
    pub ascending: bool,
    /// Band boundaries: each band is the input positions of its chunks, in
    /// write order, and the bands themselves are in write order.
    pub bands: Vec<Vec<usize>>,
    /// Per chunk, in the order given: what happens to its bytes.
    pub dispositions: Vec<BandedDisposition>,
    /// The most bytes held at once (precaptured bytes not yet written plus
    /// one band's captures). Never exceeds the budget.
    pub planned_peak: u64,
    /// Per chunk, indexed by input chunk position (parallel to
    /// `dispositions`): the suffix floor the executor releases to after
    /// chunk `k` is fully written. Non-increasing in write order, and the
    /// last written chunk's floor is 0. The floor is
    /// `max(precap_remaining + bandcap_remaining, suffix_peak_after)`:
    /// precaptured bytes still awaiting their write and the current band's
    /// not-yet-written captures are simultaneously live (band captures are
    /// all taken at band start and precaptured bytes sit until written),
    /// so those two remainders add rather than max.
    pub release_floor_after: Vec<u64>,
    /// The uncompressed bytes expected to be supplied locally rather than
    /// downloaded.
    pub retained_bytes: u64,
}

/// Plan a bounded (banded) repair of the bad chunks within `budget` bytes.
///
/// `chunks` is the bad-chunk sublist in plan order, and `sources` /
/// `source_ok` are parallel to it: a chunk whose source the scan did not
/// verify, or whose source does not fit inside `usable_len`, is
/// download-only and charges nothing.
///
/// The direction is the one whose [`survives`] set is heaviest in live
/// **bytes** (ties go ascending); this is deliberately not the shipped
/// count pick in [`order_from`]. The write order is then split into
/// balanced bands - `k = ceil(chargeable / budget)` bands split evenly by
/// charge, where chargeable is the sourceful bytes not precaptured and
/// download-only chunks ride at zero charge - and a chunk whose source an
/// earlier band would overwrite needs precapture. Which chunks need
/// precapture depends on the bands and the bands depend on what is
/// precaptured (held precapture shrinks a band's capture budget), so the
/// partition/precapture pair is iterated to a fixed point, at most six
/// times. Precapture need over the budget is selected by wire density
/// (`compressed_size / uncompressed_size`, descending, input index as the
/// tiebreak) and the rest download. A chunk larger than the budget left to
/// its band rides in a singleton band and, if its source survives every
/// earlier scheduled write, is live-copied.
///
/// `budget == 0` short-circuits before any division: nothing is captured,
/// the live set of the bytes direction is live-copied, and everything else
/// downloads. If the fixed point has not converged in six iterations the
/// last partition stands with precapture trimmed to the budget, so the
/// planned peak never exceeds the budget.
pub fn banded_plan(
    chunks: &[&SophonChunk],
    sources: &[Option<u64>],
    source_ok: &[bool],
    usable_len: u64,
    budget: u64,
) -> BandedPlan {
    let n = chunks.len();
    let sizes: Vec<u64> = chunks.iter().map(|c| nonneg(c.uncompressed_size)).collect();
    let offsets: Vec<u64> = chunks.iter().map(|c| nonneg(c.offset)).collect();
    let compressed: Vec<u64> = chunks.iter().map(|c| nonneg(c.compressed_size)).collect();
    // Only a source the scan verified counts, exactly as the ordered tier
    // filters its sources before asking which of them survive.
    let effective: Vec<Option<u64>> = (0..n)
        .map(|i| {
            if source_ok.get(i).copied().unwrap_or(false) {
                sources.get(i).copied().flatten()
            } else {
                None
            }
        })
        .collect();

    let ascending_live = survives(chunks, &effective, usable_len, true);
    let descending_live = survives(chunks, &effective, usable_len, false);
    let ascending = live_bytes(&sizes, &descending_live) <= live_bytes(&sizes, &ascending_live);
    let write_order: Vec<usize> = if ascending {
        (0..n).collect()
    } else {
        (0..n).rev().collect()
    };

    if budget == 0 {
        let live = if ascending {
            &ascending_live
        } else {
            &descending_live
        };
        let mut retained_bytes = 0u64;
        let dispositions = live
            .iter()
            .enumerate()
            .map(|(i, &kept)| {
                if kept {
                    retained_bytes = retained_bytes.saturating_add(sizes[i]);
                    BandedDisposition::LiveCopy
                } else {
                    BandedDisposition::Download
                }
            })
            .collect();
        return BandedPlan {
            ascending,
            bands: if n == 0 {
                Vec::new()
            } else {
                vec![write_order]
            },
            dispositions,
            planned_peak: 0,
            release_floor_after: vec![0; n],
            retained_bytes,
        };
    }

    // A source past the end of the file can neither be captured nor copied.
    let eligible: Vec<Option<u64>> = effective
        .iter()
        .zip(&sizes)
        .map(|(&src, &sz)| src.filter(|&r| fits(r, sz, usable_len)))
        .collect();

    // The partition/precapture fixed point. Deterministic: band building is
    // a single walk in write order and precapture selection sorts by a
    // total order, so equal inputs always plan identically.
    let mut precaptured = vec![false; n];
    let mut bands: Vec<Vec<usize>> = Vec::new();
    let mut converged = false;
    for _ in 0..6 {
        bands = balanced_bands(&write_order, &eligible, &sizes, &precaptured, budget);
        let need = precapture_need(&bands, &eligible, &offsets, &sizes);
        let selected = select_precapture(&need, &sizes, &compressed, budget);
        if selected == precaptured {
            converged = true;
            break;
        }
        precaptured = selected;
    }
    if !converged {
        // Fall back to the last partition with precapture trimmed to the
        // budget. The disposition pass enforces the per-band capture budget
        // against whatever precapture is held, so the peak holds either way.
        let held: Vec<usize> = (0..n).filter(|&i| precaptured[i]).collect();
        precaptured = select_precapture(&held, &sizes, &compressed, budget);
    }

    let mut dispositions = vec![BandedDisposition::Download; n];
    let mut planned_peak = 0u64;
    let mut retained_bytes = 0u64;
    let mut written_before: BTreeMap<u64, u64> = BTreeMap::new();
    let mut remaining_precaptured: u64 = (0..n)
        .filter(|&i| precaptured[i])
        .fold(0u64, |acc, i| acc.saturating_add(sizes[i]));
    // Per-band hold-curve components, recorded in this same pass so the
    // release floors below derive from the one owner of `peak_b`.
    let mut peak_by_band: Vec<u64> = Vec::with_capacity(bands.len());
    let mut precap_by_band: Vec<u64> = Vec::with_capacity(bands.len());
    let mut bandcap_by_band: Vec<u64> = Vec::with_capacity(bands.len());
    for band in &bands {
        let held_at_band_start = remaining_precaptured;
        let capture_budget = budget.saturating_sub(held_at_band_start);
        let mut captured_used = 0u64;
        let mut precap_used = 0u64;
        let mut written_in_band: BTreeMap<u64, u64> = BTreeMap::new();
        for &i in band {
            let disposition = if precaptured[i] {
                BandedDisposition::Precaptured
            } else if let Some(r) = eligible[i] {
                let intact_at_band_start = !meets_written(&written_before, r, sizes[i]);
                if intact_at_band_start && captured_used.saturating_add(sizes[i]) <= capture_budget
                {
                    captured_used = captured_used.saturating_add(sizes[i]);
                    BandedDisposition::BandCaptured
                } else if intact_at_band_start && !meets_written(&written_in_band, r, sizes[i]) {
                    // The union check over every earlier scheduled write -
                    // earlier bands plus the earlier writes of this band -
                    // not just the directional shorthand: a source in a
                    // hole the shorthand pictures as overwritten can still
                    // be read intact at its turn.
                    BandedDisposition::LiveCopy
                } else {
                    BandedDisposition::Download
                }
            } else {
                BandedDisposition::Download
            };
            dispositions[i] = disposition;
            if disposition == BandedDisposition::Precaptured {
                precap_used = precap_used.saturating_add(sizes[i]);
            }
            if disposition != BandedDisposition::Download {
                retained_bytes = retained_bytes.saturating_add(sizes[i]);
            }
            insert_written(
                &mut written_in_band,
                offsets[i],
                offsets[i].saturating_add(sizes[i]),
            );
        }
        let peak_b = held_at_band_start.saturating_add(captured_used);
        planned_peak = planned_peak.max(peak_b);
        peak_by_band.push(peak_b);
        precap_by_band.push(precap_used);
        bandcap_by_band.push(captured_used);
        for &i in band {
            if precaptured[i] {
                remaining_precaptured = remaining_precaptured.saturating_sub(sizes[i]);
            }
        }
        for (&start, &end) in &written_in_band {
            insert_written(&mut written_before, start, end);
        }
    }

    // Release floors (ER-3): after chunk `k` in band `b` lands, the bytes
    // still physically live in this band's remainder are the precaptured
    // bytes in bands >= `b` not yet written plus this band's unwritten
    // captures - simultaneously live, so they add - and every later band's
    // peak is still to come, so the floor also covers
    // `suffix_peak_after(b)`.
    let mut suffix_peak_after = vec![0u64; bands.len()];
    let mut suffix_peak = 0u64;
    for b in (0..bands.len()).rev() {
        suffix_peak_after[b] = suffix_peak;
        suffix_peak = suffix_peak.max(peak_by_band[b]);
    }
    let mut precap_after_band = vec![0u64; bands.len()];
    let mut suffix_precap = 0u64;
    for b in (0..bands.len()).rev() {
        precap_after_band[b] = suffix_precap;
        suffix_precap = suffix_precap.saturating_add(precap_by_band[b]);
    }
    let mut release_floor_after = vec![0u64; n];
    for (b, band) in bands.iter().enumerate() {
        let mut bandcap_remaining = bandcap_by_band[b];
        let mut precap_in_band_remaining = precap_by_band[b];
        for &k in band {
            match dispositions[k] {
                BandedDisposition::Precaptured => {
                    precap_in_band_remaining = precap_in_band_remaining.saturating_sub(sizes[k]);
                }
                BandedDisposition::BandCaptured => {
                    bandcap_remaining = bandcap_remaining.saturating_sub(sizes[k]);
                }
                BandedDisposition::LiveCopy | BandedDisposition::Download => {}
            }
            let precap_remaining = precap_after_band[b].saturating_add(precap_in_band_remaining);
            let live_now = precap_remaining.saturating_add(bandcap_remaining);
            release_floor_after[k] = live_now.max(suffix_peak_after[b]);
        }
    }

    BandedPlan {
        ascending,
        bands,
        dispositions,
        planned_peak,
        release_floor_after,
        retained_bytes,
    }
}

/// The live uncompressed bytes of one direction's [`survives`] set.
fn live_bytes(sizes: &[u64], live: &[bool]) -> u64 {
    sizes
        .iter()
        .zip(live)
        .filter(|pair| *pair.1)
        .fold(0u64, |acc, (&sz, _)| acc.saturating_add(sz))
}

/// Split the write order into balanced bands for one precapture set.
///
/// The chargeable total split over `k = ceil(chargeable / budget)` bands
/// gives every band the same target charge; a band closes once its charge
/// reaches the target. Precaptured bytes are still held while their band is
/// captured, so a band's charge also closes before it would push the held
/// precapture plus the band's charge over the budget, and a chunk that
/// cannot fit in the budget its band can capture rides as a singleton.
fn balanced_bands(
    write_order: &[usize],
    eligible: &[Option<u64>],
    sizes: &[u64],
    precaptured: &[bool],
    budget: u64,
) -> Vec<Vec<usize>> {
    debug_assert!(budget > 0, "the zero budget is planned before partition");
    let charge = |i: usize| {
        if eligible[i].is_some() && !precaptured[i] && sizes[i] <= budget {
            sizes[i]
        } else {
            0
        }
    };
    let chargeable: u64 = write_order
        .iter()
        .fold(0u64, |acc, &i| acc.saturating_add(charge(i)));
    let bands_count = chargeable.div_ceil(budget);
    let target = if bands_count == 0 {
        budget
    } else {
        chargeable.div_ceil(bands_count)
    };
    let mut held: u64 = (0..sizes.len())
        .filter(|&i| precaptured[i])
        .fold(0u64, |acc, i| acc.saturating_add(sizes[i]));

    let mut bands: Vec<Vec<usize>> = Vec::new();
    let mut cur: Vec<usize> = Vec::new();
    let mut cur_charge = 0u64;
    for &i in write_order {
        let ch = charge(i);
        if !cur.is_empty() && ch > 0 && held.saturating_add(cur_charge).saturating_add(ch) > budget
        {
            close_band(
                &mut bands,
                &mut cur,
                &mut cur_charge,
                &mut held,
                sizes,
                precaptured,
            );
        }
        let oversized =
            eligible[i].is_some() && !precaptured[i] && sizes[i] > budget.saturating_sub(held);
        if oversized {
            if !cur.is_empty() {
                close_band(
                    &mut bands,
                    &mut cur,
                    &mut cur_charge,
                    &mut held,
                    sizes,
                    precaptured,
                );
            }
            bands.push(vec![i]);
            continue;
        }
        cur.push(i);
        cur_charge = cur_charge.saturating_add(ch);
        if ch > 0 && cur_charge >= target {
            close_band(
                &mut bands,
                &mut cur,
                &mut cur_charge,
                &mut held,
                sizes,
                precaptured,
            );
        }
    }
    if !cur.is_empty() {
        close_band(
            &mut bands,
            &mut cur,
            &mut cur_charge,
            &mut held,
            sizes,
            precaptured,
        );
    }
    bands
}

/// Close the band being built, releasing the precaptured bytes it held.
fn close_band(
    bands: &mut Vec<Vec<usize>>,
    cur: &mut Vec<usize>,
    cur_charge: &mut u64,
    held: &mut u64,
    sizes: &[u64],
    precaptured: &[bool],
) {
    if cur.is_empty() {
        *cur_charge = 0;
        return;
    }
    let released: u64 = cur
        .iter()
        .filter(|&&i| precaptured[i])
        .fold(0u64, |acc, &i| acc.saturating_add(sizes[i]));
    *held = held.saturating_sub(released);
    bands.push(std::mem::take(cur));
    *cur_charge = 0;
}

/// The chunks whose source a strictly earlier band already wrote.
///
/// The written set is the merged union of the earlier bands' destinations -
/// holes are excluded exactly as in [`survives`], because the listed chunks
/// are the only writes before the zero-fill.
fn precapture_need(
    bands: &[Vec<usize>],
    eligible: &[Option<u64>],
    offsets: &[u64],
    sizes: &[u64],
) -> Vec<usize> {
    let mut written: BTreeMap<u64, u64> = BTreeMap::new();
    let mut need = Vec::new();
    for band in bands {
        for &i in band {
            if let Some(r) = eligible[i]
                && meets_written(&written, r, sizes[i])
            {
                need.push(i);
            }
        }
        for &i in band {
            insert_written(
                &mut written,
                offsets[i],
                offsets[i].saturating_add(sizes[i]),
            );
        }
    }
    need
}

/// Keep the precapture candidates that fit the budget, densest wire saving
/// (`compressed_size / uncompressed_size`) first, input index breaking ties.
fn select_precapture(
    candidates: &[usize],
    sizes: &[u64],
    compressed: &[u64],
    budget: u64,
) -> Vec<bool> {
    let mut ranked: Vec<usize> = candidates.to_vec();
    ranked.sort_by(|&a, &b| {
        // Cross-multiply instead of dividing: the comparison stays exact
        // for every declared size and needs no float.
        let lhs = compressed[a] as u128 * sizes[b] as u128;
        let rhs = compressed[b] as u128 * sizes[a] as u128;
        rhs.cmp(&lhs).then_with(|| a.cmp(&b))
    });
    let mut selected = vec![false; sizes.len()];
    let mut used = 0u64;
    for i in ranked {
        if used.saturating_add(sizes[i]) <= budget {
            selected[i] = true;
            used = used.saturating_add(sizes[i]);
        }
    }
    selected
}

/// The reuse source of each chunk, taken from the local reuse map.
///
/// The map is `path -> FileReuse`, and the **first** entry matching a
/// chunk's `(md5, size)` is its source — the same choice the temp path's
/// reuse lookup makes, so the two cannot disagree about where a chunk's
/// bytes are.
///
/// A chunk with no matching entry has no source: it has to be downloaded.
pub fn sources_for(chunks: &[SophonChunk], reuse: Option<&FileReuse>) -> Sources {
    chunks
        .iter()
        .map(|c| {
            // Entries built from a local manifest have already been range-
            // checked there, so their offsets cannot be negative. A hand-built
            // map with a negative offset has no source here: widening it
            // would hand every consumer a huge `u64` to reject, and clamping
            // it would invent a plausible-looking source at 0.
            reuse
                .and_then(|r| r.get(c))
                .and_then(|entry| u64::try_from(entry.offset).ok())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hyp::ChunkManifestMeta;
    use crate::sophon::{ReuseEntry, SophonChunkFile, WantedManifest, build_local_chunk_map};
    use crate::util::Md5;

    /// A chunk with the given destination offset and length. The salvage rule
    /// does not read the digest, so a fixed one is enough here.
    fn chunk(id: &str, offset: i64, size: i64) -> SophonChunk {
        chunk_at(id, "d41d8cd98f00b204e9800998ecf8427e", offset, size)
    }

    fn chunk_at(id: &str, md5: &str, offset: i64, size: i64) -> SophonChunk {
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

    /// The small, single-rule boundary cases of the salvage decision, as a
    /// table: each row is one `salvage_order` call plus the direction and
    /// liveness it must produce. The four multi-chunk worked cases below stay
    /// as named tests because each asserts a distinct higher-level rule.
    #[test]
    fn salvage_order_source_boundary_cases() {
        struct Case {
            label: &'static str,
            chunks: Vec<SophonChunk>,
            sources: Vec<Option<u64>>,
            usable: u64,
            ascending: bool,
            live: Vec<bool>,
            // r == o survives both directions, not just the one picked.
            both_directions: bool,
        }
        let cases = vec![
            // r > o: ascending keeps it, descending does not.
            Case {
                label: "source after destination -> ascending",
                chunks: vec![chunk("c", 0, 4)],
                sources: vec![Some(8)],
                usable: 64,
                ascending: true,
                live: vec![true],
                both_directions: false,
            },
            // r < o: descending keeps it, ascending does not.
            Case {
                label: "source before destination -> descending",
                chunks: vec![chunk("c", 8, 4)],
                sources: vec![Some(0)],
                usable: 64,
                ascending: false,
                live: vec![true],
                both_directions: false,
            },
            // r == o: correct where it belongs, safe in either direction.
            Case {
                label: "source at destination -> both",
                chunks: vec![chunk("c", 4, 4)],
                sources: vec![Some(4)],
                usable: 64,
                ascending: true,
                live: vec![true],
                both_directions: true,
            },
            // A source at 61 reaches past the end of a 64-byte file.
            Case {
                label: "source past end of file -> neither",
                chunks: vec![chunk("c", 0, 4)],
                sources: vec![Some(61)],
                usable: 64,
                ascending: true,
                live: vec![false],
                both_directions: false,
            },
            Case {
                label: "no source -> never live",
                chunks: vec![chunk("c", 0, 4)],
                sources: vec![None],
                usable: 64,
                ascending: true,
                live: vec![false],
                both_directions: false,
            },
            Case {
                label: "no candidates -> arbitrary but valid direction",
                chunks: vec![chunk("a", 0, 4), chunk("b", 4, 4)],
                sources: vec![None, None],
                usable: 64,
                ascending: true,
                live: vec![false, false],
                both_directions: false,
            },
            // A source at 16 reaches past the end of a 16-byte file.
            Case {
                label: "source at file length -> neither",
                chunks: vec![chunk("a", 0, 4)],
                sources: vec![Some(16)],
                usable: 16,
                ascending: true,
                live: vec![false],
                both_directions: false,
            },
        ];
        for Case {
            label,
            chunks,
            sources,
            usable,
            ascending,
            live,
            both_directions,
        } in cases
        {
            let order = salvage_order(&chunks, &sources, usable);
            assert_eq!(order.ascending, ascending, "{label}: direction");
            assert_eq!(order.live, live, "{label}: live sources");
            assert_eq!(
                order.live_count(),
                live.iter().filter(|&&kept| kept).count(),
                "{label}: live count"
            );
            if both_directions {
                let refs: Vec<&SophonChunk> = chunks.iter().collect();
                assert_eq!(
                    survives(&refs, &sources, usable, true),
                    live,
                    "{label}: ascending survives"
                );
                assert_eq!(
                    survives(&refs, &sources, usable, false),
                    live,
                    "{label}: descending survives"
                );
            }
        }
    }

    #[test]
    fn the_direction_is_the_one_that_preserves_more_reuse() {
        // Three chunks, all shifted one chunk up: the content moved later,
        // so descending is the direction that keeps it.
        let chunks = vec![chunk("a", 4, 4), chunk("b", 8, 4), chunk("c", 12, 4)];
        let sources = vec![Some(0u64), Some(4), Some(8)];
        let order = salvage_order(&chunks, &sources, 64);
        assert!(!order.ascending, "the content moved up, so descending");
        assert_eq!(order.live, vec![true, true, true]);
    }

    /// An earlier chunk can reach past a later chunk's destination: with
    /// A[0,100), B[50,60) and C[60,70) written ascending, A's write has
    /// already overwritten the bytes at 90 before C is reached, even though
    /// 90 is at or after C's own offset.
    #[test]
    fn an_earlier_long_chunk_overwrites_a_later_source() {
        let chunks = vec![chunk("a", 0, 100), chunk("b", 50, 10), chunk("c", 60, 10)];
        let sources = vec![None, None, Some(90u64)];
        let order = salvage_order(&chunks, &sources, 128);
        assert!(
            order.ascending,
            "no direction keeps a source: the tie goes ascending"
        );
        assert_eq!(order.live, vec![false, false, false]);
    }

    /// The same shape with C's source straddling the end of A's range: part
    /// of the source survives, but a partially overwritten source is not the
    /// chunk's bytes.
    #[test]
    fn a_source_straddling_an_earlier_writes_end_is_not_live() {
        let chunks = vec![chunk("a", 0, 100), chunk("b", 50, 10), chunk("c", 60, 10)];
        let sources = vec![None, None, Some(95u64)];
        let order = salvage_order(&chunks, &sources, 128);
        assert_eq!(order.live, vec![false, false, false]);
    }

    /// A source that starts exactly where the earlier long chunk ends
    /// survives: half-open ranges that only touch do not overwrite each
    /// other, so the overlapping layout still salvages C.
    #[test]
    fn a_source_clear_of_every_earlier_write_is_live() {
        let chunks = vec![chunk("a", 0, 100), chunk("b", 50, 10), chunk("c", 60, 10)];
        let sources = vec![None, None, Some(100u64)];
        let order = salvage_order(&chunks, &sources, 128);
        assert!(order.ascending);
        assert_eq!(order.live, vec![false, false, true]);
    }

    /// The descending mirror: written descending, the long chunk at 60 is
    /// written before the chunk at 50, and its range covers part of that
    /// chunk's source at 0 even though 0 is at or before the destination.
    #[test]
    fn a_descending_earlier_long_chunk_overwrites_a_later_source() {
        let chunks = vec![chunk("v", 50, 100), chunk("l", 60, 100)];
        let sources = vec![Some(0u64), None];
        let order = salvage_order(&chunks, &sources, 256);
        assert!(
            order.ascending,
            "no direction keeps a source: the tie goes ascending"
        );
        assert_eq!(order.live, vec![false, false]);
    }

    #[test]
    fn a_tie_goes_to_ascending() {
        // One source each way: neither direction is better, and ascending is
        // the one that writes forward.
        let chunks = vec![chunk("a", 0, 4), chunk("b", 8, 4)];
        let sources = vec![Some(8u64), Some(4)];
        let order = salvage_order(&chunks, &sources, 64);
        assert!(order.ascending);
        assert_eq!(order.live, vec![true, false]);
    }

    /// The plan's own worked example, in the plan's own shape: the content
    /// shifted one chunk to the right.
    #[test]
    fn the_worked_example_salvages_three_of_four_in_the_descending_direction() {
        // on disk:  [0,4)=AAAA [4,8)=BBBB [8,12)=CCCC [12,16)=DDDD
        // target:   [0,4)=0000 [4,8)=AAAA [8,12)=BBBB [16-)=CCCC
        // sources:      none      r=0      r=4         r=8
        let chunks = vec![
            chunk("a", 0, 4),
            chunk("b", 4, 4),
            chunk("c", 8, 4),
            chunk("d", 12, 4),
        ];
        let sources = vec![None, Some(0u64), Some(4), Some(8)];
        let order = salvage_order(&chunks, &sources, 16);
        assert!(!order.ascending);
        assert_eq!(order.live, vec![false, true, true, true]);
        assert_eq!(order.live_count(), 3);
    }

    #[test]
    fn the_borrowed_form_agrees_with_the_owned_one() {
        let chunks = vec![
            chunk("a", 0, 4),
            chunk("b", 4, 4),
            chunk("c", 8, 4),
            chunk("d", 12, 4),
        ];
        let sources = vec![None, Some(0u64), Some(4), Some(8)];
        let refs: Vec<&SophonChunk> = chunks.iter().collect();
        assert_eq!(
            salvage_order_refs(&refs, &sources, 16),
            salvage_order(&chunks, &sources, 16)
        );
    }

    #[test]
    fn sources_for_takes_the_first_entry_matching_the_chunk() {
        let md5 = "d41d8cd98f00b204e9800998ecf8427e";
        let chunks = vec![chunk_at("a", md5, 0, 4)];
        let reuse = FileReuse::new(vec![
            ReuseEntry {
                md5: Md5::parse_hex(md5).unwrap(),
                size: 4,
                offset: 12,
            },
            // A duplicate key, spelled differently: the index must still keep
            // the first entry, exactly as the linear scan did.
            ReuseEntry {
                md5: Md5::parse_hex("D41D8CD98F00B204E9800998ECF8427E").unwrap(),
                size: 4,
                offset: 99,
            },
        ]);
        let sources = sources_for(&chunks, Some(&reuse));
        assert_eq!(sources, vec![Some(12)]);
    }

    #[test]
    fn sources_for_matches_the_md5_case_insensitively_and_the_size_exactly() {
        let chunks = vec![chunk_at("a", "d41d8cd98f00b204e9800998ecf8427e", 0, 4)];
        let reuse = FileReuse::new(vec![ReuseEntry {
            md5: Md5::parse_hex("D41D8CD98F00B204E9800998ECF8427E").unwrap(),
            size: 4,
            offset: 12,
        }]);
        assert_eq!(sources_for(&chunks, Some(&reuse)), vec![Some(12)]);
        // The same md5 at a different size is a different chunk.
        let reuse = FileReuse::new(vec![ReuseEntry {
            md5: Md5::parse_hex("D41D8CD98F00B204E9800998ECF8427E").unwrap(),
            size: 5,
            offset: 12,
        }]);
        assert_eq!(sources_for(&chunks, Some(&reuse)), vec![None]);
    }

    /// A hand-built map entry with a negative offset is no source at all:
    /// widening it would make a huge `u64` that downstream bounds checks
    /// have to reject, and clamping it would invent a source at zero.
    #[test]
    fn sources_for_gives_a_negative_offset_entry_no_source() {
        let md5 = "d41d8cd98f00b204e9800998ecf8427e";
        let chunks = vec![chunk_at("a", md5, 0, 4)];
        let reuse = FileReuse::new(vec![ReuseEntry {
            md5: Md5::parse_hex(md5).unwrap(),
            size: 4,
            offset: -1,
        }]);
        assert_eq!(sources_for(&chunks, Some(&reuse)), vec![None]);
    }

    #[test]
    fn sources_for_gives_a_chunk_with_no_entry_no_source() {
        let chunks = vec![chunk("a", 0, 4)];
        assert_eq!(sources_for(&chunks, None), vec![None]);
    }

    /// A local manifest can lie about `f.size` and let a reuse offset past the
    /// real EOF pass the map's declared-size range check (warn + skip, no
    /// clamp). That declared size is only an early diagnostic: the salvage
    /// order bounds sources by the file's **real** length, so the lying size
    /// cannot turn the bad offset into an intact verdict.
    #[test]
    fn a_lying_declared_size_cannot_make_a_bad_offset_intact() {
        let md5 = "d41d8cd98f00b204e9800998ecf8427e";
        let real_len = 16u64;
        let declared_size = 4096i64; // the local manifest lies
        let bad_offset = 2048i64; // past the real EOF, inside the declared size
        let local = WantedManifest {
            meta: ChunkManifestMeta {
                category_id: "game".into(),
                category_name: "game".into(),
                matching_field: "game".into(),
                manifest: Default::default(),
                chunk_download: Default::default(),
                manifest_download: Default::default(),
            },
            files: vec![SophonChunkFile {
                file: "game/foo.dat".into(),
                chunks: vec![chunk_at("stale", md5, bad_offset, 8)],
                r#type: 0,
                size: declared_size,
                md5: "m1".into(),
            }],
        };
        let map = build_local_chunk_map(&[local]);
        let target = chunk_at("target", md5, 0, 8);
        let sources = sources_for(std::slice::from_ref(&target), map.get("game/foo.dat"));

        // The declared size let the bad offset into the map and on to the
        // source list; no clamp moved it to zero.
        assert_eq!(sources, vec![Some(bad_offset as u64)]);

        // With the real length the source reaches past EOF, so neither
        // direction keeps it: the chunk must download. The declared size alone
        // would have called it intact — that is the verdict the real length
        // has to override.
        let real = salvage_order(std::slice::from_ref(&target), &sources, real_len);
        assert_eq!(
            real.live,
            vec![false],
            "a source past the real EOF is not intact"
        );
        let declared = salvage_order(&[target], &sources, declared_size as u64);
        assert_eq!(
            declared.live,
            vec![true],
            "the lying size alone would have said intact"
        );
    }

    /// Plan over owned fixture chunks with every source scan-verified.
    fn banded_plan_for(
        chunks: &[SophonChunk],
        sources: &[Option<u64>],
        usable_len: u64,
        budget: u64,
    ) -> BandedPlan {
        let refs: Vec<&SophonChunk> = chunks.iter().collect();
        let source_ok = vec![true; chunks.len()];
        banded_plan(&refs, sources, &source_ok, usable_len, budget)
    }

    fn assert_peak_within(plan: &BandedPlan, budget: u64) {
        assert!(
            plan.planned_peak <= budget,
            "planned peak {} exceeds budget {budget}",
            plan.planned_peak
        );
    }

    /// The release-floor properties (plan §7, phase 2), recomputed in the
    /// test from `dispositions`/`sizes` rather than trusting the planner's
    /// recorded components: floors are parallel to `dispositions`,
    /// non-increasing in write order with 0 last, never above the admission
    /// charge, and at least both the suffix peak after their band and -
    /// because precaptured and band-captured remainders are simultaneously
    /// live - the *sum* of those two remainders after their chunk.
    fn assert_release_floor_properties(plan: &BandedPlan, chunks: &[SophonChunk]) {
        let sizes: Vec<u64> = chunks.iter().map(|c| nonneg(c.uncompressed_size)).collect();
        assert_eq!(
            plan.release_floor_after.len(),
            plan.dispositions.len(),
            "floors are parallel to dispositions"
        );
        assert_eq!(sizes.len(), plan.dispositions.len(), "fixture is parallel");

        let peak_by_band: Vec<u64> = plan
            .bands
            .iter()
            .enumerate()
            .map(|(b, band)| {
                let precap_from_b: u64 = plan.bands[b..]
                    .iter()
                    .flat_map(|band| band.iter())
                    .filter(|&&i| plan.dispositions[i] == BandedDisposition::Precaptured)
                    .fold(0u64, |acc, &i| acc.saturating_add(sizes[i]));
                let bandcap: u64 = band
                    .iter()
                    .filter(|&&i| plan.dispositions[i] == BandedDisposition::BandCaptured)
                    .fold(0u64, |acc, &i| acc.saturating_add(sizes[i]));
                precap_from_b.saturating_add(bandcap)
            })
            .collect();
        let mut suffix_peak_after = vec![0u64; plan.bands.len()];
        let mut suffix = 0u64;
        for b in (0..plan.bands.len()).rev() {
            suffix_peak_after[b] = suffix;
            suffix = suffix.max(peak_by_band[b]);
        }

        let write_order: Vec<usize> = plan
            .bands
            .iter()
            .flat_map(|band| band.iter())
            .copied()
            .collect();
        let floors_in_write_order: Vec<u64> = write_order
            .iter()
            .map(|&k| plan.release_floor_after[k])
            .collect();
        for pair in floors_in_write_order.windows(2) {
            assert!(
                pair[0] >= pair[1],
                "floors non-increasing in write order: {floors_in_write_order:?}"
            );
        }
        if let Some(&last) = write_order.last() {
            assert_eq!(
                plan.release_floor_after[last], 0,
                "last written chunk's floor is 0"
            );
        }

        for (b, band) in plan.bands.iter().enumerate() {
            for (pos_in_band, &k) in band.iter().enumerate() {
                let global_pos = write_order.iter().position(|&x| x == k).unwrap();
                let precap_remaining: u64 = write_order[global_pos + 1..]
                    .iter()
                    .filter(|&&i| plan.dispositions[i] == BandedDisposition::Precaptured)
                    .fold(0u64, |acc, &i| acc.saturating_add(sizes[i]));
                let bandcap_remaining: u64 = band[pos_in_band + 1..]
                    .iter()
                    .filter(|&&i| plan.dispositions[i] == BandedDisposition::BandCaptured)
                    .fold(0u64, |acc, &i| acc.saturating_add(sizes[i]));
                let floor = plan.release_floor_after[k];
                assert!(
                    floor >= suffix_peak_after[b],
                    "chunk {k}: floor {floor} below suffix peak {} after band {b}",
                    suffix_peak_after[b]
                );
                assert!(
                    floor >= precap_remaining.saturating_add(bandcap_remaining),
                    "chunk {k}: floor {floor} below live remainders \
                     precap {precap_remaining} + bandcap {bandcap_remaining}"
                );
                assert!(
                    floor <= plan.planned_peak,
                    "chunk {k}: floor {floor} above planned peak {}",
                    plan.planned_peak
                );
            }
        }
    }

    #[test]
    fn banded_uniform_shift_down_two_chunks_per_band() {
        // Every source sits one chunk later than its destination, so the
        // ascending direction keeps all three and an 8-byte budget bands
        // them two to a band.
        let chunks = vec![chunk("a", 0, 4), chunk("b", 4, 4), chunk("c", 8, 4)];
        let sources = vec![Some(4u64), Some(8), Some(12)];
        let plan = banded_plan_for(&chunks, &sources, 16, 8);
        assert!(plan.ascending);
        assert_eq!(plan.bands, vec![vec![0, 1], vec![2]]);
        assert_eq!(
            plan.dispositions,
            vec![
                BandedDisposition::BandCaptured,
                BandedDisposition::BandCaptured,
                BandedDisposition::BandCaptured,
            ]
        );
        assert_eq!(plan.retained_bytes, 12);
        assert_eq!(plan.planned_peak, 8);
        assert_peak_within(&plan, 8);
    }

    #[test]
    fn banded_uniform_shift_up_two_chunks_per_band() {
        // The mirror: every source sits one chunk earlier, so the content
        // moved up and the descending direction keeps all three.
        let chunks = vec![chunk("a", 4, 4), chunk("b", 8, 4), chunk("c", 12, 4)];
        let sources = vec![Some(0u64), Some(4), Some(8)];
        let plan = banded_plan_for(&chunks, &sources, 16, 8);
        assert!(!plan.ascending);
        assert_eq!(plan.bands, vec![vec![2, 1], vec![0]]);
        assert_eq!(
            plan.dispositions,
            vec![
                BandedDisposition::BandCaptured,
                BandedDisposition::BandCaptured,
                BandedDisposition::BandCaptured,
            ]
        );
        assert_eq!(plan.retained_bytes, 12);
        assert_eq!(plan.planned_peak, 8);
        assert_peak_within(&plan, 8);
    }

    #[test]
    fn banded_swap_pair_precapture_rescues_both_at_single_chunk_bands() {
        // The two chunks hold each other's bytes. At one chunk per band the
        // first band would overwrite the second chunk's source, so the
        // second chunk is precaptured and the first - whose source is still
        // intact when its turn comes - is copied live: both are retained at
        // a peak of one chunk.
        let chunks = vec![chunk("a", 0, 4), chunk("b", 8, 4)];
        let sources = vec![Some(8u64), Some(0)];
        let plan = banded_plan_for(&chunks, &sources, 12, 4);
        assert!(plan.ascending, "equal live bytes in both directions");
        assert_eq!(plan.bands, vec![vec![0], vec![1]]);
        assert_eq!(
            plan.dispositions,
            vec![BandedDisposition::LiveCopy, BandedDisposition::Precaptured]
        );
        assert_eq!(plan.retained_bytes, 8);
        assert_eq!(plan.planned_peak, 4);
        assert_peak_within(&plan, 4);
    }

    #[test]
    fn banded_chunk_larger_than_budget_is_live_copy() {
        // A chunk that can never be captured still copies live when its
        // source survives every earlier scheduled write.
        let chunks = vec![chunk("a", 0, 16)];
        let sources = vec![Some(8u64)];
        let plan = banded_plan_for(&chunks, &sources, 32, 8);
        assert_eq!(plan.bands, vec![vec![0]]);
        assert_eq!(plan.dispositions, vec![BandedDisposition::LiveCopy]);
        assert_eq!(plan.retained_bytes, 16);
        assert_eq!(plan.planned_peak, 0);
        assert_peak_within(&plan, 8);
    }

    #[test]
    fn banded_source_past_eof_downloads() {
        // A source at 61 reaches past the end of a 64-byte file: there is
        // nothing to capture or copy.
        let chunks = vec![chunk("a", 0, 4)];
        let sources = vec![Some(61u64)];
        let plan = banded_plan_for(&chunks, &sources, 64, 8);
        assert_eq!(plan.bands, vec![vec![0]]);
        assert_eq!(plan.dispositions, vec![BandedDisposition::Download]);
        assert_eq!(plan.retained_bytes, 0);
        assert_peak_within(&plan, 8);
    }

    #[test]
    fn banded_unverified_source_downloads() {
        // The scan did not verify the source bytes, so the plan treats the
        // chunk as download-only even though a candidate offset exists.
        let chunks = [chunk("a", 0, 4)];
        let refs: Vec<&SophonChunk> = chunks.iter().collect();
        let plan = banded_plan(&refs, &[Some(4)], &[false], 64, 8);
        assert_eq!(plan.dispositions, vec![BandedDisposition::Download]);
        assert_eq!(plan.retained_bytes, 0);
        assert_peak_within(&plan, 8);
    }

    #[test]
    fn banded_overlap_union_an_earlier_long_chunk_blocks_a_later_source() {
        // Mirrors `an_earlier_long_chunk_overwrites_a_later_source`: A[0,100)
        // stands in an earlier band than C, so by C's turn the bytes at 90
        // are A's, not C's source. The precapture that could rescue C costs
        // more than the whole budget, so C downloads like the salvage rule
        // says.
        let chunks = vec![chunk("a", 0, 100), chunk("b", 50, 10), chunk("c", 60, 10)];
        let sources = vec![None, None, Some(90u64)];
        let plan = banded_plan_for(&chunks, &sources, 128, 5);
        assert!(plan.ascending, "no direction keeps a source: tie ascending");
        assert_eq!(plan.bands, vec![vec![0, 1], vec![2]]);
        assert_eq!(
            plan.dispositions,
            vec![
                BandedDisposition::Download,
                BandedDisposition::Download,
                BandedDisposition::Download,
            ]
        );
        assert_eq!(plan.retained_bytes, 0);
        assert_peak_within(&plan, 5);
    }

    /// Two swaps over four 4-byte chunks: written ascending in single-chunk
    /// bands, both second-position chunks (indices 2 and 3) have their
    /// sources overwritten by an earlier band, so both need precapture.
    /// `c2`/`c3` are the declared compressed sizes that set their wire
    /// densities.
    fn precapture_need_pair(c2: i64, c3: i64) -> (Vec<SophonChunk>, Vec<Option<u64>>) {
        let mut chunks = vec![
            chunk("a", 0, 4),
            chunk("b", 4, 4),
            chunk("c", 8, 4),
            chunk("d", 12, 4),
        ];
        chunks[2].compressed_size = c2;
        chunks[3].compressed_size = c3;
        let sources = vec![Some(8u64), Some(12), Some(0), Some(4)];
        (chunks, sources)
    }

    #[test]
    fn banded_precapture_over_budget_selects_by_wire_density() {
        // Both at-risk chunks need precapture but the budget holds only
        // one: the denser wire saving (index 3 at 8/4) wins over index 2
        // (2/4), and the rest downloads.
        let (chunks, sources) = precapture_need_pair(2, 8);
        let plan = banded_plan_for(&chunks, &sources, 16, 4);
        assert!(plan.ascending);
        assert_eq!(plan.bands, vec![vec![0], vec![1], vec![2], vec![3]]);
        assert_eq!(
            plan.dispositions,
            vec![
                BandedDisposition::LiveCopy,
                BandedDisposition::LiveCopy,
                BandedDisposition::Download,
                BandedDisposition::Precaptured,
            ]
        );
        assert_eq!(plan.retained_bytes, 12);
        assert_eq!(plan.planned_peak, 4);
        assert_peak_within(&plan, 4);
    }

    #[test]
    fn banded_precapture_density_tie_breaks_by_index() {
        // Equal wire densities: the earlier chunk in the sublist is the one
        // the budget keeps.
        let (chunks, sources) = precapture_need_pair(4, 4);
        let plan = banded_plan_for(&chunks, &sources, 16, 4);
        assert_eq!(
            plan.dispositions,
            vec![
                BandedDisposition::LiveCopy,
                BandedDisposition::LiveCopy,
                BandedDisposition::Precaptured,
                BandedDisposition::Download,
            ]
        );
        assert_eq!(plan.retained_bytes, 12);
        assert_peak_within(&plan, 4);
    }

    #[test]
    fn banded_direction_picks_live_bytes_not_live_count() {
        // Ascending keeps three 2-byte chunks (6 bytes, count 3); descending
        // keeps one 10-byte chunk (count 1). The count pick would ascend,
        // the bytes pick descends - and bytes is the planner's rule.
        let chunks = vec![
            chunk("a", 0, 2),
            chunk("b", 2, 2),
            chunk("c", 4, 2),
            chunk("d", 6, 10),
        ];
        let sources = vec![Some(10u64), Some(12), Some(14), Some(0)];
        let plan = banded_plan_for(&chunks, &sources, 26, 10);
        assert!(!plan.ascending, "10 live bytes beat 6, count aside");
        assert_eq!(plan.retained_bytes, 16);
        assert_peak_within(&plan, 10);
    }

    #[test]
    fn banded_live_bytes_tie_goes_ascending() {
        // One chunk survives each way at equal bytes: ascending wins.
        let chunks = vec![chunk("a", 0, 4), chunk("b", 8, 4)];
        let sources = vec![Some(8u64), Some(4)];
        let plan = banded_plan_for(&chunks, &sources, 64, 8);
        assert!(plan.ascending);
        assert_peak_within(&plan, 8);
    }

    #[test]
    fn banded_balanced_peak_is_below_greedy_peak_just_over_cap() {
        // 24 chargeable bytes at a 20-byte cap need two bands either way.
        // Greedy fill-to-cap packs 6+6+6 into the first band (peak 18);
        // the balanced split puts two chunks in each (peak 12).
        let chunks = vec![
            chunk("a", 0, 6),
            chunk("b", 6, 6),
            chunk("c", 12, 6),
            chunk("d", 18, 6),
        ];
        let sources = vec![Some(6u64), Some(12), Some(18), Some(24)];
        let plan = banded_plan_for(&chunks, &sources, 30, 20);
        assert!(plan.ascending);
        assert_eq!(plan.bands, vec![vec![0, 1], vec![2, 3]]);
        assert_eq!(plan.retained_bytes, 24);
        assert_eq!(plan.planned_peak, 12);
        assert!(plan.planned_peak < 18, "below the greedy fill-to-cap peak");
        assert_peak_within(&plan, 20);
    }

    #[test]
    fn banded_sub_chunk_budget_retains_the_ordered_salvage() {
        // Every chunk is larger than the budget, so nothing can be captured
        // or precaptured; what survives is exactly what the ordered salvage
        // keeps on the same fixture.
        let chunks = vec![chunk("a", 0, 8), chunk("b", 8, 8), chunk("c", 16, 8)];
        let sources = vec![Some(8u64), Some(16), Some(24)];
        let order = salvage_order(&chunks, &sources, 32);
        let ordered_retained: u64 = order
            .live
            .iter()
            .zip(&chunks)
            .filter(|pair| *pair.0)
            .map(|(_, c)| nonneg(c.uncompressed_size))
            .sum();
        let plan = banded_plan_for(&chunks, &sources, 32, 4);
        assert_eq!(plan.bands, vec![vec![0], vec![1], vec![2]]);
        assert_eq!(
            plan.dispositions,
            vec![
                BandedDisposition::LiveCopy,
                BandedDisposition::LiveCopy,
                BandedDisposition::LiveCopy,
            ]
        );
        assert_eq!(ordered_retained, 24);
        assert_eq!(plan.retained_bytes, ordered_retained);
        assert_peak_within(&plan, 4);
    }

    #[test]
    fn banded_zero_budget_live_copies_the_live_set_only() {
        // Budget zero short-circuits before any division: no capture at all,
        // the bytes direction's live set copies live, the rest downloads.
        let chunks = vec![chunk("a", 0, 4), chunk("b", 8, 4)];
        let sources = vec![Some(8u64), Some(0)];
        let plan = banded_plan_for(&chunks, &sources, 12, 0);
        assert!(plan.ascending);
        assert_eq!(plan.bands, vec![vec![0, 1]]);
        assert_eq!(
            plan.dispositions,
            vec![BandedDisposition::LiveCopy, BandedDisposition::Download]
        );
        assert_eq!(plan.planned_peak, 0);
        assert_eq!(
            plan.release_floor_after,
            vec![0, 0],
            "B=0 floors are all zero"
        );
        assert_eq!(plan.retained_bytes, 4);
        assert_peak_within(&plan, 0);
        assert_release_floor_properties(&plan, &chunks);
    }

    #[test]
    fn banded_shift_and_swap_parity_fixture() {
        // Two swapped pairs (the neighbours hold each other's bytes). At
        // one chunk per band the precapture need is exactly the second
        // chunk of each pair, the budget keeps the first need by index,
        // and the rest is captured inside its band or copied live.
        // Expected values are pinned against `bounded_tier_sim.py`'s
        // `plan_and_run_banded` under the forced ascending (bytes-tie)
        // direction: retained 12, peak 4, four bands, one precapture.
        let chunks = vec![
            chunk("a", 0, 4),
            chunk("b", 4, 4),
            chunk("c", 8, 4),
            chunk("d", 12, 4),
        ];
        let sources = vec![Some(4u64), Some(0), Some(12), Some(8)];
        let plan = banded_plan_for(&chunks, &sources, 16, 4);
        assert!(plan.ascending);
        assert_eq!(plan.bands, vec![vec![0], vec![1], vec![2], vec![3]]);
        assert_eq!(
            plan.dispositions,
            vec![
                BandedDisposition::LiveCopy,
                BandedDisposition::Precaptured,
                BandedDisposition::BandCaptured,
                BandedDisposition::Download,
            ]
        );
        assert_eq!(plan.retained_bytes, 12);
        assert_eq!(plan.planned_peak, 4);
        assert_peak_within(&plan, 4);
        assert_release_floor_properties(&plan, &chunks);
    }

    #[test]
    fn banded_release_floors_swap_pair_at_cap_4() {
        // Plan §3.4 worked pin: sizes 4,4; bands [[0],[1]];
        // dispositions [LiveCopy, Precaptured]; planned_peak 4. The
        // precaptured chunk's bytes are live throughout, so nothing is
        // released until it lands: floors [4, 0].
        let chunks = vec![chunk("a", 0, 4), chunk("b", 8, 4)];
        let sources = vec![Some(8u64), Some(0)];
        let plan = banded_plan_for(&chunks, &sources, 12, 4);
        assert_eq!(plan.bands, vec![vec![0], vec![1]]);
        assert_eq!(
            plan.dispositions,
            vec![BandedDisposition::LiveCopy, BandedDisposition::Precaptured]
        );
        assert_eq!(plan.planned_peak, 4);
        assert_eq!(plan.release_floor_after, vec![4, 0]);
        assert_release_floor_properties(&plan, &chunks);
    }

    #[test]
    fn banded_release_floors_uniform_shift_at_cap_8() {
        // Plan §3.4 worked pin: bands [[0,1],[2]], all BandCaptured,
        // sizes 4. One chunk's worth frees after chunk 0 writes (kept
        // for chunk 1's still-live capture and band 2's peak), and the
        // last band releases progressively: floors [4, 4, 0].
        let chunks = vec![chunk("a", 0, 4), chunk("b", 4, 4), chunk("c", 8, 4)];
        let sources = vec![Some(4u64), Some(8), Some(12)];
        let plan = banded_plan_for(&chunks, &sources, 16, 8);
        assert!(plan.ascending);
        assert_eq!(plan.bands, vec![vec![0, 1], vec![2]]);
        assert_eq!(plan.planned_peak, 8);
        assert_eq!(plan.release_floor_after, vec![4, 4, 0]);
        assert_release_floor_properties(&plan, &chunks);

        // The descending mirror writes 2, 1, 0, so indexed by input
        // position the same shape reads [0, 4, 4].
        let chunks = vec![chunk("a", 4, 4), chunk("b", 8, 4), chunk("c", 12, 4)];
        let sources = vec![Some(0u64), Some(4), Some(8)];
        let plan = banded_plan_for(&chunks, &sources, 16, 8);
        assert!(!plan.ascending);
        assert_eq!(plan.bands, vec![vec![2, 1], vec![0]]);
        assert_eq!(plan.planned_peak, 8);
        assert_eq!(plan.release_floor_after, vec![0, 4, 4]);
        assert_release_floor_properties(&plan, &chunks);
    }

    #[test]
    fn banded_release_floor_properties_over_existing_fixtures() {
        // The §7 property assertions applied to every existing planner
        // fixture shape (the unverified-source shape is built directly
        // below, since `banded_plan_for` marks every source verified).
        let fixtures: Vec<(Vec<SophonChunk>, Vec<Option<u64>>, u64, u64)> = vec![
            // uniform shift down / up, cap 8
            (
                vec![chunk("a", 0, 4), chunk("b", 4, 4), chunk("c", 8, 4)],
                vec![Some(4), Some(8), Some(12)],
                16,
                8,
            ),
            (
                vec![chunk("a", 4, 4), chunk("b", 8, 4), chunk("c", 12, 4)],
                vec![Some(0), Some(4), Some(8)],
                16,
                8,
            ),
            // swap pair, cap 4
            (
                vec![chunk("a", 0, 4), chunk("b", 8, 4)],
                vec![Some(8), Some(0)],
                12,
                4,
            ),
            // chunk larger than the budget
            (vec![chunk("a", 0, 16)], vec![Some(8)], 32, 8),
            // source past EOF
            (vec![chunk("a", 0, 4)], vec![Some(61)], 64, 8),
            // overlap union: an earlier long chunk blocks a later source
            (
                vec![chunk("a", 0, 100), chunk("b", 50, 10), chunk("c", 60, 10)],
                vec![None, None, Some(90)],
                128,
                5,
            ),
            // direction picks live bytes, not live count
            (
                vec![
                    chunk("a", 0, 2),
                    chunk("b", 2, 2),
                    chunk("c", 4, 2),
                    chunk("d", 6, 10),
                ],
                vec![Some(10), Some(12), Some(14), Some(0)],
                26,
                10,
            ),
            // live-bytes tie goes ascending
            (
                vec![chunk("a", 0, 4), chunk("b", 8, 4)],
                vec![Some(8), Some(4)],
                64,
                8,
            ),
            // balanced peak below the greedy peak
            (
                vec![
                    chunk("a", 0, 6),
                    chunk("b", 6, 6),
                    chunk("c", 12, 6),
                    chunk("d", 18, 6),
                ],
                vec![Some(6), Some(12), Some(18), Some(24)],
                30,
                20,
            ),
            // every chunk larger than the budget
            (
                vec![chunk("a", 0, 8), chunk("b", 8, 8), chunk("c", 16, 8)],
                vec![Some(8), Some(16), Some(24)],
                32,
                4,
            ),
            // zero budget
            (
                vec![chunk("a", 0, 4), chunk("b", 8, 4)],
                vec![Some(8), Some(0)],
                12,
                0,
            ),
            // shift-and-swap parity fixture
            (
                vec![
                    chunk("a", 0, 4),
                    chunk("b", 4, 4),
                    chunk("c", 8, 4),
                    chunk("d", 12, 4),
                ],
                vec![Some(4), Some(0), Some(12), Some(8)],
                16,
                4,
            ),
        ];
        for (chunks, sources, usable, budget) in &fixtures {
            let plan = banded_plan_for(chunks, sources, *usable, *budget);
            assert_eq!(plan.release_floor_after.len(), chunks.len());
            assert_release_floor_properties(&plan, chunks);
        }
        for (c2, c3) in [(2, 8), (4, 4)] {
            let (chunks, sources) = precapture_need_pair(c2, c3);
            let plan = banded_plan_for(&chunks, &sources, 16, 4);
            assert_eq!(plan.release_floor_after.len(), chunks.len());
            assert_release_floor_properties(&plan, &chunks);
        }
        // Unverified source: download-only, floors still well-formed.
        let chunks = [chunk("a", 0, 4)];
        let refs: Vec<&SophonChunk> = chunks.iter().collect();
        let plan = banded_plan(&refs, &[Some(4)], &[false], 64, 8);
        assert_eq!(plan.release_floor_after, vec![0]);
        assert_release_floor_properties(&plan, &chunks);
    }

    #[test]
    fn banded_release_floors_add_coexisting_precap_and_bandcap() {
        // Coexistence pin for the corrected floor form: on this fixture
        // the planner emits bands [[0], [1, 2, 3]] with chunk 3
        // Precaptured and chunks 1-2 BandCaptured in the second band.
        // Band captures are all taken at band start, so after chunk 1
        // writes, chunk 2's 4 band-captured bytes and chunk 3's 4
        // precaptured bytes are simultaneously live: the floor must
        // cover their sum (8), not their max (4) - the printed
        // max-form in plan 3.4 would release to 4 here.
        let chunks = vec![
            chunk("a", 0, 4),
            chunk("b", 4, 4),
            chunk("c", 8, 4),
            chunk("d", 12, 4),
        ];
        let sources = vec![Some(4u64), Some(8), Some(4), Some(0)];
        let plan = banded_plan_for(&chunks, &sources, 16, 12);
        assert!(plan.ascending);
        assert_eq!(plan.bands, vec![vec![0], vec![1, 2, 3]]);
        assert_eq!(
            plan.dispositions,
            vec![
                BandedDisposition::BandCaptured,
                BandedDisposition::BandCaptured,
                BandedDisposition::BandCaptured,
                BandedDisposition::Precaptured,
            ]
        );
        assert_eq!(plan.planned_peak, 12);
        assert_eq!(plan.release_floor_after, vec![12, 8, 4, 0]);
        // The witness chunk 1: precap remainder 4 (chunk 3) plus
        // bandcap remainder 4 (chunk 2), suffix peak after its band 0.
        assert!(plan.release_floor_after[1] >= 4 + 4);
        assert_eq!(plan.release_floor_after[1], 8);
        assert_release_floor_properties(&plan, &chunks);
    }
}
