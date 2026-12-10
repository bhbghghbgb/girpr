//! The close-out: the four documents that can only be written once the tree is
//! finished.
//!
//! It owns the one piece of the run with a real ordering constraint and the one
//! piece with a two-pass fixpoint, so it lives here rather than in the middle of
//! the function that decides what a capture *does*.
//!
//! # Why this is a module and not three more `emit::` functions
//!
//! Every function here was already a function, and all of them could already be
//! called in the wrong order. The ordering is not a detail of any single call:
//!
//! ```text
//!   rows ──► selfcheck.json ──► A16 ──┐
//!           MANIFEST.json               │  checksums.json must cover
//!           README.md                   │  selfcheck.json, so it can
//!           checksums.json ◄────────────┘  only be written after A16 is known
//! ```
//!
//! `checksums.json` has to cover `selfcheck.json`; A16 asks whether
//! `checksums.json` covers everything; so A16's row changes `selfcheck.json`,
//! which invalidates `checksums.json`. [`close`] owns that loop. Split across
//! callers it would be four `emit::` calls in the right order, which is the same
//! thing said more weakly.
//!
//! The row is drafted from the file count the published document will carry,
//! so all four documents are rendered once. Two **digest passes** settle A16:
//! the first reuses the digests already taken for `MANIFEST.json` and is proved
//! by a full [`index::Checksums::a16`] re-read; the second publishes
//! `checksums.json`, reusing those digests and re-hashing the two documents
//! A16's row describes.
//! [`index::Checksums::a16_scoped`] checks the published document by membership
//! plus those two re-hashes, so no second full re-hash is needed. A disagreement
//! rewrites only the A16 row and its two dependent documents.

use std::collections::BTreeMap;
use std::path::Path;

use crate::failure::{Failure, apierr, assertion, write_err};
use crate::http::ApiError;

use super::index;
use super::selfcheck::{Assertion, Selfcheck};

/// The two documents whose bytes A16's row depends on. Named once so the reuse
/// pass and the scoped check of the published document cannot name different
/// files — and so the A16 row can state the same scope it was checked under.
/// On the ordinary path they are written once, before the draft row is proved;
/// only a failed check rewrites them.
const REWRITTEN_AFTER_A16: &[&str] = &["verify/selfcheck.json", "README.md"];

/// Everything the close-out needs from the run.
///
/// `rows` is owned and the rest is borrowed, because the close-out is the last
/// thing that runs: nothing after it wants these, so nothing has to outlive it.
pub struct CloseoutInput<'a> {
    /// The artifact root. Everything below is written under it.
    pub dir: &'a Path,
    /// The rows the assembly phases produced. A13-A17 are appended here.
    pub rows: Vec<Assertion>,
    /// How to build `MANIFEST.json`, including the file listing.
    pub manifest: index::ManifestInput<'a>,
    /// The `--old-tag` A13 checks `config.ini` against.
    pub old_tag: &'a str,
    /// The `scan/` file A14 reads.
    pub scan_dir: &'a str,
    /// The selection, for A14's "nothing but" check.
    pub selection: &'a crate::select::Selection,
    /// The diffs, for A15.
    pub diffs: &'a [crate::manifest::diff::FieldDiff],
    /// Per-capture `(old, new)` whole-file digests, for A19.
    pub side_digests: &'a BTreeMap<String, (String, String)>,
    /// Every artifact-relative path the run wrote, in write order.
    ///
    /// Appended to as each document lands so the close-out can report what it
    /// wrote. A14 reads the tree itself now, so this list no longer feeds that
    /// assertion — only the count of documents written.
    pub written: Vec<String>,
    /// The patch shape of each capture, for A21-A23.
    pub shapes: &'a [crate::assemble::PatchShape],
    /// `--no-chunk-blobs`, which declares A6-A12, A19 and A21-A23 skipped
    /// rather than asserted.
    pub no_chunk_blobs: bool,
}

/// What the close-out produced.
pub struct Closed {
    /// `MANIFEST.json`, as written.
    pub manifest: index::Manifest,
    /// `verify/checksums.json`, as finally published. Normally the second
    /// pass's document; if the scoped check found a late discrepancy, the
    /// republished one.
    pub checksums: index::Checksums,
    /// `verify/selfcheck.json`, final.
    pub selfcheck: Selfcheck,
    /// The documents written, in the order they were written.
    pub written: Vec<String>,
    /// How many rows the run had when the close-out received them — the
    /// `assembly_selfcheck_rows` the summary reports.
    ///
    /// Returned rather than kept, because the vector that produced it is moved
    /// into [`Selfcheck::build`] and the count is the only part the caller still
    /// wants.
    pub assembly_rows: u64,
    /// The failure this bundle's own rows earn, if any.
    ///
    /// **Returned rather than raised, deliberately.** By the time this is known
    /// the bundle is complete and internally consistent, and the caller has not
    /// yet built the run's summary - which is where the numbers about the *run*
    /// live, as opposed to the numbers about the artifact that are in the
    /// bundle. Raising here would discard the run's own account of itself at
    /// exactly the moment it became interesting.
    ///
    /// So `close` reports and `capture` decides, after the summary exists: the
    /// summary is attached to the failure and both are printed. See
    /// [`crate::failure::Failure::preceded_by`].
    pub fatal: Option<Failure>,
}

/// Write `selfcheck.json`, `MANIFEST.json`, `README.md` and `checksums.json`,
/// and settle A16.
///
/// The order is load-bearing and is the only ordering that makes each document
/// complete:
///
/// - A13-A17 first, because they are about the tree that now exists;
/// - then `selfcheck.json`, `MANIFEST.json` and `README.md`, which are about
///   each other;
/// - then `checksums.json` last, because it must cover all of them.
///
/// **A16 is the one that cannot be settled in that order.** It asks whether
/// `checksums.json` covers everything, and `checksums.json` does not exist yet.
/// Its row is therefore drafted before the writes, from the count the published
/// document will carry, and proved by two passes *over the bytes*: a reusing
/// scan in memory whose every digest is then independently re-hashed, and the
/// published scan that reuses them. Both passes converge exactly — the second
/// records what is on disk, so a third full pass would find nothing new, which
/// is what `two_passes_converge` proves as a test. A further write happens only
/// when the scoped check finds a late discrepancy and the drafted row must be
/// replaced; on the ordinary path each document is written once.
///
/// Both passes are **unconditional.** A guard such as
/// `if !selfcheck.by_id().contains_key("A16")` could never be false: A16 is
/// pushed into `rows` before the first build. A conditional that always fires is
/// worse than none — it reads as "this might converge in one pass", and the
/// comments above the pair are what actually guarantee it.
pub fn close(mut i: CloseoutInput<'_>) -> Result<Closed, Failure> {
    // The run's decompression ceiling bounds every gzip digest below, the
    // same value the zstd decodes were bounded by — and the value
    // `MANIFEST.json` records, so a verifier reproduces the same bound.
    let ceiling = i.manifest.max_decompressed_bytes;
    let mut written = std::mem::take(&mut i.written);
    // A13-A15: about the tree that just exists. A16 and A17 are added below,
    // because both are about documents that do not exist yet.
    i.rows.extend(super::selfcheck::closing(
        i.dir,
        i.old_tag,
        i.scan_dir,
        i.selection,
        i.diffs,
        i.side_digests,
        i.no_chunk_blobs,
    ));
    // A21-A23: the bundle's coverage. They are about the patchmaps, and the
    // patchmaps are written, so they are settled here with the rest of the
    // closing rows.
    if !i.no_chunk_blobs {
        i.rows.extend(super::selfcheck::coverage(i.shapes));
    }
    super::selfcheck::report_failed(&i.rows);

    // The close-out's **one** full-tree digest pass. A second, independent walk
    // that re-implemented `Checksums::scan`'s walk and inlined its `encoding_of`
    // would teach `MANIFEST.json` one encoding while `checksums.json` learned
    // another.
    //
    // It runs *before* `build_manifest` rather than after. Nothing between here
    // and the call writes to the tree, so the pass sees the same bytes it
    // always did — but the manifest is now built whole, instead of being handed
    // back with an empty `files[]` for two later statements to fill in.
    let listed = super::write_manifest_files(i.dir, ceiling).map_err(|e| write_err(i.dir, e))?;
    let manifest = index::build_manifest(&i.manifest, &listed)
        .map_err(|e| apierr("build MANIFEST.json", &ApiError::shape("manifest", e)))?;

    // A17 is about the matrix this document carries, so it is settled here and
    // appended to the rows the rest of the close-out will write.
    let (a17_ok, a17_detail) = manifest.a17();
    i.rows.push(Assertion::row(
        "A17",
        "MANIFEST.json matrix",
        "every class captured | covered_by | over_budget | unavailable",
        a17_ok,
        &a17_detail,
    ));

    // A6 joins A7-A12 here: with no blobs there is nothing to measure, nothing
    // to assemble and nothing to prove. A declared gap is `incomplete`, not
    // `fail`. The list is `selfcheck::SKIPPED_WITHOUT_CHUNK_BLOBS` rather than a
    // literal, and `skipped_were_declared_not_asserted` is what keeps it equal
    // to what the document derives from the rows.
    let skipped: Vec<&str> = if i.no_chunk_blobs {
        super::selfcheck::SKIPPED_WITHOUT_CHUNK_BLOBS.to_vec()
    } else {
        Vec::new()
    };
    let matrix_rows: Vec<super::selfcheck::MatrixRow> = manifest
        .matrix
        .iter()
        .map(|m| super::selfcheck::MatrixRow {
            class: m.class.clone(),
            status: m.status.clone(),
            // One definition of "an acceptable state", not a second copy of the
            // literal: the A17 row and the selfcheck's matrix row must not be
            // able to disagree about what `ok` means.
            ok: super::selfcheck::MatrixRow::ok_status(&m.status),
        })
        .collect();

    // Counted here because the vector is **moved** below. A `rows.clone()` for
    // one `usize` would be a deep copy of every assertion id, subject, expected
    // and actual string.
    let assembly_rows = i.rows.len() as u64;

    // A16's row is drafted before any close-out document is written. Its scope
    // is the *published* document's, not the first scan's "every digest
    // re-hashed", and the only number in it is the file count: `listed` was
    // taken before these three documents existed, so adding the ones that are
    // new gives the count the published checksums will carry. The row's verdict
    // is drafted green and proved below; a failure rewrites just this row.
    let closeout_docs = ["MANIFEST.json", "README.md", "verify/selfcheck.json"];
    let predicted_files = listed.len() as u64
        + closeout_docs
            .iter()
            .filter(|p| !listed.iter().any(|e| e.path == **p))
            .count() as u64;
    let written_detail = index::scoped_pass_detail(predicted_files, REWRITTEN_AFTER_A16);
    i.rows.push(Assertion::row(
        "A16",
        "verify/checksums.json",
        "covers every file under the artifact root, and re-hashing matches",
        true,
        &written_detail,
    ));
    // One render of each document on the ordinary path. Previously the row was
    // appended after the first write, so every assertion in `selfcheck.json`
    // and every line of `README.md` was rendered and written a second time
    // just to move one row and its tally.
    let mut selfcheck = Selfcheck::build(i.rows, matrix_rows, &skipped);
    super::write_selfcheck(i.dir, &selfcheck).map_err(|e| write_err(i.dir, e))?;
    written.push(super::write_manifest(i.dir, &manifest).map_err(|e| write_err(i.dir, e))?);
    written
        .push(super::write_readme(i.dir, &manifest, &selfcheck).map_err(|e| write_err(i.dir, e))?);

    // One listing of the tree after the three documents land, carried into the
    // scans below. Nothing writes between here and the published checksums, so
    // the first scan, A16's membership check and the second scan can all use it
    // instead of re-walking an unchanged tree. The digests are still read from
    // disk: carrying the listing skips a `read_dir`, not a hash.
    let paths = index::WalkedPaths::walk(i.dir).map_err(|e| write_err(i.dir, e))?;

    // First pass, in memory rather than written. The digest scan taken above
    // for `MANIFEST.json` already covered every file that has not changed since;
    // this scan reuses those digests and hashes only the documents just written.
    // The independent half of A16 then re-reads every listed file from disk and
    // compares; folding that re-hash into the scan would be a tautology. It
    // establishes the transitive coverage the scoped check below relies on:
    // every non-rewritten digest is proved here, once, not carried unchecked.
    // Publishing this document was never part of the proof, so it is no longer
    // a write. `a16_with` uses the carried listing for membership only — the
    // re-read is still a full, independent proof.
    let first_checksums =
        index::Checksums::scan_from_with_ceiling(i.dir, &listed, &[], paths.as_paths(), ceiling)
            .map_err(|e| write_err(i.dir, e))?;
    let (first_ok, first_detail) =
        first_checksums.a16_with_paths_with_ceiling(i.dir, &paths, ceiling);

    // Second pass: reuse those digests for everything but the two documents
    // A16's row moves, and publish the result once.
    let (_, mut checksums) = super::write_checksums_reusing_with(
        i.dir,
        &first_checksums.entries,
        REWRITTEN_AFTER_A16,
        &paths,
        ceiling,
    )
    .map_err(|e| write_err(i.dir, e))?;
    written.push("verify/checksums.json".to_string());

    // Check the document actually published. Membership and the two rewritten
    // paths are checked here; everything else was re-hashed by the first pass
    // and not written since.
    let (scoped_ok, scoped_detail) =
        checksums.a16_scoped_with_ceiling(i.dir, REWRITTEN_AFTER_A16, ceiling);
    let a16_ok = first_ok && scoped_ok;
    let a16_detail = if first_ok {
        scoped_detail
    } else {
        first_detail
    };

    // If the draft differs from what the scoped check found — a concurrent
    // write, or an A16 that genuinely failed — the selfcheck on disk cannot
    // stand. Mutate only the A16 row and republish the three documents once;
    // the ordinary path writes nothing again and there is no third pass.
    if !a16_ok || a16_detail != written_detail {
        selfcheck.replace_last_assertion(
            Assertion::row(
                "A16",
                "verify/checksums.json",
                "covers every file under the artifact root, and re-hashing matches",
                a16_ok,
                &a16_detail,
            ),
            &skipped,
        );
        super::write_selfcheck(i.dir, &selfcheck).map_err(|e| write_err(i.dir, e))?;
        super::write_readme(i.dir, &manifest, &selfcheck).map_err(|e| write_err(i.dir, e))?;
        checksums =
            super::write_checksums_reusing(i.dir, &checksums.entries, REWRITTEN_AFTER_A16, ceiling)
                .map_err(|e| write_err(i.dir, e))?
                .1;
    }

    tracing::info!(
        selfcheck = ?selfcheck.result,
        total = selfcheck.counts.total,
        passed = selfcheck.counts.passed,
        failed = selfcheck.counts.failed,
        a16_ok,
        a16_detail,
        files = manifest.files.len(),
        checksummed = checksums.file_count,
        bytes_on_disk = manifest.totals.bytes_on_disk,
        "artifact written"
    );

    // **After every write, deliberately, and reported rather than raised.** A
    // failed row is settled by checking the bundle against itself, so aborting
    // before `checksums.json` landed would leave a tree where A16 had failed
    // *because the close-out stopped*, and the operator would read a cascade as
    // a cause. The bundle on disk is the evidence; exit 3 says it is not
    // trustworthy, not that it was withheld.
    let fatal = fatal_failure(&selfcheck).map(|f| {
        assertion(
            "the assertions this bundle makes about itself",
            &ApiError::shape(&f.id, f_detail(f)),
        )
    });

    Ok(Closed {
        manifest,
        checksums,
        selfcheck,
        assembly_rows,
        written,
        fatal,
    })
}

/// The first failing row that ends the run, if there is one.
///
/// **`is_fatal` is the decision, not a lookup with no effect.** The function was
/// documented as deciding whether an assertion's failure ends the run and was
/// called from nowhere, while [`close`] made that decision by hand — which meant
/// the table could not be narrowed without changing nothing at all, and a
/// reader had no way to tell a table that governed behaviour from a comment.
///
/// `None` here is the `exit 0` with `result: incomplete` case: a *skipped* id
/// has no row and so cannot fail, and a run that skipped A6-A12 under
/// `--no-chunk-blobs` is honest rather than broken.
fn fatal_failure(s: &Selfcheck) -> Option<&Assertion> {
    s.assertions
        .iter()
        .find(|a| !a.ok && super::selfcheck::is_fatal(a.id.as_str()))
}

/// The failure's own words, for the `ApiError` shape.
fn f_detail(a: &Assertion) -> String {
    format!(
        "{} on {}: expected {}, got {}",
        a.id, a.subject, a.expected, a.actual
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> girpr_tempdir::TempDir {
        let p = girpr_tempdir::TempDir::new("gircap-closeout", name);
        std::fs::create_dir_all(p.join("game")).expect("scratch root");
        std::fs::create_dir_all(p.join("scan")).expect("scan dir");
        p
    }

    /// A tree that looks enough like a bundle's for the close-out to run: a
    /// `game/` with a config and one captured file, and a `scan/` file.
    ///
    /// Deliberately small. The convergence argument is about *which documents
    /// are written when*, and that does not depend on how many blobs there are -
    /// so a two-file tree tests it as well as a ninety-file one and runs in
    /// microseconds.
    fn seed(root: &Path) {
        std::fs::write(
            root.join("game").join("config.ini"),
            "[General]\ngame_version=7.0.0\n",
        )
        .unwrap();
        std::fs::write(root.join("game").join("data.bin"), b"patched body").unwrap();
        std::fs::write(root.join("scan").join("scan.txt"), "game\n").unwrap();
    }

    fn manifest_input<'a>(fixture: &'a Fixture) -> index::ManifestInput<'a> {
        index::ManifestInput {
            started: fixture.started,
            biz: &fixture.biz,
            endpoints: &fixture.endpoints,
            versions: &fixture.versions,
            diff_tags: &[],
            audio: &[],
            fields: &fixture.fields,
            gzip_threshold: 1024,
            max_decompressed_bytes: crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
            diffs: &[],
            selection: &fixture.selection,
            index: &fixture.index,
            bytes_downloaded: 0,
            argv: &fixture.argv,
            complete: true,
        }
    }

    /// Everything the close-out borrows, owned.
    ///
    /// Spelled out rather than derived from `Default`, so a new field on
    /// `ManifestInput` or `Selection` is a compile error here instead of a
    /// silently-defaulted value in a test about write ordering.
    struct Fixture {
        started: chrono::DateTime<chrono::Utc>,
        biz: crate::biz::Biz,
        endpoints: crate::biz::Endpoints<'static>,
        versions: crate::config::VersionPair,
        selection: crate::select::Selection,
        index: crate::blobs::ChunkIndex,
        fields: Vec<String>,
        argv: crate::cli::RecordedArgv,
    }

    fn fixture() -> Fixture {
        Fixture {
            // A fixed instant, so `capture.id` and `captured_at` are stable and a
            // failure is reproducible.
            started: chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
                .expect("fixture instant")
                .with_timezone(&chrono::Utc),
            biz: crate::biz::Biz::resolve(crate::cli::Biz::Hk4eGlobal),
            endpoints: crate::biz::Endpoints::owned(
                "https://hyp.example".to_string(),
                "https://sophon.example".to_string(),
            ),
            versions: crate::config::VersionPair {
                old: crate::config::VersionRef {
                    tag: "7.0.0".to_string(),
                    build_id: "old".to_string(),
                    source: "diff_tags[0]".to_string(),
                },
                new: crate::config::VersionRef {
                    tag: "7.1.0".to_string(),
                    build_id: "new".to_string(),
                    source: "main.tag".to_string(),
                },
                diff_tags: vec![],
            },
            selection: crate::select::Selection {
                // `seed()` writes `game/data.bin` as the one captured file. A14
                // now reads the tree, so that file has to be an admitted path
                // or the seeded tree is genuinely dirty.
                admitted: vec![crate::select::Admission {
                    capture_id: "data".to_string(),
                    primary_class: crate::select::Class::Identical,
                    path: "data.bin".to_string(),
                    matching_field: "game".to_string(),
                    state: crate::manifest::diff::State::Identical,
                    also_satisfies: Vec::new(),
                    budget_cost: 0,
                    patch_bytes: 0,
                }],
                rejected: Vec::new(),
                forced_skipped: Vec::new(),
                forced_unscored: Vec::new(),
                // Every real capture writes one row per required class, so the
                // fixture must too: A17 is about the matrix being *complete*,
                // and an empty matrix is a bundle that has not said what
                // happened to any class. The statuses are irrelevant to the
                // close-out tests, which are about write order; `unavailable`
                // is the honest one for a fixture that captured nothing.
                matrix: crate::select::Class::ALL
                    .iter()
                    .map(|class| crate::select::MatrixRow {
                        class: *class,
                        status: crate::select::MatrixStatus::Unavailable,
                        capture_id: None,
                        covered_by: None,
                        path: None,
                        reason: Some("fixture: no captures".to_string()),
                        candidates_considered: 0,
                    })
                    .collect(),
                bytes_admitted: 0,
                budget: crate::select::Budget::unlimited(),
            },
            index: crate::blobs::ChunkIndex {
                schema_version: crate::SCHEMA_VERSION,
                blobs: Vec::new(),
                sets: BTreeMap::new(),
            },
            fields: vec!["game".to_string()],
            argv: crate::cli::recorded_argv(["gircap".into(), "capture".into()]),
        }
    }

    /// The number of whole/sub-tree traversals the close-out performs.
    ///
    /// A14 walks `game/` for strays, the manifest scan walks the whole tree, and
    /// each A16 pass used to re-walk it. The carried-listing change removes two
    /// of those re-walks while keeping `a16_scoped`'s fresh walk for late files.
    #[test]
    fn close_out_walks_the_tree_only_as_many_times_as_it_must() {
        let root = scratch("walk-count");
        seed(&root);
        super::index::walk_counter::take();
        let closed = run(&root);
        let walks = super::index::walk_counter::take();
        eprintln!("close-out directory walks: {walks}");
        assert_eq!(
            walks, 4,
            "A14's game/ sweep, the manifest scan, one carried listing and \
             a16_scoped's fresh late-file sweep: no redundant re-walk"
        );
        assert_eq!(closed.checksums.file_count, 6, "fixture shape unchanged");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Run the close-out over a freshly seeded tree.
    fn run(root: &Path) -> Closed {
        let f = fixture();
        close(CloseoutInput {
            dir: root,
            rows: Vec::new(),
            manifest: manifest_input(&f),
            old_tag: "7.0.0",
            scan_dir: "scan",
            selection: &f.selection,
            diffs: &[],
            side_digests: &BTreeMap::new(),
            shapes: &[],
            written: vec!["game/config.ini".to_string()],
            no_chunk_blobs: true,
        })
        .expect("close-out succeeds on a seeded tree")
    }

    #[test]
    fn the_generated_readme_agrees_with_the_selfcheck_it_renders() {
        // **The defect this is here for.** `README.md` is a rendering of
        // `selfcheck.json`, and it was written *before* A16 was appended — so a
        // bundle said "115 of 115 assertions passed" in one document and `116`
        // in the other. A generated file that disagrees with its source is worse
        // than no file, because it is the one a reader opens first.
        //
        // Read both off disk, not off the returned struct: the pair that
        // disagreed was the bytes written, and a test that compared the two
        // in-memory values would have passed throughout.
        let root = scratch("readme-counts");
        seed(&root);
        let closed = run(&root);

        let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
        let on_disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join("verify/selfcheck.json")).unwrap())
                .unwrap();

        let counts = &on_disk["counts"];
        let total = counts["total"].as_u64().expect("counts.total");
        let passed = counts["passed"].as_u64().expect("counts.passed");
        assert_eq!(
            closed.selfcheck.counts.total, total,
            "the returned struct and the document already disagree"
        );
        assert!(
            readme.contains(&format!("{passed} of {total} assertions passed")),
            "README.md must carry the document's own counts:\n{readme}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_generated_readme_names_the_flag_that_verifies_the_bundle() {
        // The re-verify instruction is the one line in a bundle that a reader is
        // most likely to type verbatim, and it was naming a positional argument
        // that does not exist. `gircap verify <dir>` exits 1.
        let root = scratch("readme-flag");
        seed(&root);
        run(&root);
        let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
        assert!(
            readme.contains("gircap verify --artifact <this directory>"),
            "the re-verify line must be runnable as written:\n{readme}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_late_difference_in_a_rewritten_file_fails_the_scoped_check_naming_it() {
        // The failure the scoped pass exists to catch. We cannot mutate a file
        // between the close-out's two scans without a seam in `close`, so the
        // late change is made to the document `close` published: the same
        // `a16_scoped` call `close` makes must then fail and name the path.
        let root = scratch("late-difference");
        seed(&root);
        let closed = run(&root);

        let before = closed.checksums.a16_scoped(&root, REWRITTEN_AFTER_A16);
        assert!(before.0, "clean tree: {}", before.1);

        std::fs::write(root.join("README.md"), b"changed after publication").unwrap();
        let after = closed.checksums.a16_scoped(&root, REWRITTEN_AFTER_A16);
        assert!(!after.0, "a late rewrite must not pass silently");
        assert!(
            after.1.contains("README.md"),
            "the finding must name the rewritten file: {}",
            after.1
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_passes_converge_and_the_pass_the_comment_claims_would_change_nothing() {
        // **The claim this module exists to make checkable.** `close`'s doc says
        // two passes converge exactly and that a third would find nothing new —
        // and until `close` existed there was no way to test it: the only way to
        // reach the second pass was to run a whole capture against a live API.
        //
        // Two halves, because either alone would pass on a broken fixpoint:
        //
        // 1. What the second pass *recorded* must match the bytes on disk. This
        //    is `a16`, and it is the half that catches a stale `selfcheck.json`
        //    digest.
        // 2. A **fresh, non-reusing** rescan must produce exactly the entries
        //    that were recorded. Reuse is what a second pass does, so a rescan
        //    that also reused would agree with a stale document and prove
        //    nothing; hashing from scratch cannot.
        let root = scratch("converge");
        seed(&root);
        let closed = run(&root);

        // (1) The recorded digests match what is on disk.
        let (ok, detail) = closed.checksums.a16(&root);
        assert!(
            ok,
            "the second pass recorded digests that do not match disk: {detail}"
        );

        // (2) Hashing the tree from scratch reproduces the recorded entries.
        let fresh = index::Checksums::scan(&root).expect("independent rescan");
        assert_eq!(
            fresh.entries, closed.checksums.entries,
            "an independent rescan disagrees with what the second pass recorded: \
             the fixpoint did not converge"
        );
        assert_eq!(
            fresh.total_bytes, closed.checksums.total_bytes,
            "and the byte total moved, so the document would need a third pass"
        );
        assert_eq!(
            fresh.file_count, closed.checksums.file_count,
            "and the file count moved"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a16_is_recorded_exactly_once_despite_two_passes() {
        // The second pass pushes A16 onto a `Selfcheck` that was already built
        // and re-builds it. If `Selfcheck::build` ever appended rather than
        // replacing, A16 would appear twice. This is the check that would have
        // caught it.
        let root = scratch("a16-once");
        seed(&root);
        let closed = run(&root);

        let a16: Vec<&crate::emit::selfcheck::Assertion> = closed
            .selfcheck
            .assertions
            .iter()
            .filter(|a| a.id == "A16")
            .collect();
        assert_eq!(
            a16.len(),
            1,
            "A16 must appear once, not once per pass: {:?}",
            a16.iter().map(|a| a.actual.as_str()).collect::<Vec<_>>()
        );
        assert!(a16[0].ok, "A16 should pass on a tree nobody tampered with");

        // And its detail must not name a byte total. The row lives inside
        // `selfcheck.json`, which `total_bytes` sums, so any total written here
        // describes an earlier and smaller tree — the reference bundle said
        // "208307441 B" where `checksums.json` said "208307799 B". The count is
        // safe because no file appears or disappears between the passes.
        assert!(
            !a16[0].actual.contains(" B,"),
            "A16 must not restate a byte total it cannot know: {:?}",
            a16[0].actual
        );
        let count = closed.checksums.file_count;
        assert!(
            a16[0].actual.contains(&format!("{count} files")),
            "A16 must still state the file count it checked: {:?}",
            a16[0].actual
        );
        assert!(
            a16[0].actual.contains("carried from the first pass"),
            "A16 must name the digests it did not re-hash: {:?}",
            a16[0].actual
        );

        // And it must be in the document on disk too, not only in the returned
        // struct — the two can diverge if the final write is ever skipped.
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join("verify/selfcheck.json")).unwrap())
                .unwrap();
        let ids: Vec<&str> = written["assertions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids.iter().filter(|i| **i == "A16").count(),
            1,
            "A16 on disk: {ids:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The row is drafted before the published document exists, so the only
    /// proof that it speaks for that document is that the scoped check of the
    /// published document returns the row's own words. This pins that identity,
    /// and that the success path publishes once rather than three times.
    #[test]
    fn the_a16_row_reports_the_check_of_the_published_document() {
        let root = scratch("published-checked");
        seed(&root);
        let closed = run(&root);

        let a16 = closed
            .selfcheck
            .assertions
            .iter()
            .find(|a| a.id == "A16")
            .expect("an A16 row");
        assert!(a16.ok, "{}", a16.actual);
        assert!(
            a16.actual.contains("carried from the first pass"),
            "the row must state the scope it was checked under: {}",
            a16.actual
        );
        assert!(
            !a16.actual.contains("every digest re-hashed"),
            "the row must not claim a second full pass: {}",
            a16.actual
        );

        // The document on disk is the one the row speaks for: it is exactly
        // the document returned to the caller, and checking it scoped yields
        // the detail recorded in the row.
        let on_disk: index::Checksums = serde_json::from_slice(
            &std::fs::read(root.join("verify/checksums.json")).expect("published checksums"),
        )
        .expect("parse published checksums");
        assert_eq!(
            on_disk, closed.checksums,
            "the returned document is not the one published"
        );
        let (ok, detail) = closed.checksums.a16_scoped(&root, REWRITTEN_AFTER_A16);
        assert!(ok, "{detail}");
        assert_eq!(
            detail, a16.actual,
            "the row must report this check's result"
        );
        assert_eq!(
            closed
                .written
                .iter()
                .filter(|p| p.as_str() == "verify/checksums.json")
                .count(),
            1,
            "the success path must not republish the document"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn checksums_covers_the_documents_the_close_out_itself_wrote() {
        // The ordering is the whole point of this module: `selfcheck.json`,
        // `MANIFEST.json`, `README.md` and `checksums.json` are all written
        // after the tree they describe, and `checksums.json` must list the first
        // three. If the order were wrong — checksums written first — the file
        // would be complete and consistent and still omit three documents,
        // which is precisely the failure A16 exists to catch.
        let root = scratch("coverage");
        seed(&root);
        let closed = run(&root);

        let listed: Vec<&str> = closed
            .checksums
            .entries
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        for required in ["verify/selfcheck.json", "MANIFEST.json", "README.md"] {
            assert!(
                listed.contains(&required),
                "checksums.json omits {required}; it lists {listed:?}"
            );
        }
        // `checksums.json` cannot list itself, for the same reason MANIFEST
        // cannot: it is still being written.
        assert!(
            !listed.contains(&"verify/checksums.json"),
            "a checksums document that lists its own digest cannot be verified"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_chunk_blobs_declares_the_gap_rather_than_asserting_it() {
        // `--no-chunk-blobs` must produce `incomplete`, not `fail`. The row set
        // is what a reader sees, so a declared gap that showed up as a red row
        // would tell them the bundle is broken when it is honestly incomplete.
        let root = scratch("skip");
        seed(&root);
        let closed = run(&root);

        assert_eq!(
            closed.selfcheck.result,
            super::super::selfcheck::Result_::Incomplete,
            "a declared gap is incomplete"
        );
        let skipped: Vec<&str> = closed.selfcheck.skipped();
        // **An explicit literal, not the constant filtered against itself.**
        // Comparing `skipped()` filtered by `SKIPPED_WITHOUT_CHUNK_BLOBS` to
        // `SKIPPED_WITHOUT_CHUNK_BLOBS` was a tautology: if the constant lost an
        // id, both sides lost it and the assertion still passed. This literal is
        // the claim; the first assertion keeps the constant from drifting away
        // from it, and the second keeps the rows from dropping one.
        //
        // The fixture here is a seeded minimal tree, not a complete capture, so
        // `skipped()` also reports the ids this tree never asserts (A1-A5, A15).
        // Those are not part of the flag's declared set; the literal comparison
        // below is the whole claim that matters.
        let expected = [
            "A6", "A7", "A8", "A9", "A10", "A11", "A12", "A19", "A21", "A22", "A23",
        ];
        assert_eq!(
            super::super::selfcheck::SKIPPED_WITHOUT_CHUNK_BLOBS,
            expected,
            "the declared-skip constant is exactly these eleven ids"
        );
        let mut declared: Vec<&str> = skipped
            .iter()
            .copied()
            .filter(|id| expected.contains(id))
            .collect();
        declared.sort_unstable();
        let mut expected_sorted = expected;
        expected_sorted.sort_unstable();
        assert_eq!(
            declared, expected_sorted,
            "every explicitly declared id must be missing from the rows, once"
        );
        // A declared gap must not also appear as a failing row.
        let failing: Vec<&str> = closed
            .selfcheck
            .assertions
            .iter()
            .filter(|a| !a.ok)
            .map(|a| a.id.as_str())
            .collect();
        assert!(failing.is_empty(), "no row should fail: {failing:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Fixture shape: `scratch()` + `seed()` give a `game/` with config.ini and
    /// one admitted captured file plus a `scan/` file. Another file is left
    /// under `game/` before the close-out runs, so the tree is dirty even
    /// though nothing in the writer's plan mentions it. A14 reads the tree, so
    /// it must fail and name the stray.
    #[test]
    fn a_stray_file_under_game_fails_a14_naming_it() {
        let root = scratch("stray-game");
        seed(&root);
        std::fs::write(
            root.join("game/stray.bin"),
            b"left over from an earlier run",
        )
        .unwrap();

        let closed = run(&root);

        assert!(root.join("game/stray.bin").is_file());
        assert!(
            closed
                .checksums
                .entries
                .iter()
                .any(|e| e.path == "game/stray.bin"),
            "the disk walk, not `written`, decides what is checksummed"
        );
        let a14 = closed
            .selfcheck
            .assertions
            .iter()
            .find(|a| a.id == "A14")
            .expect("an A14 row");
        assert!(!a14.ok, "the stray is on disk: {}", a14.actual);
        assert_eq!(
            a14.actual, "1 stray path(s): stray.bin",
            "the detail names the count and the stray path: {a14:?}"
        );
        assert!(
            closed
                .selfcheck
                .assertions
                .iter()
                .find(|a| a.id == "A16")
                .expect("an A16 row")
                .ok,
            "the stray is hashed, so A16 agrees too"
        );
        // A14 is fatal, so the dirty bundle ends the run.
        let fatal = closed.fatal.as_ref().expect("a fatal A14 finding");
        for want in ["A14", "stray.bin"] {
            assert!(fatal.detail.contains(want), "{want} missing: {fatal:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The control for the stray case: the same tree with no stray passes A14.
    /// The count is of files on disk under `game/`, so it includes the admitted
    /// captured file as well as `config.ini`. The scan file sits outside
    /// `game/` in this fixture, so it is not counted.
    #[test]
    fn a_clean_game_tree_passes_a14() {
        let root = scratch("clean-game");
        seed(&root);

        let closed = run(&root);

        let a14 = closed
            .selfcheck
            .assertions
            .iter()
            .find(|a| a.id == "A14")
            .expect("an A14 row");
        assert!(a14.ok, "a clean tree must pass: {}", a14.actual);
        assert_eq!(
            a14.actual,
            "2 files, all of them config.ini, the scan file, or a captured path"
        );
        assert!(closed.fatal.is_none(), "a clean tree must not end the run");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_row_ends_the_run_with_exit_3() {
        // The behaviour change this commit makes. A bundle whose own rows did
        // not hold was written and reported as a success: `result: "fail"`
        // in the document, exit `0` from the process. A caller reading only the
        // exit code was told the capture worked.
        let s = Selfcheck::build(
            vec![Assertion::row(
                "A14",
                "game/",
                "nothing else",
                false,
                "a stray file",
            )],
            Vec::new(),
            &[],
        );
        let f = fatal_failure(&s).expect("a failing row ends the run");
        assert_eq!(f.id, "A14");
        let d = f_detail(f);
        for want in ["A14", "game/", "a stray file"] {
            assert!(d.contains(want), "{want} missing from: {d}");
        }
    }

    #[test]
    fn a_row_whose_id_is_not_fatal_does_not_end_the_run() {
        // **Proves `is_fatal` is consulted** rather than the code testing
        // `!ok` and calling the table decoration. A18 and A20 are verify-only,
        // so a capture can never produce them — which makes them the right probe
        // here: if the table stopped being consulted and the code became
        // `!a.ok`, this test fails.
        let s = Selfcheck::build(
            vec![Assertion::row(
                "A18",
                "verify-only",
                "nothing",
                false,
                "did not hold",
            )],
            Vec::new(),
            &[],
        );
        assert!(
            fatal_failure(&s).is_none(),
            "a non-fatal id must not end a capture"
        );
        assert!(!super::super::selfcheck::is_fatal("A18"));
    }

    #[test]
    fn a_skipped_id_is_not_a_failed_row() {
        // The `--no-chunk-blobs` case, and the reason exit 0 with
        // `result: incomplete` is honest rather than broken: a skipped id has no
        // row, so there is nothing to fail.
        let asserted: Vec<Assertion> = ["A1", "A13"]
            .iter()
            .map(|id| Assertion::row(id, "s", "e", true, "a"))
            .collect();
        let s = Selfcheck::build(
            asserted,
            Vec::new(),
            &super::super::selfcheck::SKIPPED_WITHOUT_CHUNK_BLOBS,
        );
        assert!(fatal_failure(&s).is_none());
        assert_eq!(s.result, super::super::selfcheck::Result_::Incomplete);
    }

    #[test]
    fn a_tampered_file_after_the_close_out_is_caught_by_a_second_a16() {
        // A16's value is that it re-reads from disk rather than trusting the
        // scan that produced it. Here the tamper happens *after* `close`, which
        // is the only moment it can be caught — so the test re-runs A16 against
        // the recorded checksums and requires a finding.
        let root = scratch("tamper");
        seed(&root);
        let closed = run(&root);

        let before = closed.checksums.a16(&root);
        assert!(before.0, "clean tree: {before:?}");

        std::fs::write(root.join("game").join("data.bin"), b"tampered").unwrap();
        let after = closed.checksums.a16(&root);
        assert!(!after.0, "a changed file must fail A16");
        assert!(
            after.1.contains("game/data.bin"),
            "the finding must name the file: {}",
            after.1
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
