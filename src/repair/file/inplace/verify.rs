use std::io::Write;

use super::super::temp::{DownloadedChunk, write_downloaded_chunk};
use super::super::{ChunkStats, FileCtx, FileWrites, Inplace, PlannedFile};
use crate::repair::diagnostics;
use crate::util::{self, Md5};
use anyhow::Result;
use girpr_chunk_cost::nonneg;
use girpr_chunk_verify::{Verified, verify_in_place};

/// Step 5: verify, redo only the still-wrong chunks, then verify again.
///
/// The eight parameters are the caller's whole file-write context: splitting
/// them into a struct would only move the same state behind an indirection, so
/// they stay explicit at this single-call-site boundary.
#[allow(clippy::too_many_arguments)]
pub(super) async fn verify_and_retry(
    ctx: &FileCtx,
    writes: &mut FileWrites,
    handle: &mut std::fs::File,
    dest_ranges: &[util::ScanRange<'_>],
    layout: &girpr_repair_plan::Layout,
    file: &PlannedFile,
    base: &reqwest::Url,
    stats: &mut ChunkStats,
) -> Result<Inplace> {
    // One pass is the gate: the whole-file digest. The per-chunk verdicts are
    // only needed when it fails, so a repaired file does not hash every chunk
    // range as well as the file.
    let still_bad = match verify_in_place(
        dest_ranges,
        |ranges| util::scan_reader(handle, ranges, &[]),
        file.chunks.len(),
        &file.md5,
    )? {
        Verified::Matches(md5) => return Ok(repaired_in_place(stats, md5)),
        Verified::Mismatch { md5, still_bad } => {
            if still_bad.is_empty() {
                return Err(FinalDigestMismatch(format!(
                    "final md5 mismatch for {}: expect {} got {} (the bytes outside the chunks are wrong)",
                    file.rel, file.md5, md5
                ))
                .into());
            }
            still_bad
        }
    };

    // Redo only the chunks the verify pass found still wrong. A chunk that
    // fails here passed its own MD5, so the damage is elsewhere: the range
    // verdicts name it instead of re-fetching the whole file.
    tracing::warn!(
        file = %file.rel,
        chunks = still_bad.len(),
        "final md5 mismatch -> redoing the mismatching chunks"
    );
    for &i in &still_bad {
        let c = &file.chunks[i];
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
    handle.set_len(nonneg(file.size))?;
    handle.flush()?;
    // The digest and, when the layout has an overlap, the verdicts the
    // terminal decision needs are the same read: the scan hashes the whole
    // file as it sweeps the ranges.
    let (scan, checked) = read_after_redo(layout, dest_ranges, |ranges| {
        util::scan_reader(handle, ranges, &[])
    })?;
    let final_md5 = scan.file_md5;
    if !Md5::try_parse_hex(&file.md5).is_some_and(|expected| expected == final_md5) {
        let message = format!(
            "final md5 mismatch for {}: expect {} got {}",
            file.rel, file.md5, final_md5
        );
        if redo_mismatch_is_terminal(layout, &scan, checked) {
            return Err(FinalDigestMismatch(message).into());
        }
        return Err(anyhow::anyhow!(message));
    }
    Ok(repaired_in_place(stats, final_md5))
}

/// The one read the post-redo tail takes: the whole-file digest and, when the
/// layout has an overlap, the per-chunk verdicts the terminal decision needs.
///
/// [`util::scan_reader`] hashes the whole file as it sweeps, so its digest is
/// the digest a bare whole-file pass would return. An overlap needs the range
/// verdicts anyway, so asking the scan for them costs no extra read; asking
/// for a digest first and scanning after the comparison failed would read the
/// file twice. The trade is the range digests on an overlap whose redo did
/// settle the digest. A plan with no overlap is proved by the layout alone, so
/// it is given no ranges: the same single pass still answers the digest, just
/// without building per-range digests.
///
/// The second value is how many verdicts the terminal decision reads: the
/// number of ranges the pass was given. A scan that answers a different
/// number is missing or surplus answers, not correct ones — see
/// [`redo_mismatch_is_terminal`].
fn read_after_redo(
    layout: &girpr_repair_plan::Layout,
    dest_ranges: &[util::ScanRange<'_>],
    read: impl FnOnce(&[util::ScanRange<'_>]) -> Result<util::Scan>,
) -> Result<(util::Scan, usize)> {
    let ranges = overlapping_ranges(layout, dest_ranges);
    let checked = ranges.len();
    Ok((read(&ranges)?, checked))
}

/// The chunk ranges the layout says overlap, in the order the scan was given
/// them.
///
/// The layout names the two offsets of every overlap — the chunk that claims
/// the bytes and the chunk that claims them again — so the ranges whose offset
/// it names are the contested ones. Every chunk that claims bytes another
/// chunk claims is named: the layout records an overlap whenever a chunk
/// starts before the coverage ends, and it names both sides of that overlap.
///
/// The chunks it leaves out are the ones **no other chunk claims**. Nothing
/// but their own write moves their bytes, so the redo cannot change their
/// verdict: they are still the chunks the verify pass found, and the redo
/// wrote them correctly when they were wrong. Their verdict is therefore
/// already known, and asking the scan for it again only hashes their bytes a
/// second time.
fn overlapping_ranges<'a>(
    layout: &girpr_repair_plan::Layout,
    dest_ranges: &'a [util::ScanRange<'a>],
) -> Vec<util::ScanRange<'a>> {
    if layout.overlaps.is_empty() {
        // No overlap: the layout is the whole proof, and there is no verdict
        // to ask for.
        return Vec::new();
    }
    let mut contested: Vec<u64> = layout.overlaps.iter().flat_map(|&(a, b)| [a, b]).collect();
    contested.sort_unstable();
    contested.dedup();
    dest_ranges
        .iter()
        .copied()
        .filter(|(offset, _, _)| contested.binary_search(offset).is_ok())
        .collect()
}

/// Can another attempt change the bytes a post-redo mismatch was computed
/// over?
///
/// The redo wrote every chunk the second scan named. A layout with no overlap
/// is the whole proof: the only remaining difference is the zero-filled gaps
/// and the declared length, so a second attempt would write no chunk and
/// repeat the digest. That answer is the layout's, not the caller's: a scan
/// built from an empty range list for an overlapping layout is missing
/// answers, not evidence that nothing can change.
///
/// An overlap can undo a neighbour when the redo rewrites a chunk, so a
/// non-empty overlap list is not proof by itself. Two chunks that claim the
/// same bytes can be genuinely different — at most one of them can match — or
/// identical duplicates, where both match and no write can change either.
/// The layout cannot tell the two apart, because it only knows offsets and
/// lengths; only the bytes can. The scan therefore carries one verdict per
/// overlapping range, and the mismatch is final exactly when every one of
/// them now matches.
///
/// `expected` is how many verdicts the decision reads: the ranges
/// [`read_after_redo`] asked the scan for. A verdict list of another length is
/// not the answer that was asked for: a shorter one is missing verdicts, and a
/// longer one means the scan answered ranges the caller did not ask about, so
/// which verdict belongs to which range is unknown. Both decide nothing and
/// the mismatch keeps its retries — the same defensive shape
/// [`verify_in_place`] uses for the chunks it has to redo.
fn redo_mismatch_is_terminal(
    layout: &girpr_repair_plan::Layout,
    scan: &util::Scan,
    expected: usize,
) -> bool {
    if layout.overlaps.is_empty() {
        return true;
    }
    expected > 0 && scan.dest_ok.len() == expected && scan.dest_ok.iter().all(|&ok| ok)
}

/// A whole-file digest mismatch that no retry can change.
///
/// The in-place writer assembles the target from bytes it has already checked
/// one chunk at a time: a staged source's MD5, an in-file source range the
/// scan found intact, or a downloaded chunk that passed its own gate. The
/// bytes outside those ranges are the plan's zero-filled gaps and declared
/// length. A whole-file mismatch therefore means the **plan** is inconsistent
/// with itself — bytes no chunk describes, or a declared digest no assembly
/// of them can produce — not that a download or a write went wrong.
///
/// The marker is only used when another attempt cannot change the assembled
/// bytes: either every chunk range already matched, or [`verify_and_retry`]'s
/// redo was followed by a scan that found every range it checked correct (a
/// layout with no overlap asks for no ranges and is proved by that layout).
/// An overlap whose ranges cannot all match keeps the ordinary error, because
/// rewriting one chunk can make its neighbour wrong again and the next attempt
/// may assemble different bytes.
///
/// A **transient** download or write error is still an ordinary `Err` and is
/// retried; this marker is only for the verify gate's deterministic verdict.
/// The temp path's digest gate keeps its retries: a corrupt `.tmp` prefix
/// is re-validated per chunk on the next attempt and is a cause a retry
/// can remove.
#[derive(Debug)]
pub(in super::super) struct FinalDigestMismatch(String);

impl std::fmt::Display for FinalDigestMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FinalDigestMismatch {}

/// The success settle shared by the first verify and the redo.
///
/// Both paths end the same way: one `repaired in place` line carrying the
/// file's chunk accounting, then the stats the caller promotes. Keeping it in
/// one place stops the two paths' log blocks from drifting apart.
fn repaired_in_place(stats: &ChunkStats, md5: Md5) -> Inplace {
    tracing::info!(
        chunks_total = stats.chunks_total,
        chunks_kept = stats.chunks_kept,
        chunks_reused = stats.chunks_reused,
        chunks_downloaded = stats.chunks_downloaded,
        download_bytes = stats.download_bytes,
        final_md5 = %md5,
        "repaired in place"
    );
    diagnostics::record_chunk_stats(stats);
    Inplace::Repaired(stats.clone())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::tests::{chunk_at, test_ctx};
    use super::*;

    /// A whole-file digest mismatch with every chunk range already correct is
    /// unretryable: the writer marks it so the file loop answers `Fatal`
    /// instead of running the same scan, the same zero-fill, and the same
    /// digest again.
    #[tokio::test]
    async fn a_digest_mismatch_outside_the_chunks_is_unretryable() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "unretryable_digest");
        let path = dir.join("f.dat");
        std::fs::write(&path, b"").unwrap();
        let file = PlannedFile {
            rel: "f.dat".into(),
            size: 0,
            // Not the digest of the empty file: no byte string has this one.
            md5: "00000000000000000000000000000001".into(),
            url_prefix: Arc::from(""),
            chunks: Vec::new(),
        };
        let ctx = test_ctx(None);
        let mut handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let mut writes = FileWrites::default();
        let mut stats = ChunkStats::default();

        let base = crate::sophon::stream::url_base("http://chunk.test/build").expect("base url");
        let err = verify_and_retry(
            &ctx,
            &mut writes,
            &mut handle,
            &[],
            &file.layout(),
            &file,
            &base,
            &mut stats,
        )
        .await
        .err()
        .expect("the empty file cannot carry a non-empty digest");
        assert!(
            err.downcast_ref::<FinalDigestMismatch>().is_some(),
            "the file loop must see the deterministic mismatch as terminal: {err:#}"
        );
        let chain = format!("{err:#}");
        assert!(
            chain.contains("the bytes outside the chunks are wrong"),
            "{chain}"
        );
    }

    /// A post-redo mismatch is only final when the redo's writes cannot be
    /// undone by the next attempt. A gap between chunks does not matter — it
    /// is zero-filled and no chunk write touches it — so the layout alone
    /// settles a plan with no overlap, without asking for range verdicts.
    ///
    /// An overlap does need the bytes: two identical chunks at one offset both
    /// match after the redo, so no write a retry could make would change a
    /// byte, while two genuinely different chunks cannot both match and must
    /// keep their retries. The same pass that produces the digest carries
    /// those verdicts, so the overlap path reads the file once instead of
    /// digesting and then rescanning.
    #[test]
    fn a_redo_mismatch_settles_in_one_read_and_rescans_only_an_overlap() {
        let overlapping = PlannedFile {
            rel: "f.dat".into(),
            size: 2,
            md5: "00000000000000000000000000000001".into(),
            url_prefix: Arc::from(""),
            chunks: vec![
                chunk_at("a", "md5-a", 0, 2),
                chunk_at("b", "md5-b", 0, 2),
                chunk_at("c", "md5-c", 1, 1),
            ],
        };

        // No overlap: the layout is the proof, so the single pass is given no
        // ranges and its digest settles the file.
        let gapped = PlannedFile {
            rel: "f.dat".into(),
            size: 3,
            md5: "00000000000000000000000000000001".into(),
            url_prefix: Arc::from(""),
            chunks: vec![chunk_at("a", "md5-a", 0, 1), chunk_at("b", "md5-b", 2, 1)],
        };
        let gapped_dest = [(0u64, 1u64, "md5-a"), (2, 1, "md5-b")];
        let mut reads = 0;
        let (scan, checked) = read_after_redo(&gapped.layout(), &gapped_dest, |ranges| {
            reads += 1;
            assert!(
                ranges.is_empty(),
                "a plan with no overlap needs no per-range verdicts"
            );
            Ok(util::Scan {
                file_md5: Md5::EMPTY,
                file_len: 3,
                dest_ok: Vec::new(),
                source_ok: Vec::new(),
            })
        })
        .unwrap();
        assert_eq!(reads, 1, "the post-redo tail reads the file exactly once");
        assert_eq!(checked, 0, "no range was asked for, so no verdict is read");
        assert!(
            redo_mismatch_is_terminal(&gapped.layout(), &scan, checked),
            "a gap is zero-filled and does not make the digest changeable"
        );

        // Duplicate identical chunks: every range matches after the redo, so
        // the next attempt would write nothing and repeat the same bytes.
        let overlap_dest = [(0u64, 2u64, "md5-a"), (0, 2, "md5-b"), (1, 1, "md5-c")];
        let mut reads = 0;
        let (scan, checked) = read_after_redo(&overlapping.layout(), &overlap_dest, |ranges| {
            reads += 1;
            assert_eq!(
                ranges.len(),
                3,
                "an overlap needs a verdict for every overlapping range"
            );
            Ok(util::Scan {
                file_md5: Md5::EMPTY,
                file_len: 2,
                dest_ok: vec![true, true, true],
                source_ok: Vec::new(),
            })
        })
        .unwrap();
        assert_eq!(
            reads, 1,
            "the whole-file digest and the range verdicts are one pass, not a \
             digest followed by a rescan"
        );
        assert_eq!(checked, 3, "every overlapping range was asked for");
        assert!(
            redo_mismatch_is_terminal(&overlapping.layout(), &scan, checked),
            "identical duplicates cannot make a retry assemble different bytes"
        );
        // This is the branch that builds `FinalDigestMismatch`, so the file
        // loop settles the file here instead of spending another attempt on
        // the same bytes.

        // A genuine overlap: at least one range cannot match, so the next
        // attempt may assemble different bytes.
        let mut reads = 0;
        let (scan, checked) = read_after_redo(&overlapping.layout(), &overlap_dest, |_ranges| {
            reads += 1;
            Ok(util::Scan {
                file_md5: Md5::EMPTY,
                file_len: 2,
                dest_ok: vec![true, false, true],
                source_ok: Vec::new(),
            })
        })
        .unwrap();
        assert_eq!(reads, 1, "one pass decides either way");
        assert!(
            !redo_mismatch_is_terminal(&overlapping.layout(), &scan, checked),
            "an overlapping plan whose ranges cannot all match keeps its retries"
        );
    }

    /// The post-redo pass reads the whole file for the digest, but the
    /// verdicts it needs are only the ones the layout says overlap.
    ///
    /// A chunk no other chunk claims cannot change when the redo writes: the
    /// redo only moves the bytes of the chunk it rewrites, and a chunk that
    /// claims the same bytes as none of them keeps its verdict — it is still
    /// the chunk the verify pass found, and the redo wrote it correctly when
    /// it was wrong. Its verdict is known, so the pass does not hash it again.
    ///
    /// The chunks that *do* overlap are the ones a rewrite can undo, and they
    /// are the ones the terminal decision reads.
    #[test]
    fn the_post_redo_pass_asks_only_for_the_overlapping_ranges() {
        // `a` and `b` claim the same bytes; `c` claims its own, past a gap.
        let file = PlannedFile {
            rel: "f.dat".into(),
            size: 12,
            md5: "00000000000000000000000000000001".into(),
            url_prefix: Arc::from(""),
            chunks: vec![
                chunk_at("a", "md5-a", 0, 4),
                chunk_at("b", "md5-b", 2, 4),
                chunk_at("c", "md5-c", 8, 4),
            ],
        };
        let dest = [(0u64, 4u64, "md5-a"), (2, 4, "md5-b"), (8, 4, "md5-c")];

        let mut reads = 0;
        let (scan, checked) = read_after_redo(&file.layout(), &dest, |ranges| {
            reads += 1;
            assert_eq!(
                ranges.len(),
                2,
                "only the chunks that overlap need a verdict"
            );
            assert!(
                ranges.iter().all(|(offset, _, _)| *offset != 8),
                "the chunk no other chunk claims is not asked for"
            );
            Ok(util::Scan {
                file_md5: Md5::EMPTY,
                file_len: 12,
                dest_ok: vec![true, true],
                source_ok: Vec::new(),
            })
        })
        .unwrap();
        assert_eq!(reads, 1, "the narrowing costs no extra pass");
        assert_eq!(checked, 2, "the decision reads two verdicts");
        assert!(
            redo_mismatch_is_terminal(&file.layout(), &scan, checked),
            "the overlapping chunks match, so the mismatch is final"
        );

        // The chunk that claims its own bytes cannot be wrong after the redo,
        // so the decision is the same one the whole chunk list gave: the two
        // overlapping chunks match and the third one cannot have changed.
        assert_eq!(
            file.layout().overlaps,
            vec![(0, 2)],
            "the layout names the two offsets of the overlap"
        );
    }

    /// The narrowing is only sound while a chunk the layout does not name is
    /// one **no other chunk claims**: the redo moves the bytes of the chunk
    /// it rewrites and nothing else, so a chunk nobody else claims keeps the
    /// verdict the verify pass gave it.
    ///
    /// The layout names both sides of every overlap, so the ranges it leaves
    /// out are exactly the ones whose verdict cannot change — and therefore
    /// the ones the terminal decision does not have to read again.
    #[test]
    fn the_ranges_the_layout_leaves_out_are_claimed_by_no_other_chunk() {
        // `a` and `b` claim the same bytes; `c` follows `b` and `d` follows a
        // gap. The layout names the first two and leaves the last two out.
        let file = PlannedFile {
            rel: "f.dat".into(),
            size: 14,
            md5: "00000000000000000000000000000001".into(),
            url_prefix: Arc::from(""),
            chunks: vec![
                chunk_at("a", "md5-a", 0, 4),
                chunk_at("b", "md5-b", 2, 4),
                chunk_at("c", "md5-c", 6, 2),
                chunk_at("d", "md5-d", 10, 4),
            ],
        };
        let dest = [
            (0u64, 4u64, "md5-a"),
            (2, 4, "md5-b"),
            (6, 2, "md5-c"),
            (10, 4, "md5-d"),
        ];

        let named = overlapping_ranges(&file.layout(), &dest);
        assert_eq!(
            named.len(),
            2,
            "the layout names the two chunks that claim the same bytes"
        );

        // The ranges the layout leaves out claim bytes no other range claims.
        for (i, a) in dest.iter().enumerate() {
            if named.contains(a) {
                continue;
            }
            for (j, b) in dest.iter().enumerate() {
                if i == j {
                    continue;
                }
                assert!(
                    disjoint(a, b),
                    "the range {a:?} is claimed by {b:?}, so the layout has to \
                     name it and the decision has to read it"
                );
            }
        }
    }

    /// Do two byte ranges share a byte?
    fn disjoint(a: &util::ScanRange<'_>, b: &util::ScanRange<'_>) -> bool {
        let (a_off, a_len, _) = *a;
        let (b_off, b_len, _) = *b;
        a_off.saturating_add(a_len) <= b_off || b_off.saturating_add(b_len) <= a_off
    }

    /// A verdict list that is shorter than the ranges the decision needs is
    /// missing answers, not correct ones.
    ///
    /// The scan answers one verdict per range it was given, so a shorter list
    /// means the scan did not say what the decision asked. Treating the
    /// missing verdicts as passes would mark a mismatch final — a file the
    /// next attempt could still repair — so the decision reads them the way
    /// [`verify_in_place`] reads the chunks it has to redo: a missing verdict
    /// is a wrong one.
    #[test]
    fn a_short_verdict_list_is_never_a_pass() {
        let overlapping = PlannedFile {
            rel: "f.dat".into(),
            size: 2,
            md5: "00000000000000000000000000000001".into(),
            url_prefix: Arc::from(""),
            chunks: vec![
                chunk_at("a", "md5-a", 0, 2),
                chunk_at("b", "md5-b", 0, 2),
                chunk_at("c", "md5-c", 1, 1),
            ],
        };
        let overlap_dest = [(0u64, 2u64, "md5-a"), (0, 2, "md5-b"), (1, 1, "md5-c")];

        // The scan answers one verdict for one of the three overlapping
        // ranges. The two it did not answer are not passes.
        let (scan, checked) = read_after_redo(&overlapping.layout(), &overlap_dest, |_ranges| {
            Ok(util::Scan {
                file_md5: Md5::EMPTY,
                file_len: 2,
                dest_ok: vec![true],
                source_ok: Vec::new(),
            })
        })
        .unwrap();
        assert_eq!(checked, 3, "the overlap needs a verdict for every range");
        assert!(
            !redo_mismatch_is_terminal(&overlapping.layout(), &scan, checked),
            "a missing verdict is a missing answer, never a pass"
        );

        // And the same for the empty list: no verdict at all decides nothing.
        let (scan, checked) = read_after_redo(&overlapping.layout(), &overlap_dest, |_ranges| {
            Ok(util::Scan {
                file_md5: Md5::EMPTY,
                file_len: 2,
                dest_ok: Vec::new(),
                source_ok: Vec::new(),
            })
        })
        .unwrap();
        assert!(
            !redo_mismatch_is_terminal(&overlapping.layout(), &scan, checked),
            "no verdict at all decides nothing"
        );

        // The complete list is the only one that decides.
        let complete = util::Scan {
            file_md5: Md5::EMPTY,
            file_len: 2,
            dest_ok: vec![true, true, true],
            source_ok: Vec::new(),
        };
        assert!(
            redo_mismatch_is_terminal(&overlapping.layout(), &complete, checked),
            "every overlapping range matches, so the mismatch is final"
        );
    }

    /// The no-overlap proof is the layout's, not the caller's: an overlapping
    /// layout handed a scan built from an empty range list is missing answers,
    /// never evidence that a retry cannot change the bytes. A scan that
    /// answers more ranges than were asked is not trusted either, because the
    /// caller cannot tell which verdict belongs to which range.
    #[test]
    fn an_overlapping_layout_needs_exactly_the_verdicts_it_asked_for() {
        // `a` and `b` claim the same bytes, so the layout has an overlap.
        let overlapping = PlannedFile {
            rel: "f.dat".into(),
            size: 2,
            md5: "00000000000000000000000000000001".into(),
            url_prefix: Arc::from(""),
            chunks: vec![chunk_at("a", "md5-a", 0, 2), chunk_at("b", "md5-b", 0, 2)],
        };
        let empty = util::Scan {
            file_md5: Md5::EMPTY,
            file_len: 2,
            dest_ok: Vec::new(),
            source_ok: Vec::new(),
        };

        // The wrong caller asks for no ranges for an overlapping layout. The
        // empty verdict list must not be read as "nothing can have changed".
        assert!(
            !redo_mismatch_is_terminal(&overlapping.layout(), &empty, 0),
            "no overlap is the layout's answer, not the empty range list's"
        );

        // One verdict was asked for, but the scan answered two.
        let surplus = util::Scan {
            dest_ok: vec![true, true],
            ..empty.clone()
        };
        assert!(
            !redo_mismatch_is_terminal(&overlapping.layout(), &surplus, 1),
            "a surplus verdict means the answers cannot be mapped to the ranges"
        );

        // Exactly the verdicts the caller asked for, all correct.
        let exact = util::Scan {
            dest_ok: vec![true],
            ..empty.clone()
        };
        assert!(
            redo_mismatch_is_terminal(&overlapping.layout(), &exact, 1),
            "the asked-for verdicts all match, so the mismatch is final"
        );

        // A layout with no overlap needs no verdicts at all: the layout alone
        // settles it, whatever the scan answered.
        let gapped = PlannedFile {
            rel: "f.dat".into(),
            size: 3,
            md5: "00000000000000000000000000000001".into(),
            url_prefix: Arc::from(""),
            chunks: vec![chunk_at("a", "md5-a", 0, 1), chunk_at("b", "md5-b", 2, 1)],
        };
        assert!(
            redo_mismatch_is_terminal(&gapped.layout(), &empty, 0),
            "no overlap is proof by itself"
        );
    }
}
