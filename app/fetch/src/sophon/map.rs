//! Build local-chunk reuse map: path -> [`FileReuse`].
//!
//! The key is the **cleaned** rel — the same string `build_plan` stores in
//! `PlannedFile::rel` — because every consumer (`est_download_bytes_by_file`,
//! the scan, the temp and in-place writers) looks the file up by that spelling.
//! Keying on the raw local-manifest spelling would lose reuse for a `./`- or
//! `//`-spelled local manifest while the map's whole purpose is to find the
//! bytes already on disk. Two raw spellings that clean to one key merge, which
//! is the intended "first occurrence per chunk" behaviour.
//!
//! The local manifest is best effort (`local_reuse_map`'s contract): an entry
//! that cannot be cleaned is skipped with a warning rather than failing the
//! run, because this map only ever saves downloads.
use std::collections::HashMap;

use crate::sophon::proto::{SophonChunk, SophonChunkFile, WantedManifest};
use girpr_chunk_identity::{ChunkIdentity, IdentityKey};
use girpr_chunk_layout::check_range;
use girpr_util_hash::Md5;
use girpr_util_path as path_util;

/// One reuse candidate: a slice of the local file that may hold a chunk's
/// bytes, so it can be copied instead of downloaded.
///
/// The identity consumers ask about is `(md5, size)`; `offset` is where the
/// bytes live. The MD5 is parsed into its 16 bytes once, here at the map's
/// boundary (see [`build_local_chunk_map`]), so [`ReuseEntry::matches`] is a
/// byte comparison and an entry built elsewhere is not spelling-sensitive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReuseEntry {
    /// The chunk's uncompressed MD5.
    pub md5: Md5,
    /// The chunk's uncompressed size.
    pub size: i64,
    /// Where the chunk's bytes live in the local file.
    pub offset: i64,
}

impl ReuseEntry {
    /// Does this entry hold `c`'s bytes?
    ///
    /// This is the one chunk-identity predicate: [`FileReuse`]'s index, the
    /// plan estimate, the in-place source lookup and the temp path's reuse
    /// lookup all agree with it, so "the same chunk" cannot mean different
    /// things there. The digest/length rule itself lives in the shared leaf;
    /// only the choice of *which* match wins stays in this map.
    pub fn matches(&self, c: &SophonChunk) -> bool {
        ChunkIdentity::of(c).matches(self.identity())
    }

    /// The identity this entry holds, for the shared case-insensitive match
    /// rule. Also the shape the insert path compares against.
    fn identity(&self) -> IdentityKey {
        IdentityKey::new(self.md5, self.size)
    }
}

/// One file's reuse entries, in first-match order, plus an index by chunk
/// identity for the hot lookup path.
///
/// The vector is the deterministic source of truth. `by_key` maps each entry's
/// full identity key — the parsed digest bytes and the size — to its index in
/// that vector, so a lookup parses the asked chunk once and answers with one
/// map access, no candidate list to walk. Keeping the index in the map (rather
/// than a `Vec` of indices per identity) also keeps it allocation-free per
/// entry: the entries are already distinct identities, so each key holds
/// exactly one index, inline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileReuse {
    /// Every distinct chunk identity, in the order it first appeared.
    entries: Vec<ReuseEntry>,
    /// Identity key -> index into `entries`. An identity appears once: the
    /// first entry for it wins, and later duplicates never enter either side.
    by_key: HashMap<IdentityKey, usize>,
}

impl FileReuse {
    /// Index `entries`, keeping the first entry for each chunk identity.
    pub fn new(entries: Vec<ReuseEntry>) -> Self {
        let mut reuse = Self::default();
        for entry in entries {
            reuse.insert(entry);
        }
        reuse
    }

    /// Add `entry` unless its chunk identity is already present.
    fn insert(&mut self, entry: ReuseEntry) {
        let identity = entry.identity();
        if let std::collections::hash_map::Entry::Vacant(slot) = self.by_key.entry(identity) {
            slot.insert(self.entries.len());
            self.entries.push(entry);
        }
    }

    /// The entry holding `c`'s bytes, or `None` when the chunk must download.
    pub fn get(&self, c: &SophonChunk) -> Option<&ReuseEntry> {
        // Parse once at the boundary; the index is keyed by the full parsed
        // identity, so the map's own equality settles the match — the same
        // first-match rule a scan of `entries` would apply, since duplicates
        // never entered it.
        let identity = ChunkIdentity::of(c).parse()?;
        self.by_key.get(&identity).map(|&i| &self.entries[i])
    }

    /// Does any entry hold `c`'s bytes?
    pub fn contains(&self, c: &SophonChunk) -> bool {
        self.get(c).is_some()
    }

    /// The entries in first-match order.
    pub fn entries(&self) -> &[ReuseEntry] {
        &self.entries
    }
}

/// One file's whole-file identity in the local (old) build: the parsed
/// digest and declared size a later manifest's entry is compared against
/// by `--update`'s trust rule. Parsed once, here at the map's boundary,
/// exactly like [`ReuseEntry`]'s chunk digest, so comparisons are byte
/// comparisons and never spelling-sensitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OldFile {
    /// The file's whole-file MD5 as the old manifest spells it.
    pub md5: Md5,
    /// The file's declared size.
    pub size: i64,
}

/// Cleaned rel -> the old build's whole-file identity for that file.
pub type OldFileMap = HashMap<String, OldFile>;

/// Build local-chunk reuse map: path -> indexed reuse entries.
pub fn build_local_chunk_map(manifests: &[WantedManifest]) -> HashMap<String, FileReuse> {
    reuse_map_from_files(manifests.iter().flat_map(|m| m.files.iter()))
}

/// The one per-file walk both local maps fold: skip folders, clean each
/// remaining spelling once, and warn-and-skip what cannot be cleaned.
/// Sharing this walk is what keeps the reuse map and the old-file
/// identities from ever disagreeing about which rels exist.
fn cleaned_files<'a>(
    files: impl IntoIterator<Item = &'a SophonChunkFile>,
) -> Vec<(String, &'a SophonChunkFile)> {
    let mut cleaned = Vec::new();
    for f in files {
        if f.is_folder {
            continue;
        }
        let key = match path_util::clean_rel(&f.file) {
            Ok(key) => key,
            Err(e) => {
                tracing::warn!(
                    file = %f.file,
                    error = %format!("{e:#}"),
                    "local reuse map: skipping a non-contained path"
                );
                continue;
            }
        };
        cleaned.push((key, f));
    }
    cleaned
}

/// Fold already-decoded manifest file lists into the same path-keyed reuse map
/// [`build_local_chunk_map`] builds.
///
/// A run whose installed version already equals `latest` has the right reuse
/// information in the latest manifests it just fetched. Folding those lists
/// gives it the same map without a second manifest request or decode. The file
/// order is the caller's: first occurrence per chunk identity, the same
/// cleaning and range checks, so membership, offsets and warnings agree with
/// the fetched-local path.
pub fn reuse_map_from_files<'a>(
    files: impl IntoIterator<Item = &'a SophonChunkFile>,
) -> HashMap<String, FileReuse> {
    reuse_map_from_cleaned(&cleaned_files(files))
}

/// Fold the cleaned walk into the reuse map; see [`reuse_map_from_files`].
fn reuse_map_from_cleaned(cleaned: &[(String, &SophonChunkFile)]) -> HashMap<String, FileReuse> {
    let mut map: HashMap<String, FileReuse> = HashMap::new();
    for (key, f) in cleaned {
        let e = map.entry(key.clone()).or_default();
        for c in &f.chunks {
            // Keep first occurrence per chunk: parsing the digest here
            // makes two spellings the same value, so they cannot both
            // survive. A string that is not a digest is not a reuse
            // candidate at all — the chunk degrades to a download. The
            // drop is warned like the uncleanable-path and invalid-range
            // skips around it, so a corrupt local manifest leaves a trace
            // naming the chunk it could not reuse.
            let Some(md5) = Md5::try_parse_hex(&c.uncompressed_md5) else {
                tracing::warn!(
                    file = %f.file,
                    chunk = %c.id,
                    md5 = %c.uncompressed_md5,
                    "local reuse map: skipping a chunk whose uncompressed_md5 is not a digest"
                );
                continue;
            };
            // The local manifest is best effort, so a nonsensical range is
            // skipped with a warning instead of reaching the consumers as
            // a plausible-looking reuse source. These bounds use the
            // length the manifest declares for the local file; consumers
            // still re-check against the file's real length and verify the
            // bytes before copying. This is an early diagnostic shortcut,
            // not the only guard — a lying `size` is caught downstream.
            let range_ok =
                check_range(c.offset, c.uncompressed_size).is_ok_and(|end| (end as i64) <= f.size);
            if !range_ok {
                tracing::warn!(
                    file = %f.file,
                    chunk = %c.id,
                    offset = c.offset,
                    size = c.uncompressed_size,
                    file_size = f.size,
                    "local reuse map: skipping a chunk with an invalid range"
                );
                continue;
            }
            e.insert(ReuseEntry {
                md5,
                size: c.uncompressed_size,
                offset: c.offset,
            });
        }
    }
    map
}

/// Fold already-decoded manifest file lists into the path-keyed
/// whole-file identities of the build they describe.
///
/// The trust rule's old half (the `--update` operation in machine
/// contracts): the same cleaned walk
/// the reuse map folds, with the file-level facts the chunk fold cannot
/// use — folders skipped, an unparseable whole-file MD5 warned and
/// skipped, a negative declared size warned and skipped, and the first
/// *usable* occurrence per cleaned rel winning, so an invalid entry
/// never blocks a later valid spelling of the same file. A skipped
/// file simply never matches a planned file: it degrades to a normal
/// repair of that file, never to a wrong trust.
pub fn file_identities_from_files<'a>(
    files: impl IntoIterator<Item = &'a SophonChunkFile>,
) -> OldFileMap {
    identities_from_cleaned(&cleaned_files(files))
}

/// Fold the cleaned walk into the old-file identities; see
/// [`file_identities_from_files`].
fn identities_from_cleaned(cleaned: &[(String, &SophonChunkFile)]) -> OldFileMap {
    let mut map: OldFileMap = HashMap::new();
    for (key, f) in cleaned {
        if f.size < 0 {
            tracing::warn!(
                file = %f.file,
                size = f.size,
                "local file identities: skipping a file with a negative size"
            );
            continue;
        }
        let Some(md5) = Md5::try_parse_hex(&f.md5) else {
            tracing::warn!(
                file = %f.file,
                md5 = %f.md5,
                "local file identities: skipping a file whose md5 is not a digest"
            );
            continue;
        };
        map.entry(key.clone())
            .or_insert(OldFile { md5, size: f.size });
    }
    map
}

/// Both local maps from one cleaned walk of already-decoded file lists:
/// the reuse map [`reuse_map_from_files`] builds and the identities
/// [`file_identities_from_files`] builds, with each path cleaned (and
/// warned about, when uncleanable) exactly once.
pub fn local_maps_from_files<'a>(
    files: impl IntoIterator<Item = &'a SophonChunkFile>,
) -> (HashMap<String, FileReuse>, OldFileMap) {
    let cleaned = cleaned_files(files);
    (
        reuse_map_from_cleaned(&cleaned),
        identities_from_cleaned(&cleaned),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hyp::ChunkManifestMeta;
    use crate::sophon::proto::{SophonChunk, SophonChunkFile, WantedManifest};

    fn meta(field: &str) -> ChunkManifestMeta {
        ChunkManifestMeta {
            category_id: field.to_string(),
            category_name: field.to_string(),
            matching_field: field.to_string(),
            manifest: Default::default(),
            chunk_download: Default::default(),
            manifest_download: Default::default(),
        }
    }

    fn chunk(id: &str, md5: &str, offset: i64, size: i64) -> SophonChunk {
        SophonChunk {
            id: id.into(),
            uncompressed_md5: md5.into(),
            offset,
            compressed_size: size + 1,
            uncompressed_size: size,
            unknown_field6: 0,
            compressed_md5: "compressed".into(),
        }
    }

    fn digest(hex: &str) -> Md5 {
        Md5::parse_hex(hex).unwrap()
    }

    #[test]
    fn local_chunk_map_dedups_by_md5_size_and_skips_folders() {
        let wm = vec![WantedManifest {
            meta: meta("game"),
            files: vec![
                SophonChunkFile {
                    file: "a/b.dat".into(),
                    chunks: vec![
                        chunk("c1", "d41d8cd98f00b204e9800998ecf8427e", 0, 20),
                        // same (md5,size) at a different offset must be dropped (first wins)
                        chunk("c1dup", "d41d8cd98f00b204e9800998ecf8427e", 999, 20),
                        // same size, different md5 must be kept
                        chunk("c2", "0cc175b9c0f1b6a831c399e269772661", 20, 20),
                    ],
                    is_folder: false,
                    size: 40,
                    md5: "m1".into(),
                },
                SophonChunkFile {
                    file: "dir/".into(),
                    chunks: vec![chunk("cf", "0cc175b9c0f1b6a831c399e269772661", 0, 5)],
                    is_folder: true,
                    size: 0,
                    md5: String::new(),
                },
            ],
        }];
        let map = build_local_chunk_map(&wm);
        let e = map["a/b.dat"].entries();
        assert_eq!(e.len(), 2);
        assert_eq!(
            e[0],
            ReuseEntry {
                md5: digest("d41d8cd98f00b204e9800998ecf8427e"),
                size: 20,
                offset: 0,
            }
        );
        assert_eq!(
            e[1],
            ReuseEntry {
                md5: digest("0cc175b9c0f1b6a831c399e269772661"),
                size: 20,
                offset: 20,
            }
        );
        // folders never enter the reuse map
        assert!(!map.contains_key("dir/"));
    }

    /// The already-decoded fold must be indistinguishable from the fetched
    /// one, including first-occurrence dedup and folder skipping.
    #[test]
    fn reuse_map_from_files_agrees_with_build_local_chunk_map() {
        let wm = vec![
            WantedManifest {
                meta: meta("first"),
                files: vec![SophonChunkFile {
                    file: "game/a.dat".into(),
                    chunks: vec![
                        chunk("c1", "d41d8cd98f00b204e9800998ecf8427e", 0, 20),
                        chunk("c1dup", "D41D8CD98F00B204E9800998ECF8427E", 99, 20),
                        chunk("c2", "0cc175b9c0f1b6a831c399e269772661", 20, 20),
                    ],
                    is_folder: false,
                    size: 40,
                    md5: "m1".into(),
                }],
            },
            WantedManifest {
                meta: meta("second"),
                files: vec![
                    SophonChunkFile {
                        file: "./game/a.dat".into(),
                        chunks: vec![chunk("c3", "0cc175b9c0f1b6a831c399e269772661", 21, 19)],
                        is_folder: false,
                        size: 40,
                        md5: "m2".into(),
                    },
                    SophonChunkFile {
                        file: "game/dir/".into(),
                        chunks: vec![chunk("cf", "d41d8cd98f00b204e9800998ecf8427e", 0, 5)],
                        is_folder: true,
                        size: 0,
                        md5: String::new(),
                    },
                ],
            },
        ];
        let fetched = build_local_chunk_map(&wm);
        let folded = reuse_map_from_files(wm.iter().flat_map(|m| m.files.iter()));
        assert_eq!(folded, fetched);
        assert_eq!(folded["game/a.dat"].entries().len(), 3);
    }

    /// The lookup must be spelling-insensitive and keep size distinct: the
    /// digest is parsed at the boundary, so an entry stored under one hex
    /// spelling answers a chunk spelled in the other case, and only at its
    /// own size.
    #[test]
    fn the_lookup_is_case_insensitive_and_size_sensitive() {
        let reuse = FileReuse::new(vec![ReuseEntry {
            md5: digest("D41D8CD98F00B204E9800998ECF8427E"),
            size: 20,
            offset: 7,
        }]);
        let asked = chunk("asked", "d41d8cd98f00b204e9800998ecf8427e", 0, 20);
        assert_eq!(reuse.get(&asked).map(|e| e.offset), Some(7));
        let wrong_size = chunk("asked", "d41d8cd98f00b204e9800998ecf8427e", 0, 21);
        assert_eq!(reuse.get(&wrong_size), None);
    }

    /// Two distinct digests can share a folded hash (here both fold the two
    /// halves to 1 when XORed) — but they are different identities, so both
    /// entries stay, and `get` answers each chunk with its own entry rather
    /// than whichever landed first.
    #[test]
    fn distinct_digests_with_the_same_fold_stay_distinct() {
        // First digest: byte 0 set. Second: byte 8 set. XOR-folding the two
        // 8-byte halves gives 1 for both.
        let first = ReuseEntry {
            md5: digest("01000000000000000000000000000000"),
            size: 20,
            offset: 1,
        };
        let second = ReuseEntry {
            md5: digest("00000000000000000100000000000000"),
            size: 20,
            offset: 2,
        };
        let reuse = FileReuse::new(vec![first.clone(), second.clone()]);
        assert_eq!(reuse.entries().len(), 2, "neither entry dropped the other");
        let asked_first = chunk("a", "01000000000000000000000000000000", 0, 20);
        let asked_second = chunk("b", "00000000000000000100000000000000", 0, 20);
        assert_eq!(reuse.get(&asked_first), Some(&first));
        assert_eq!(reuse.get(&asked_second), Some(&second));
    }

    /// The map's dedup and the consumers' lookup share one predicate, so a
    /// later spelling of the same digest must not survive beside the first:
    /// the MD5 is parsed at this boundary, once.
    #[test]
    fn local_chunk_map_collapses_case_variants_and_keeps_the_first() {
        let wm = vec![WantedManifest {
            meta: meta("game"),
            files: vec![SophonChunkFile {
                file: "a/b.dat".into(),
                chunks: vec![
                    chunk("c1", "D41D8CD98F00B204E9800998ECF8427E", 0, 20),
                    // the same chunk spelled in lowercase: dropped, first wins
                    chunk("c1dup", "d41d8cd98f00b204e9800998ecf8427e", 999, 20),
                ],
                is_folder: false,
                size: 40,
                md5: "m1".into(),
            }],
        }];
        let map = build_local_chunk_map(&wm);
        let entries = map["a/b.dat"].entries();
        assert_eq!(entries.len(), 1, "case variants name the same chunk");
        assert_eq!(entries[0].md5, digest("d41d8cd98f00b204e9800998ecf8427e"));
        assert_eq!(entries[0].offset, 0, "the first entry is kept");
    }

    /// A string that is not a digest (an empty MD5 above all) is "unknown",
    /// not a reuse identity: it must not enter the map, and the chunk it named
    /// degrades to a download. The drop is not silent: each such chunk is
    /// warned by name, like the map's other best-effort skips.
    #[test]
    fn a_non_digest_never_becomes_a_reuse_candidate() {
        let wm = vec![WantedManifest {
            meta: meta("game"),
            files: vec![SophonChunkFile {
                file: "a/b.dat".into(),
                chunks: vec![chunk("empty", "", 0, 20), chunk("label", "md5-a", 20, 20)],
                is_folder: false,
                size: 40,
                md5: "m1".into(),
            }],
        }];
        let mut map = HashMap::new();
        let logs = girpr_log::test_support::logs_of(|| {
            map = build_local_chunk_map(&wm);
        });
        assert!(map["a/b.dat"].entries().is_empty());
        for id in ["empty", "label"] {
            assert!(
                logs.contains(&format!("chunk={id}")),
                "the warning names the skipped chunk {id}: {logs}"
            );
            assert!(
                logs.contains("skipping a chunk whose uncompressed_md5 is not a digest"),
                "the warning says why the chunk was skipped: {logs}"
            );
        }
        assert!(
            logs.contains("md5=md5-a"),
            "the warning carries the undigestible spelling: {logs}"
        );
    }

    /// A corrupt local manifest must not contribute reuse candidates: a
    /// negative offset, a negative size, an end past the declared file length,
    /// and an overflowing end are all skipped with a warning, while a valid
    /// sibling entry survives. Dropping such an entry degrades its chunk to a
    /// download; it can never become a plausible-looking source at offset 0.
    #[test]
    fn local_chunk_map_skips_invalid_ranges() {
        let wm = vec![WantedManifest {
            meta: meta("game"),
            files: vec![SophonChunkFile {
                file: "a/b.dat".into(),
                chunks: vec![
                    chunk("good", "d41d8cd98f00b204e9800998ecf8427e", 8, 8),
                    chunk("negative-offset", "0cc175b9c0f1b6a831c399e269772661", -1, 8),
                    chunk("negative-size", "900150983cd24fb0d6963f7d28e17f72", 0, -1),
                    chunk("past-eof", "f96b697d7cb7938d525a2f31aaf161d0", 8, 9),
                    chunk("overflow", "c3fcd3d76192e4007dfb496cca67e13b", i64::MAX, 1),
                ],
                is_folder: false,
                size: 16,
                md5: "m1".into(),
            }],
        }];
        let map = build_local_chunk_map(&wm);
        let entries = map["a/b.dat"].entries();
        assert_eq!(entries.len(), 1, "only the valid range survives");
        assert_eq!(entries[0].offset, 8);
        assert_eq!(entries[0].size, 8);
    }

    /// V-3: the plan stores the cleaned rel (`build_plan` calls `clean_rel`),
    /// and every reuse consumer looks the file up by that string. A key built
    /// from the raw manifest spelling (`./game/foo.dat`) would never be hit, so
    /// a non-canonical local manifest would lose all reuse. The key is cleaned
    /// here, once, at the map's boundary; a path that cannot be cleaned is
    /// skipped like any other best-effort local-manifest degradation.
    #[test]
    fn local_chunk_map_keys_are_the_cleaned_plan_spelling() {
        let wm = vec![WantedManifest {
            meta: meta("game"),
            files: vec![
                SophonChunkFile {
                    file: "./game/foo.dat".into(),
                    chunks: vec![chunk("c1", "d41d8cd98f00b204e9800998ecf8427e", 0, 20)],
                    is_folder: false,
                    size: 20,
                    md5: "m1".into(),
                },
                SophonChunkFile {
                    file: "../escape.dat".into(),
                    chunks: vec![chunk("c2", "0cc175b9c0f1b6a831c399e269772661", 0, 20)],
                    is_folder: false,
                    size: 20,
                    md5: "m2".into(),
                },
            ],
        }];
        let map = build_local_chunk_map(&wm);
        assert!(
            map.contains_key("game/foo.dat"),
            "the key must be the plan's cleaned spelling: {:?}",
            map.keys().collect::<Vec<_>>()
        );
        assert!(!map.contains_key("./game/foo.dat"));
        assert!(
            map.keys().all(|k| k != "../escape.dat"),
            "a non-contained path must not enter the map"
        );
        assert_eq!(map.len(), 1);
    }

    /// The identity fold shares the reuse map's cleaned walk: folders,
    /// uncleanable paths, unparseable whole-file digests and negative
    /// sizes never enter it, the key is the cleaned plan spelling, the
    /// digest is parsed once (case-insensitively), and the first usable
    /// occurrence per rel wins — an invalid first entry does not block
    /// a later valid one, and a valid first entry is not replaced by a
    /// later duplicate.
    #[test]
    fn file_identities_skip_unusable_entries_and_keep_the_first_usable() {
        fn entry(file: &str, md5: &str, size: i64) -> SophonChunkFile {
            SophonChunkFile {
                file: file.into(),
                chunks: Vec::new(),
                is_folder: false,
                size,
                md5: md5.into(),
            }
        }
        const A: &str = "d41d8cd98f00b204e9800998ecf8427e";
        const B: &str = "0cc175b9c0f1b6a831c399e269772661";
        let files = [
            // Invalid first spelling of a rel: skipped, so the valid
            // second entry below is the first *usable* occurrence.
            entry("game/retry.dat", "not-a-digest", 10),
            entry("./game/valid.dat", &A.to_uppercase(), 40),
            // Duplicate cleaned rel with different facts: first wins.
            entry("game//valid.dat", B, 99),
            entry("game/retry.dat", B, 10),
            SophonChunkFile {
                file: "dir/".into(),
                chunks: Vec::new(),
                is_folder: true,
                size: 0,
                md5: A.into(),
            },
            entry("../escape.dat", A, 20),
            entry("game/negative.dat", A, -1),
        ];
        let identities = file_identities_from_files(files.iter());
        let expected: OldFileMap = [
            (
                "game/valid.dat".to_string(),
                OldFile {
                    md5: digest(A),
                    size: 40,
                },
            ),
            (
                "game/retry.dat".to_string(),
                OldFile {
                    md5: digest(B),
                    size: 10,
                },
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(identities, expected);
    }
}
