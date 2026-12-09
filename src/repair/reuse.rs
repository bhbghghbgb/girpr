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
//! touching the writer.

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
            unknown_field6: 0,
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
                is_folder: false,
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
}
