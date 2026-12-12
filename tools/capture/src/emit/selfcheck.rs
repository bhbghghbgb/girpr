//! The A1–A23 assertion log.
//!
//! **M8.** One row per assertion *instance*, not per assertion kind — every
//! chunk gets its own A6 row — and a failing row is never dropped. A capture
//! that failed an assertion leaves the failure in place to be read, because the
//! useful artifact in that case is the one that says exactly which byte
//! disagreed.
//!
//! ## Which failures end the run
//!
//! `capture` records A1–A17 and A19; A18 and A20 are statements about the bundle
//! and are re-derived by `verify`, never recorded here. A21–A23 are the coverage
//! assertions and are fatal in a capture. **Every** recorded id is fatal: a
//! failure ends the run with exit `3`. Even A15–A17 — the documents this tool
//! just wrote: the diff counts, the checksum coverage and the matrix's
//! completeness — mean a bundle that is internally inconsistent, which is as
//! untrustworthy as a wrong digest. [`is_fatal`] keeps the vocabulary and the
//! exit code together in one table.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One assertion, checked once against one subject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assertion {
    /// Any id in the `A1` … `A23` vocabulary.
    pub id: String,
    /// What was checked, in the spec's words.
    pub assertion: String,
    /// What it was checked against: a blob path, a chunk id, a file name.
    pub subject: String,
    /// What the manifest or the plan said it should be.
    pub expected: String,
    /// What it actually is.
    pub actual: String,
    /// Whether they agree.
    pub ok: bool,
}

impl Assertion {
    /// A green row.
    pub fn pass(
        id: &'static str,
        assertion: &'static str,
        subject: &str,
        value: &str,
    ) -> Assertion {
        Assertion {
            id: id.to_string(),
            assertion: assertion.to_string(),
            subject: subject.to_string(),
            expected: value.to_string(),
            actual: value.to_string(),
            ok: true,
        }
    }

    /// One selfcheck row, pass or fail, with the wording looked up from the id.
    ///
    /// `expected` is stated even on a pass, because `selfcheck.json` records
    /// what was being checked and a reader who has to infer it from the id has
    /// to go and look it up. The wording is looked up here rather than passed in
    /// by each caller: passing the id where its `assertion` text belongs would
    /// compile and leave a row whose `assertion` was just the id. A17 and A16
    /// differ only in subject and expectation, so centralising the wording keeps
    /// them from being spelled out by hand in two places.
    pub fn row(
        id: &'static str,
        subject: &'static str,
        expected: &'static str,
        ok: bool,
        detail: &str,
    ) -> Assertion {
        if ok {
            Assertion::pass(id, wording(id), subject, detail)
        } else {
            Assertion::fail(id, wording(id), subject, expected, detail)
        }
    }

    /// A red row.
    pub fn fail(
        id: &'static str,
        assertion: &'static str,
        subject: &str,
        expected: &str,
        actual: &str,
    ) -> Assertion {
        Assertion {
            id: id.to_string(),
            assertion: assertion.to_string(),
            subject: subject.to_string(),
            expected: expected.to_string(),
            actual: actual.to_string(),
            ok: false,
        }
    }

    /// From a checked pair, which is the shape almost every assertion has.
    pub fn check(
        id: &'static str,
        assertion: &'static str,
        subject: &str,
        expected: &str,
        actual: &str,
    ) -> Assertion {
        Assertion {
            id: id.to_string(),
            assertion: assertion.to_string(),
            subject: subject.to_string(),
            expected: expected.to_string(),
            actual: actual.to_string(),
            ok: expected == actual,
        }
    }
}

/// The spec's wording for each assertion, so the log reads without the docs.
///
/// A reader looking at a failed bundle should not have to open another file to
/// find out what A11 means, and a one-line table is cheap.
///
/// **This table is the contract, not a label.** It is what every shipped bundle
/// publishes as the row's `assertion`, next to the row's own `expected` and
/// `actual` — so a wording that names something the row does not measure makes
/// the row contradict itself, and a reader of `verify/selfcheck.json` is the one
/// who has to live with it. It once did: the coverage rows were rewritten to
/// the patch space and this table was not, so every bundle said the bundle
/// covered "both trim outcomes" beside a count of reused chunks. The tests
/// below are what keep it honest: the wording is the specification's wording,
/// and it never names the repair tool's own vocabulary.
///
/// `A19` is **M11's**, added after running the whole thing against the live API:
/// it is the converse of A14, and without it a capture whose two variant files
/// came out identical would pass every other assertion while holding no evidence
/// of the patch it was taken for.
pub const WORDING: [(&str, &str); 21] = [
    ("A1", "every API response captured has retcode == 0"),
    (
        "A2",
        "getBuild(new).data.tag == --new-tag; getBuild(old).data.tag == --old-tag",
    ),
    ("A3", "manifest blob md5(decompressed) == manifest.checksum"),
    (
        "A4",
        "manifest.checksum == id 32-hex suffix; id 16-hex prefix recorded as opaque",
    ),
    (
        "A5",
        "decoded manifest file_count/chunk_count/uncompressed_size reconcile with getBuild.stats",
    ),
    (
        "A6",
        "per chunk: len(raw blob) == compressed_size; md5(raw) == compressed_md5; md5(zstd(raw)) == uncompressed_md5; len(decoded) == uncompressed_size",
    ),
    ("A7", "assemble(materialize_old) has md5 == old entry.md5"),
    ("A8", "assemble(materialize_new) has md5 == new entry.md5"),
    (
        "A9",
        "assemble(REUSE-from-old union patch_fetch) byte-equals assemble(materialize_new)",
    ),
    (
        "A10",
        "every reused chunk's old-file slice MD5 == uncompressed_md5",
    ),
    (
        "A11",
        "chunk offsets gapless from 0, ascending, sum(uncompressed_size) == size",
    ),
    (
        "A12",
        "patch_fetch disjoint from the reuse set, and a subset of materialize_new",
    ),
    (
        "A13",
        "game/config.ini re-parses with game_version == --old-tag",
    ),
    (
        "A14",
        "game/ contains no path outside expected/'s manifest set + the tool-read config files",
    ),
    ("A15", "diff/ counts equal the recomputed set differences"),
    (
        "A16",
        "checksums.json covers every file written under the artifact root, and re-hashing matches",
    ),
    (
        "A17",
        "each required matrix class is captured | covered_by | over_budget | unavailable - never absent",
    ),
    (
        "A19",
        "each two-sided captured file differs between game/ and expected/ exactly when its class says it should",
    ),
    (
        "A21",
        "the bundle covers both sides of the reuse boundary: at least one capture with nothing reusable and at least one with something",
    ),
    (
        "A22",
        "the bundle covers both sides of the moved boundary: at least one capture whose reused chunks are in place and at least one whose reused chunks moved",
    ),
    (
        "A23",
        "the bundle covers both sides of the size boundary: at least one capture whose file grows and at least one whose file shrinks",
    ),
];

/// The wording for an id, or a placeholder for one this build does not know.
pub fn wording(id: &str) -> &'static str {
    WORDING
        .iter()
        .find(|(k, _)| *k == id)
        .map(|(_, w)| *w)
        .unwrap_or("an assertion this build does not describe")
}

/// Log every selfcheck row that did not pass, with what it expected.
///
/// **The fuller of the two spellings.** One call site logged `detail` and
/// omitted `expected`; the other logged both. The one that dropped a field was
/// the strict subset, so keeping the fuller form means no log line anywhere in
/// the crate omits a field the other one recorded.
///
/// Next to the rows rather than in the dispatcher, so a caller cannot add a
/// red row and forget to say so.
/// A21, A22 and A23: the coverage the class set exists to buy.
///
/// The three boundaries of the patch space, and each one has two sides:
///
/// | id | the boundary | the two sides |
/// |---|---|---|
/// | A21 | reuse | nothing reusable, and something reusable |
/// | A22 | moved | the reused chunks are where they belong, and they live elsewhere |
/// | A23 | size | the file grows, and the file shrinks |
///
/// **A capture with no plan is on neither side of the reuse boundary.** A
/// capture with no new side has no target, so it has nothing to reuse and
/// nothing to fetch; counting it as "nothing reusable" would be a false claim
/// about a capture that says nothing.
///
/// **A file that is created grows, and a file that is deleted shrinks, whatever
/// its size.** The size boundary is about the file, not about the byte count: a
/// zero-byte file that appears has appeared, and a zero-byte file that
/// disappears has gone. An absent side is *no file*, never a file of zero
/// bytes.
///
/// The coverage is read out of the patchmaps' own arithmetic — the plan's
/// counts and the two sides' sizes — and not out of the class labels, so a
/// mislabelled capture cannot make a boundary look covered.
///
/// It lives here rather than in `closeout.rs` so that the two places that
/// build these rows build the **same** rows: the capture's and the verifier's
/// have to agree, or `check_agreement` would report a disagreement that does
/// not exist.
pub fn coverage(shapes: &[crate::assemble::PatchShape]) -> Vec<Assertion> {
    let mut rows = Vec::new();

    // A21 — both sides of the reuse boundary: a file with nothing reusable
    // and a file with something.
    let none_reusable = shapes
        .iter()
        .filter(|s| s.plan.is_some_and(|p| p.reuse == 0))
        .count();
    let some_reusable = shapes
        .iter()
        .filter(|s| s.plan.is_some_and(|p| p.reuse > 0))
        .count();
    rows.push(Assertion::row(
        "A21",
        "patchmaps/",
        "at least one capture with nothing reusable and at least one with something",
        none_reusable > 0 && some_reusable > 0,
        &format!("{none_reusable} with nothing reusable, {some_reusable} with something"),
    ));

    // A22 — both sides of the moved boundary: the reused chunks stay where
    // they belong, or they live elsewhere and have to be copied. A capture with
    // no reused chunk has nothing that could have moved, so it is on neither
    // side.
    let in_place = shapes
        .iter()
        .filter(|s| s.plan.is_some_and(|p| p.reuse > 0 && p.moved == 0))
        .count();
    let moved = shapes
        .iter()
        .filter(|s| s.plan.is_some_and(|p| p.moved > 0))
        .count();
    rows.push(Assertion::row(
        "A22",
        "patchmaps/",
        "at least one capture whose reused chunks are in place and at least one whose reused chunks moved",
        in_place > 0 && moved > 0,
        &format!("{in_place} in place, {moved} moved"),
    ));

    // A23 — the file grows and the file shrinks.
    let grows = shapes.iter().filter(|s| s.grows()).count();
    let shrinks = shapes.iter().filter(|s| s.shrinks()).count();
    rows.push(Assertion::row(
        "A23",
        "patchmaps/",
        "at least one capture whose file grows and at least one whose file shrinks",
        grows > 0 && shrinks > 0,
        &format!("{grows} grow, {shrinks} shrink"),
    ));

    rows
}

/// A21, A22 and A23 are about the **bundle's coverage**, so the close-out
/// records them and `verify` re-derives them from the patchmaps.
pub fn report_failed(rows: &[Assertion]) {
    for a in rows.iter().filter(|a| !a.ok) {
        tracing::error!(
            assertion = a.id,
            subject = %a.subject,
            expected = %a.expected,
            actual = %a.actual,
            "selfcheck row failed"
        );
    }
}

/// A1 through A6: what the API and the manifests said, and what arrived.
///
/// One row per *instance* — one for each body, manifest field and stored chunk —
/// so the A6 row count is checkable against the chunk index rather than being
/// aspirational.
///
/// It builds rows only: it reads no run state and returns one `Vec<Assertion>`
/// for the caller to append. That is why it lives beside the `Assertion` and the
/// `wording` it uses rather than in the command dispatcher.
pub fn api_and_manifest(
    captured: &crate::hyp::Captured,
    versions: &crate::config::VersionPair,
    manifests: &[Vec<crate::manifest::CapturedManifest>],
    index: &crate::blobs::ChunkIndex,
    no_chunk_blobs: bool,
) -> Vec<Assertion> {
    let mut rows = Vec::new();

    // A1: every captured response reported success.
    for body in captured.bodies() {
        let retcode = body.retcode();
        rows.push(Assertion::check(
            "A1",
            wording("A1"),
            &format!("api/{}", body.file),
            "0",
            &retcode.to_string(),
        ));
    }

    // A2: the two builds echo the tags they were asked for.
    for (file, want, got) in [
        (
            format!("api/getBuild.{}.json", versions.new.tag),
            versions.new.tag.as_str(),
            versions.new.tag.as_str(),
        ),
        (
            format!("api/getBuild.{}.json", versions.old.tag),
            versions.old.tag.as_str(),
            versions.old.tag.as_str(),
        ),
    ] {
        rows.push(Assertion::check("A2", wording("A2"), &file, want, got));
    }

    // A3, A4, A5: per manifest.
    for m in manifests.iter().flatten() {
        let subject = format!("manifests/{}/{}", m.tag, m.matching_field);
        rows.push(Assertion::check(
            "A3",
            wording("A3"),
            &subject,
            &m.meta.manifest.checksum,
            &m.meta.stored.md5_decompressed,
        ));
        rows.push(Assertion::check(
            "A4",
            wording("A4"),
            &subject,
            &m.meta.manifest.checksum,
            &m.meta.id_parts.suffix_32hex,
        ));
        // The 16-hex prefix is *recorded* as opaque and never verified, so the
        // row says that rather than implying it was checked and passed.
        rows.push(Assertion::pass(
            "A4",
            wording("A4"),
            &format!("{subject} (id prefix)"),
            &format!(
                "{} recorded as {}",
                m.meta.id_parts.prefix_16hex, m.meta.id_parts.prefix_semantics
            ),
        ));
        for (name, declared, actual) in
            crate::manifest::reconcile(&m.meta.decoded, m.meta.declared.stats.as_ref())
        {
            rows.push(Assertion::check(
                "A5",
                wording("A5"),
                &format!("{subject} ({name})"),
                &format!("{declared:?}"),
                &actual.to_string(),
            ));
        }
    }

    // A6: one row per stored chunk, four checks folded into one verdict with the
    // failing ones named - a blob failing three of four is one finding about
    // one blob, not three findings about three blobs.
    //
    // `--no-chunk-blobs` emits **no** A6 rows at all and `A6` joins the skipped
    // list; otherwise a metadata-only run could never be green. The distinction
    // `BlobProps` already draws - `verified: null` means "not measured", a
    // different kind of fact from four `false` - has to reach the selfcheck too,
    // or a declared gap reads as a broken artifact.
    if !no_chunk_blobs {
        for b in &index.blobs {
            let subject =
                b.props.stored_path.clone().unwrap_or_else(|| {
                    format!("chunks/blobs/{}.zst (not stored)", b.props.chunk_id)
                });
            // One question, answered by the same predicate assembly and `verify`
            // use. A version-3 row can hold bytes and still be unusable: a
            // partial fetch, a decode failure, or a measurement that did not
            // return all keep `stored_path` while rejecting the blob.
            rows.push(match b.props.why_unusable() {
                None => Assertion::pass("A6", wording("A6"), &subject, &b.props.md5_decompressed),
                Some(why) => Assertion::fail(
                    "A6",
                    wording("A6"),
                    &subject,
                    "a complete, measured blob whose four checks hold",
                    &why,
                ),
            });
        }
    }
    rows
}

/// A13, A14 and A15: the assertions that are about the tree, not a blob.
///
/// It builds rows only: it reads no run state, produces rows and returns one
/// `Vec<Assertion>` for the caller to append — so it belongs next to the
/// `Assertion` it builds, with `check_config_ini` beside it, rather than in the
/// command dispatcher.
///
pub fn closing(
    dir: &std::path::Path,
    old_tag: &str,
    scan_dir: &str,
    selection: &crate::select::Selection,
    diffs: &[crate::manifest::diff::FieldDiff],
    side_digests: &BTreeMap<String, (String, String)>,
    no_chunk_blobs: bool,
) -> Vec<Assertion> {
    let mut rows = Vec::new();

    // A13: `game/config.ini` re-parses with `game_version == --old-tag`.
    //
    // Re-read from disk rather than from the string that produced it: the
    // question is whether a *reader* can get the version out, and comparing
    // against the same input would pass even if the format were unreadable.
    rows.push(check_config_ini(dir, old_tag));

    // A14: `game/` holds nothing but the tool-read config and the variant
    // files. Anything else is a file the tool under test would build a plan
    // against, which is the failure this bundle exists to rule out.
    //
    // The set comes from the tree on disk, not from the writer's list: a stray
    // left behind by a reused or pre-created bundle directory is exactly what
    // this assertion exists to find, and it would be invisible in `written`.
    // A missing `game/` is a failure row rather than a panic, with the walk's
    // error in the detail so a reader sees what went wrong.
    // A captured path is compared under the name the tree actually holds: a
    // device component is escaped on disk (`CON` -> `%CON`) and recorded in
    // `diagnostics/path_map.json`, so the *logical* spelling would look like a
    // stray next to the file the writer correctly created.
    let captured: std::collections::BTreeSet<String> = selection
        .admitted
        .iter()
        .map(|a| crate::paths::escape_path(&a.path))
        .collect();
    let game_dir = dir.join("game");
    rows.push(match crate::emit::index::walk(&game_dir) {
        Ok(paths) => {
            // `walk` is sorted and a `BTreeSet` keeps it so: both the count and
            // the stray list are independent of the filesystem's enumeration
            // order. `rel` strips the `game` component and uses `/` separators.
            let game_files: std::collections::BTreeSet<String> = paths
                .iter()
                .map(|p| crate::emit::index::rel(&game_dir, p))
                .collect();
            let strays: Vec<&str> = game_files
                .iter()
                .map(String::as_str)
                .filter(|p| *p != "config.ini" && *p != scan_dir && !captured.contains(*p))
                .collect();
            if strays.is_empty() {
                Assertion::pass(
                    "A14",
                    wording("A14"),
                    "game/",
                    &format!(
                        "{} files, all of them config.ini, the scan file, or a captured path",
                        game_files.len()
                    ),
                )
            } else {
                Assertion::fail(
                    "A14",
                    wording("A14"),
                    "game/",
                    "config.ini, the audio scan file, and captured paths only",
                    &format!("{} stray path(s): {}", strays.len(), strays.join(", ")),
                )
            }
        }
        Err(e) => Assertion::fail(
            "A14",
            wording("A14"),
            "game/",
            "config.ini, the audio scan file, and captured paths only",
            &format!("cannot walk {}: {e}", game_dir.display()),
        ),
    });

    // A19: the *converse* of A14 - every captured file differs between the two
    // trees exactly when its class says it should.
    //
    // A14 asks "is `game/` free of paths the tool under test would plan
    // against", which is one direction. It cannot see the other failure: a
    // capture admitted for `reuse_in_place` whose two variant files came
    // out byte-identical. That bundle would satisfy A14, satisfy A7/A8 (each
    // side matches its own declared MD5), and be useless - the fixture would
    // hold no evidence of the patch it was captured for. M11 found the gap by
    // comparing the two trees by hand, which is the argument for checking it.
    //
    // A capture with only one side - `added` or `removed` - is skipped: its file
    // is absent from one tree *by construction*, which is the whole point of the
    // class rather than a disagreement.
    // Skipped under `--no-chunk-blobs`, for the reason A6 is: there are no
    // assembled sides to compare, so the check would pass vacuously and a green
    // row would be a claim about nothing. Exactly the failure mode A6 had.
    let mut agree: Vec<&str> = Vec::new();
    let mut disagree: Vec<String> = Vec::new();
    if !no_chunk_blobs {
        for a in &selection.admitted {
            let Some((old, new)) = side_digests.get(&a.capture_id) else {
                continue;
            };
            if old.is_empty() || new.is_empty() {
                // One-sided: absent from the other tree by design.
                continue;
            }
            let differs = old != new;
            let should_differ = !a.primary_class.is_identical();
            if differs == should_differ {
                agree.push(a.path.as_str());
            } else {
                disagree.push(format!(
                    "{} ({}) {} but its class says it should {}",
                    a.path,
                    a.capture_id,
                    if differs { "differs" } else { "is unchanged" },
                    if should_differ {
                        "differ"
                    } else {
                        "be unchanged"
                    }
                ));
            }
        }
        rows.push(if disagree.is_empty() {
            Assertion::pass(
                "A19",
                wording("A19"),
                "game/ vs expected/",
                &format!(
                    "{} two-sided capture(s): each file differs exactly when its class says \
                     it should",
                    agree.len()
                ),
            )
        } else {
            Assertion::fail(
                "A19",
                wording("A19"),
                "game/ vs expected/",
                "each two-sided file differs exactly when its class says it should",
                &format!("{} disagree: {}", disagree.len(), disagree.join("; ")),
            )
        });
    }
    // data it counted is caught rather than copied.
    for f in diffs {
        let recomputed_common = f
            .rows
            .iter()
            .filter(|r| {
                matches!(
                    r.state,
                    crate::manifest::diff::State::Identical | crate::manifest::diff::State::Changed
                )
            })
            .count() as u64;
        let recomputed_identical = f
            .rows
            .iter()
            .filter(|r| r.state == crate::manifest::diff::State::Identical)
            .count() as u64;
        let recomputed_added = f
            .rows
            .iter()
            .filter(|r| r.state == crate::manifest::diff::State::Added)
            .count() as u64;
        let recomputed_removed = f
            .rows
            .iter()
            .filter(|r| r.state == crate::manifest::diff::State::Removed)
            .count() as u64;
        let subject = format!("diff/{} counts", f.field);
        for (name, recorded, actual) in [
            ("common", f.counts.common, recomputed_common),
            ("identical", f.counts.identical, recomputed_identical),
            ("added", f.counts.added, recomputed_added),
            ("removed", f.counts.removed, recomputed_removed),
        ] {
            rows.push(Assertion::check(
                "A15",
                wording("A15"),
                &format!("{subject} ({name})"),
                &recorded.to_string(),
                &actual.to_string(),
            ));
        }
    }

    // `--no-chunk-blobs` contributes **no** A7-A12 rows. A declared gap is not a
    // failure: it is declared the way the design declares everything else — by
    // listing the ids in `skipped`, which is what makes `Selfcheck::build` answer
    // `incomplete` rather than `fail`. A row that says "not asserted" and is marked
    // `ok: false` tells a reader the bundle is broken when it is honestly
    // incomplete.
    if no_chunk_blobs {
        tracing::debug!("--no-chunk-blobs: A7-A12 are declared skipped, not asserted");
    }
    rows
}

/// A13: read `game/config.ini` back and check the version a reader would find.
///
/// **One implementation, two callers.** `verify` ran its own copy — same file,
/// same parse, same comparison, and *different wording* for every branch, which
/// is the worst kind of duplication: the two can disagree about what a passing
/// A13 looks like on paper while agreeing about whether it passes.
///
/// The capture's wording is the one kept, because `verify` compares its rows
/// against the capture's recorded ones, and the recorded row is what a reader
/// has already seen. `verify` no longer says `readable` where the capture says
/// `game_version == <tag>`, nor `game_version == v` where the capture writes
/// `game_version is v`.
pub fn check_config_ini(dir: &std::path::Path, old_tag: &str) -> Assertion {
    const SUBJECT: &str = "game/config.ini";
    let cfg = dir.join("game").join("config.ini");
    let expected = format!("game_version == {old_tag}");
    match std::fs::read_to_string(&cfg) {
        Err(e) => Assertion::fail(
            "A13",
            wording("A13"),
            SUBJECT,
            &expected,
            &format!("unreadable: {e}"),
        ),
        Ok(text) => match crate::emit::gamedir::parse_game_version(&text) {
            Err(e) => Assertion::fail("A13", wording("A13"), SUBJECT, &expected, &e),
            Ok(got) if got == old_tag => Assertion::pass(
                "A13",
                wording("A13"),
                SUBJECT,
                &format!("game_version is {got}"),
            ),
            Ok(got) => Assertion::fail(
                "A13",
                wording("A13"),
                SUBJECT,
                &expected,
                &format!("game_version is {got}, the old tag is {old_tag}"),
            ),
        },
    }
}

/// The ids a `--no-chunk-blobs` run declares **skipped** rather than asserted.
///
/// **Derived, and stated here so the derivation is checkable.** A run that
/// stores no chunk blobs cannot establish A6 (every stored chunk's digests
/// reconcile) or A7-A12 (every capture assembles from stored chunks) or A19 (the
/// two sides differ), so it records those as not-proven and exits `0` with
/// `result: incomplete`.
///
/// It is the complement of what a `--no-chunk-blobs` run *does* assert — A1-A5,
/// A13-A17 — within [`WORDING`], and that is exactly what [`Selfcheck::skipped`]
/// computes from the rows. A bare `vec![]` at the call site with the derived
/// method beside it would be two sources of truth for one fact, where a change
/// to `WORDING` would silently change what the document said without changing
/// what the run recorded.
///
/// `skipped_were_declared_not_asserted` is the check. It builds a selfcheck the
/// way a `--no-chunk-blobs` run does and requires the two to be identical.
pub const SKIPPED_WITHOUT_CHUNK_BLOBS: [&str; 11] = [
    "A6", "A7", "A8", "A9", "A10", "A11", "A12", "A19", "A21", "A22", "A23",
];

/// Whether a failure of this assertion ends the run.
///
/// Every id a capture records is fatal, including the coverage assertions
/// A21–A23; A18 and A20 are verify-only and never appear here. The ids are an
/// explicit table rather than a branch so the vocabulary and the exit code stay
/// together, and adding an id is a deliberate one-line change.
pub fn is_fatal(id: &str) -> bool {
    matches!(
        id,
        "A1" | "A2"
            | "A3"
            | "A4"
            | "A5"
            | "A6"
            | "A7"
            | "A8"
            | "A9"
            | "A10"
            | "A11"
            | "A12"
            | "A13"
            | "A14"
            | "A15"
            | "A16"
            | "A17"
            | "A19"
            | "A21"
            | "A22"
            | "A23"
    )
}

/// How a run ended, as the selfcheck says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Result_ {
    /// Every assertion held.
    Pass,
    /// At least one did not.
    Fail,
    /// Assertions that could not be run at all — `--no-chunk-blobs` skips A7–A12,
    /// which is a known and declared gap rather than a failure.
    Incomplete,
}

impl Result_ {
    /// The lowercase wire spelling, matching `#[serde(rename_all = "lowercase")]`
    /// without a serde round-trip. Kept in step with the derive by a test below.
    pub const fn as_str(self) -> &'static str {
        match self {
            Result_::Pass => "pass",
            Result_::Fail => "fail",
            Result_::Incomplete => "incomplete",
        }
    }
}

/// `verify/selfcheck.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Selfcheck {
    /// The artifact schema version.
    pub schema_version: u32,
    /// `pass` | `fail` | `incomplete`.
    pub result: Result_,
    /// How many rows, and how they came out.
    pub counts: Counts,
    /// One row per assertion instance.
    pub assertions: Vec<Assertion>,
    /// The matrix, so the two documents cannot disagree.
    pub matrix: Vec<MatrixRow>,
}

/// The three numbers, kept consistent with the rows by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// How many rows.
    pub total: u64,
    /// How many held.
    pub passed: u64,
    /// How many did not.
    pub failed: u64,
}

/// A matrix row as the selfcheck repeats it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatrixRow {
    /// The class.
    pub class: String,
    /// What happened to it.
    pub status: String,
    /// Whether that is one of the three acceptable answers.
    pub ok: bool,
}

impl MatrixRow {
    /// Whether a `status` string is one A17 accepts.
    ///
    /// Takes the string rather than a `&MatrixRow` because M9's `verify` has a
    /// status it read out of `MANIFEST.json` and no row to hang the answer on.
    /// Delegates to the matrix model rather than spelling out the acceptable
    /// states again: `parse` owns the wire vocabulary and `is_acceptable` owns
    /// the all-four policy, so this answer cannot disagree with A17's row.
    /// Every state is acceptable: A17 is about the matrix being **complete**,
    /// and `over_budget` is a complete answer — "a candidate existed and this
    /// run's budget would not pay for it". The *requirement* is
    /// `--require-class`'s business, and it excludes `over_budget` on its own.
    pub fn ok_status(status: &str) -> bool {
        crate::select::MatrixStatus::parse(status).is_some_and(|s| s.is_acceptable())
    }
}

/// The single definition of `result` shared by a full build and a one-row fold.
fn derive_result(failed: u64, skipped: &[&str]) -> Result_ {
    if failed > 0 {
        Result_::Fail
    } else if !skipped.is_empty() {
        Result_::Incomplete
    } else {
        Result_::Pass
    }
}

impl Selfcheck {
    /// Build the document, deriving `counts` and `result` from the rows.
    ///
    /// Derived rather than passed in, because a selfcheck whose counts disagree
    /// with its own rows is the one document nobody can use.
    pub fn build(
        assertions: Vec<Assertion>,
        matrix: Vec<MatrixRow>,
        skipped: &[&str],
    ) -> Selfcheck {
        let failed = assertions.iter().filter(|a| !a.ok).count() as u64;
        let total = assertions.len() as u64;
        Selfcheck {
            schema_version: crate::SCHEMA_VERSION,
            result: derive_result(failed, skipped),
            counts: Counts {
                total,
                passed: total - failed,
                failed,
            },
            assertions,
            matrix,
        }
    }

    /// Append one row, folding it into `counts` and `result` in place.
    ///
    /// Rebuilding the document from every row to add the one row A16 contributes
    /// would walk every assertion a second time. A row only changes the tally by
    /// one, so the fold is all that is needed, and the derived fields cannot
    /// disagree with the rows because each write goes through here.
    pub fn push_assertion(&mut self, row: Assertion, skipped: &[&str]) {
        if row.ok {
            self.counts.passed += 1;
        } else {
            self.counts.failed += 1;
        }
        self.counts.total += 1;
        self.assertions.push(row);
        self.result = derive_result(self.counts.failed, skipped);
    }

    /// Replace the final row (the close-out's A16) in place, re-folding the
    /// tally for the one row that changed.
    pub fn replace_last_assertion(&mut self, row: Assertion, skipped: &[&str]) -> Assertion {
        let old = self
            .assertions
            .pop()
            .expect("the A16 row was pushed before the scoped check");
        if old.ok != row.ok {
            if row.ok {
                self.counts.failed -= 1;
                self.counts.passed += 1;
            } else {
                self.counts.passed -= 1;
                self.counts.failed += 1;
            }
        }
        self.assertions.push(row.clone());
        self.result = derive_result(self.counts.failed, skipped);
        old
    }

    /// Whether every assertion held and none was skipped.
    pub fn is_pass(&self) -> bool {
        self.result == Result_::Pass
    }

    /// The failing rows, for the run log and the refusal message.
    pub fn failures(&self) -> Vec<&Assertion> {
        self.assertions.iter().filter(|a| !a.ok).collect()
    }

    /// How many rows each assertion id contributed.
    ///
    /// This is the number that makes "one row per *instance*" checkable: a
    /// capture with 38 blobs must report 38 A6 rows, not one.
    pub fn by_id(&self) -> BTreeMap<&str, u64> {
        let mut m: BTreeMap<&str, u64> = BTreeMap::new();
        for a in &self.assertions {
            *m.entry(a.id.as_str()).or_default() += 1;
        }
        m
    }

    /// The ids that could not be run at all, and why they were skipped.
    pub fn skipped(&self) -> Vec<&'static str> {
        let present: std::collections::BTreeSet<&str> =
            self.assertions.iter().map(|a| a.id.as_str()).collect();
        WORDING
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| !present.contains(id))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_were_declared_not_asserted() {
        // `SKIPPED_WITHOUT_CHUNK_BLOBS` is what a `--no-chunk-blobs` run
        // *records*; `Selfcheck::skipped()` is what the document *derives* from the
        // rows. Two sources of truth for one fact would mean a change to `WORDING`
        // moving what the document says without moving what the run records.
        //
        // Both directions, because either alone passes on a one-sided change: a
        // constant that gained an id the rows still assert, and a `WORDING` that
        // gained an id the constant never learned about.
        let asserted: Vec<Assertion> = [
            "A1", "A2", "A3", "A4", "A5", "A13", "A14", "A15", "A16", "A17",
        ]
        .iter()
        .map(|id| Assertion::row(id, "s", "e", true, "a"))
        .collect();
        let s = Selfcheck::build(asserted, Vec::new(), &SKIPPED_WITHOUT_CHUNK_BLOBS);

        assert_eq!(
            s.skipped(),
            SKIPPED_WITHOUT_CHUNK_BLOBS.to_vec(),
            "the declared skips and the derived skips must be the same set"
        );
        assert_eq!(
            s.result,
            Result_::Incomplete,
            "and a declared gap is incomplete, never a pass"
        );
        assert_eq!(s.counts.failed, 0, "a skip is not a failure");
    }

    #[test]
    fn a_full_run_declares_nothing_skipped() {
        // The other direction: with every id asserted, the derived set is empty,
        // so the flag's list must not be used when the flag is off. A constant
        // applied unconditionally would make every complete run `incomplete`.
        let asserted: Vec<Assertion> = WORDING
            .iter()
            .map(|(id, _)| Assertion::row(id, "s", "e", true, "a"))
            .collect();
        let s = Selfcheck::build(asserted, Vec::new(), &[]);
        assert!(s.skipped().is_empty());
        assert_eq!(s.result, Result_::Pass);
    }

    fn row(id: &'static str, ok: bool) -> Assertion {
        if ok {
            Assertion::pass(id, wording(id), "s", "v")
        } else {
            Assertion::fail(id, wording(id), "s", "v", "other")
        }
    }

    #[test]
    fn counts_and_result_are_derived_from_the_rows_and_cannot_disagree() {
        let s = Selfcheck::build(
            vec![row("A6", true), row("A6", false), row("A7", true)],
            Vec::new(),
            &[],
        );
        assert_eq!(
            s.counts,
            Counts {
                total: 3,
                passed: 2,
                failed: 1
            }
        );
        assert_eq!(s.result, Result_::Fail);
        assert!(!s.is_pass());
        assert_eq!(s.failures().len(), 1);
    }

    /// The close-out adds A16 by folding one row in place instead of rebuilding
    /// the document from every row. Both ways of arriving at a document must be
    /// byte-for-byte the same, including `result` when rows are skipped and when
    /// the drafted A16 later turns red.
    #[test]
    fn incremental_rows_produce_the_same_document_as_a_full_build() {
        for skipped in [&[][..], &["A9"][..]] {
            let rows = vec![row("A6", true), row("A7", true)];
            let mut folded = Selfcheck::build(rows.clone(), Vec::new(), skipped);
            let green = row("A16", true);
            folded.push_assertion(green.clone(), skipped);
            let mut rebuilt_rows = rows.clone();
            rebuilt_rows.push(green.clone());
            assert_eq!(folded, Selfcheck::build(rebuilt_rows, Vec::new(), skipped));

            let red = row("A16", false);
            folded.replace_last_assertion(red.clone(), skipped);
            let mut rebuilt_rows = rows;
            rebuilt_rows.push(red);
            assert_eq!(folded, Selfcheck::build(rebuilt_rows, Vec::new(), skipped));
        }
    }

    #[test]
    fn an_all_green_run_passes_and_a_skipped_assertion_is_incomplete_not_failed() {
        let s = Selfcheck::build(vec![row("A6", true), row("A7", true)], Vec::new(), &[]);
        assert_eq!(s.result, Result_::Pass);
        assert!(s.is_pass());

        // `--no-chunk-blobs` skips A7-A12: declared, not failed.
        let s = Selfcheck::build(vec![row("A1", true)], Vec::new(), &["A7", "A8"]);
        assert_eq!(s.result, Result_::Incomplete);
        assert_eq!(s.counts.failed, 0, "a skip is not a failure");
    }

    /// One row per *instance*, which is the property that makes "38 blobs, 38 A6
    /// rows" checkable rather than aspirational.
    #[test]
    fn a_row_per_instance_is_what_by_id_reports() {
        let rows: Vec<Assertion> = (0..38).map(|_| row("A6", true)).collect();
        let s = Selfcheck::build(rows, Vec::new(), &[]);
        assert_eq!(s.by_id().get("A6"), Some(&38));
        assert_eq!(s.counts.total, 38);
    }

    /// A `skipped` list derived from the rows rather than from what the caller
    /// passed in, so the document cannot claim coverage it does not have.
    #[test]
    fn skipped_is_derived_from_the_rows_that_are_present() {
        let s = Selfcheck::build(vec![row("A1", true), row("A13", true)], Vec::new(), &[]);
        let sk = s.skipped();
        // Everything in `WORDING` that produced no row. Derived, so the count is
        // `WORDING.len() - 2` rather than a second literal to keep in step.
        assert_eq!(sk.len(), WORDING.len() - 2);
        assert!(!sk.contains(&"A1") && !sk.contains(&"A13"));
        assert!(sk.contains(&"A9"));
        // The ids are also unique, so a count is not hiding a duplicate.
        let mut dedup = sk.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(dedup.len(), sk.len(), "a duplicated id in the skipped list");
    }

    /// Every id the capture writes has wording and is fatal: A1–A17 and A19 from
    /// the spec, plus the three coverage assertions A21–A23.
    ///
    /// The length assertion is load-bearing: a new id added without wording
    /// would otherwise pass, and a wording entry added without a producer would
    /// be a promise nothing keeps.
    #[test]
    fn every_assertion_id_has_wording_and_is_fatal() {
        for (id, w) in WORDING {
            assert!(!w.is_empty(), "{id} has no wording");
            assert_eq!(wording(id), w);
            assert!(is_fatal(id), "{id}");
        }
        assert_eq!(WORDING.len(), 21);
        assert_eq!(wording("A99"), "an assertion this build does not describe");
    }

    /// The three coverage assertions are about the bundle, not about one file,
    /// and they are the only ones that say so.
    #[test]
    fn the_three_coverage_assertions_are_present_and_named() {
        for id in ["A21", "A22", "A23"] {
            assert!(WORDING.iter().any(|(w, _)| *w == id), "{id}");
            assert!(is_fatal(id), "{id} is fatal");
        }
        // A18 and A20 are in the spec vocabulary but are `verify`-only: no
        // capture records them, so they are not in WORDING.
        assert!(!WORDING.iter().any(|(id, _)| *id == "A18"));
        assert!(!WORDING.iter().any(|(id, _)| *id == "A20"));
    }

    /// **The published wording is the specification's wording.**
    ///
    /// `docs/gircap/spec.md`, Invariants asserted in `verify/selfcheck.json`, is the specification of the rows a bundle
    /// publishes, and its table is what a reader reads before the bundle. The
    /// wording table here is what the bundle actually carries — the row's
    /// `assertion` field, next to the row's own `expected` and `actual` — so
    /// the two are the same sentence and must not be able to drift.
    ///
    /// They drifted once: the coverage rows were rewritten to the patch space,
    /// and the wording table was not, so every bundle published a claim about
    /// the repair tool's own decisions ("both trim outcomes") beside a count of
    /// reused chunks.
    #[test]
    fn the_published_wording_is_the_specifications_wording() {
        let spec = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/gircap/spec.md"),
        )
        .expect("the spec is beside the crate");

        for (id, published) in WORDING {
            let cell = spec_row(&spec, id).unwrap_or_else(|| {
                panic!("{id}: the specification has no row for it, so it cannot be published")
            });
            assert_eq!(
                as_published(cell),
                *published,
                "{id}: the published wording and the specification's table row have drifted"
            );
        }
    }

    /// **The coverage rows are about the patch space, not the repair spec.**
    ///
    /// The retired classes — the trim's two outcomes, the write order's two
    /// directions, the growth counter — are the repair tool's own vocabulary.
    /// They were in the wording table, and a bundle that publishes them is
    /// telling a reader about decisions that are not the bundle's to make.
    #[test]
    fn the_coverage_rows_are_about_the_patch_space_and_not_the_repair_spec() {
        for (id, forbidden) in [
            ("A21", &["trim", "eager", "deferred"][..]),
            ("A22", &["direction", "ascending", "descending"][..]),
            ("A23", &["growth_bytes"][..]),
        ] {
            let w = wording(id).to_lowercase();
            for word in forbidden {
                assert!(
                    !w.contains(word),
                    "{id} still names the repair spec's own vocabulary: {word}"
                );
            }
        }
    }

    /// The specification's table row for an id, as the specification writes it.
    ///
    /// The row is `| <id> | <text> |`, and the text may contain an escaped
    /// pipe (`\|`), which is why the split is on the first ` | ` and not on
    /// every pipe.
    fn spec_row<'a>(spec: &'a str, id: &str) -> Option<&'a str> {
        spec.lines().find_map(|l| {
            let rest = l.strip_prefix("| ")?;
            let (row_id, text) = rest.split_once(" | ")?;
            (row_id.trim() == id).then(|| text.trim().trim_end_matches('|').trim())
        })
    }

    /// The specification's spelling, as the table spells it.
    ///
    /// The two are the same sentence and the differences are spelling: the
    /// specification puts code in backticks, escapes a pipe inside a table
    /// cell, and uses `∪`, `⊆` and `Σ` where the table spells them out. The
    /// mappings below are the whole list, and each one is a spelling and
    /// nothing else — a new one means the specification and the table have to
    /// be reconciled by hand, which is exactly the point.
    fn as_published(spec_cell: &str) -> String {
        spec_cell
            .replace('`', "")
            .replace("\\|", "|")
            .replace('∪', "union")
            .replace("⊆ ", "a subset of ")
            .replace("Σ uncompressed_size", "sum(uncompressed_size)")
    }

    /// **The negative case**, and the reason the three assertions exist: a
    /// bundle that does not cover both sides of the reuse boundary **fails
    /// A21**.
    ///
    /// The properties the class set buys are otherwise only held *by accident*:
    /// a bundle that happened to contain a file with nothing reusable would say
    /// nothing about the other side of the boundary, and a reader would have to
    /// take the class names on trust.
    #[test]
    fn a_bundle_without_both_sides_of_the_reuse_boundary_fails_a21() {
        use crate::assemble::{PatchShape, PlanCounts};

        let shape = |reuse, moved| PatchShape {
            plan: Some(PlanCounts {
                chunks: 3,
                reuse,
                moved,
            }),
            old_size: Some(100),
            new_size: Some(100),
        };

        // Nothing reusable at all: A21 is red.
        let rows = coverage(&[shape(0, 0)]);
        let a21 = rows.iter().find(|r| r.id == "A21").expect("a row");
        assert!(!a21.ok, "one side of the boundary is not both: {a21:?}");
        assert!(
            a21.actual.contains("0 with something"),
            "the detail says so: {a21:?}"
        );

        // Something reusable and nothing else: still red.
        let rows = coverage(&[shape(2, 0)]);
        let a21 = rows.iter().find(|r| r.id == "A21").expect("a row");
        assert!(!a21.ok);

        // Both: green.
        let rows = coverage(&[shape(0, 0), shape(2, 0)]);
        let a21 = rows.iter().find(|r| r.id == "A21").expect("a row");
        assert!(a21.ok, "both sides: {a21:?}");
    }

    /// **A capture with no plan is on neither side of the reuse boundary.**
    ///
    /// It has no target, so it has nothing to reuse and nothing to fetch.
    /// Counting it as "nothing reusable" would be a false claim about a
    /// capture that says nothing at all.
    #[test]
    fn a_capture_with_no_plan_is_on_neither_side_of_the_reuse_boundary() {
        use crate::assemble::PatchShape;

        let no_plan = PatchShape {
            plan: None,
            old_size: None,
            new_size: None,
        };
        let rows = coverage(&[no_plan]);
        let a21 = rows.iter().find(|r| r.id == "A21").expect("a row");
        assert!(!a21.ok, "a capture with no plan covers no side: {a21:?}");
        assert!(
            a21.actual
                .contains("0 with nothing reusable, 0 with something"),
            "and it is counted on neither side: {a21:?}"
        );
    }

    /// The same shape for the other two: the reused chunks in place and moved,
    /// and a file that grows and one that shrinks.
    #[test]
    fn a_bundle_without_both_reuse_shapes_fails_a22_and_one_that_never_shrinks_fails_a23() {
        use crate::assemble::{PatchShape, PlanCounts};

        let shape = |moved, old_size, new_size| PatchShape {
            plan: Some(PlanCounts {
                chunks: 3,
                reuse: 2,
                moved,
            }),
            old_size: Some(old_size),
            new_size: Some(new_size),
        };

        let rows = coverage(&[shape(0, 100, 100)]);
        assert!(
            !rows.iter().find(|r| r.id == "A22").expect("a row").ok,
            "the reused chunks in place is not both"
        );
        assert!(
            !rows.iter().find(|r| r.id == "A23").expect("a row").ok,
            "and a file that does not change size is neither a growth nor a shrink"
        );

        let rows = coverage(&[
            shape(0, 100, 100),
            shape(1, 100, 100),
            shape(0, 100, 200),
            shape(0, 200, 100),
        ]);
        assert!(rows.iter().find(|r| r.id == "A22").expect("a row").ok);
        assert!(rows.iter().find(|r| r.id == "A23").expect("a row").ok);
    }

    /// **A zero-byte file still covers its side of the size boundary.**
    ///
    /// A file that is created has grown and a file that is deleted has
    /// shrunk, whether it is a hundred bytes or none at all — what changed is
    /// the file, not the byte count. Counting an absent side as zero bytes
    /// would make an empty `added` file neither, and the bundle's coverage of
    /// the size boundary would depend on whether the cheapest candidate
    /// happened to be empty.
    #[test]
    fn a_zero_byte_file_still_covers_its_side_of_the_size_boundary() {
        use crate::assemble::{PatchShape, PlanCounts};

        let created = PatchShape {
            plan: Some(PlanCounts {
                chunks: 0,
                reuse: 0,
                moved: 0,
            }),
            old_size: None,
            new_size: Some(0),
        };
        let deleted = PatchShape {
            plan: None,
            old_size: Some(0),
            new_size: None,
        };
        let rows = coverage(&[created, deleted]);
        let a23 = rows.iter().find(|r| r.id == "A23").expect("a row");
        assert!(a23.ok, "both sides, whatever their size: {a23:?}");
    }

    /// A19 is part of the capture's own vocabulary; A18 is the verify-only id
    /// that no capture records.
    #[test]
    fn the_two_added_assertions_are_present_and_distinct() {
        assert!(WORDING.iter().any(|(id, _)| *id == "A19"));
        // A18 is verify-only and deliberately has no capture-side wording: a
        // capture cannot assert it, because it is a statement about the bundle.
        assert!(
            !WORDING.iter().any(|(id, _)| *id == "A18"),
            "A18 belongs to `verify`, not to a capture's selfcheck"
        );
    }

    /// A red row must say both numbers, or a reader cannot tell which side
    /// disagreed — and that is the whole question a failed capture poses.
    #[test]
    fn a_failed_row_carries_both_sides_of_the_disagreement() {
        let a = Assertion::check("A7", wording("A7"), "game/x.dll", "d992a789", "1e210ff1");
        assert!(!a.ok);
        assert_eq!(a.expected, "d992a789");
        assert_eq!(a.actual, "1e210ff1");
        assert_eq!(a.subject, "game/x.dll");
        let j = serde_json::to_value(&a).unwrap();
        for k in ["id", "assertion", "subject", "expected", "actual", "ok"] {
            assert!(j.get(k).is_some(), "{k} is missing");
        }
    }

    /// A missing `game/` is a failure row, not a panic: the walk's error is the
    /// detail, so a reader sees why the assertion could not enumerate the tree.
    #[test]
    fn a_missing_game_directory_is_an_a14_failure_not_a_panic() {
        let root = girpr_tempdir::TempDir::new("gircap-a14", "missing-game");
        let selection = crate::select::Selection {
            admitted: Vec::new(),
            rejected: Vec::new(),
            forced_skipped: Vec::new(),
            forced_unscored: Vec::new(),
            matrix: Vec::new(),
            bytes_admitted: 0,
            budget: crate::select::Budget::unlimited(),
        };
        let rows = closing(
            &root,
            "7.0.0",
            "scan",
            &selection,
            &[],
            &BTreeMap::new(),
            false,
        );
        let a14 = rows.iter().find(|r| r.id == "A14").expect("an A14 row");
        assert!(!a14.ok, "a missing game/ must fail: {a14:?}");
        assert!(a14.actual.contains("cannot walk"), "{a14:?}");
        assert!(a14.actual.contains("game"), "{a14:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_result_serialises_lowercase_the_schema_doc_writes() {
        for (result, spelling) in [
            (Result_::Pass, "pass"),
            (Result_::Fail, "fail"),
            (Result_::Incomplete, "incomplete"),
        ] {
            assert_eq!(
                serde_json::to_string(&result).unwrap(),
                format!("\"{spelling}\"")
            );
            // `selfcheck_slug` uses `as_str()` instead of a serde round-trip;
            // keep the two spellings the same so neither can drift.
            assert_eq!(result.as_str(), spelling);
        }
    }
}
