//! Pure patch-candidate selection: which single-file diff, if any, a
//! planned file could be patched from.
//!
//! The selection is a pure function of the decoded patch manifests and
//! the local version tag. It copies the chosen diff's facts into
//! [`PatchCandidate`] plain values, so no protobuf type leaks into the
//! facade's per-file context; the executor in the facade applies its
//! gates (mode, wire estimate, source and slice digests, temp space)
//! over those values. Fetching manifests and bundles stays with the
//! caller — this module decides, it does not fetch.

use std::collections::HashMap;

use girpr_proto::{SophonDiffFile, SophonPatchManifest};

/// The one diff a planned file may be patched from, as plain values.
///
/// Every field is copied from the chosen `SophonDiffFile` (plus the
/// manifest's `patch_mode`) without interpretation: the numeric fields
/// keep their manifest spellings (`i64`, sign included) and saturation
/// or refusal is the executor's gate, not this leaf's. `encryption` and
/// `compression` are the manifest-level download facts the caller
/// fills in from the patch-build fetch's descriptor after selection;
/// proto patch manifests carry neither, so selection leaves them
/// `None` (absent) and the executor's gates read absent as "nothing
/// declared".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchCandidate {
    /// The manifest's patch mode: 0 = literal copy, 1 = grouped with 0
    /// in the proto comment but never observed, 2 = HDIFF13.
    pub patch_mode: i32,
    /// The diff file's id (bundle addressing is the fetch's concern).
    pub diff_id: String,
    /// Declared size of the diff file itself.
    pub diff_file_size: i64,
    /// Expected MD5 of the whole diff file (the bundle object this
    /// slice is cut from), when the manifest carries one.
    pub diff_file_md5: String,
    /// Offset of the slice inside its bundle object.
    pub diff_offset: i64,
    /// Length of the slice on the wire.
    pub diff_length: i64,
    /// The file the diff applies from, when the diff is not against an
    /// empty old. Empty means that declaration is absent.
    pub original_file_name: String,
    /// Declared size of the original (old) file.
    pub original_file_size: i64,
    /// Expected MD5 of the original (old) file.
    pub original_file_md5: String,
    /// Download encryption declaration, filled in by the caller from
    /// the patch-build fetch's descriptor after selection.
    pub encryption: Option<String>,
    /// Download compression declaration, filled in the same way.
    pub compression: Option<String>,
}

impl PatchCandidate {
    fn from_diff_file(diff_file: &SophonDiffFile, patch_mode: i32) -> Self {
        Self {
            patch_mode,
            diff_id: diff_file.id.clone(),
            diff_file_size: diff_file.diff_file_size,
            diff_file_md5: diff_file.diff_file_md5.clone(),
            diff_offset: diff_file.diff_offset,
            diff_length: diff_file.diff_length,
            original_file_name: diff_file.original_file_name.clone(),
            original_file_size: diff_file.original_file_size,
            original_file_md5: diff_file.original_file_md5.clone(),
            encryption: None,
            compression: None,
        }
    }
}

/// Select at most one [`PatchCandidate`] per patch file, keyed by the
/// patch file's manifest spelling of its path.
///
/// For each `SophonPatchFile`, the **first** `SophonDiffInfo` whose
/// `tag` equals `local_tag` decides (the reference launchers'
/// first-match rule): if that entry carries no `diff_file`, the file
/// gets no candidate and later entries are not consulted. Across
/// manifests and patch files, the first candidate selected for a path
/// wins; a later manifest naming the same path does not replace it.
/// A file with no matching entry, or an empty manifest list, simply
/// has no candidate — that is the ordinary "patch does not apply here"
/// answer, not an error.
pub fn select_patch_candidates(
    manifests: &[SophonPatchManifest],
    local_tag: &str,
) -> HashMap<String, PatchCandidate> {
    let mut out: HashMap<String, PatchCandidate> = HashMap::new();
    for manifest in manifests {
        for patch_file in &manifest.patch_files {
            if out.contains_key(&patch_file.file) {
                continue;
            }
            let Some(info) = patch_file.diffs.iter().find(|d| d.tag == local_tag) else {
                continue;
            };
            let Some(diff_file) = &info.diff_file else {
                continue;
            };
            out.insert(
                patch_file.file.clone(),
                PatchCandidate::from_diff_file(diff_file, manifest.patch_mode),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use girpr_proto::{SophonDiffFile, SophonDiffInfo, SophonPatchFile};

    use super::*;

    fn diff_file(id: &str) -> SophonDiffFile {
        SophonDiffFile {
            id: id.into(),
            tag: "unused".into(),
            build_id: "build".into(),
            diff_file_size: 111,
            diff_file_md5: "bundle-md5".into(),
            diff_offset: 4096,
            diff_length: 222,
            original_file_name: "old.dat".into(),
            original_file_size: 333,
            original_file_md5: "old-md5".into(),
        }
    }

    fn info(tag: &str, diff_file: Option<SophonDiffFile>) -> SophonDiffInfo {
        SophonDiffInfo {
            tag: tag.into(),
            diff_file,
        }
    }

    fn manifest(patch_mode: i32, files: Vec<SophonPatchFile>) -> SophonPatchManifest {
        SophonPatchManifest {
            patch_files: files,
            delete_tags: Vec::new(),
            patch_mode,
        }
    }

    fn patch_file(file: &str, diffs: Vec<SophonDiffInfo>) -> SophonPatchFile {
        SophonPatchFile {
            file: file.into(),
            size: 999,
            md5: "file-md5".into(),
            diffs,
        }
    }

    /// The entry whose tag is the local version is picked, and every
    /// candidate field is that entry's `diff_file` copied verbatim,
    /// with the manifest's patch mode alongside.
    #[test]
    fn the_local_tag_entry_is_picked_and_copied_verbatim() {
        let manifests = vec![manifest(
            2,
            vec![patch_file(
                "game/a.dat",
                vec![
                    info("4.5.0", Some(diff_file("from-4.5"))),
                    info("4.6.0", Some(diff_file("from-4.6"))),
                ],
            )],
        )];

        let picked = select_patch_candidates(&manifests, "4.6.0");

        assert_eq!(picked.len(), 1);
        let candidate = &picked["game/a.dat"];
        assert_eq!(candidate.patch_mode, 2);
        assert_eq!(candidate.diff_id, "from-4.6");
        assert_eq!(candidate.diff_file_size, 111);
        assert_eq!(candidate.diff_file_md5, "bundle-md5");
        assert_eq!(candidate.diff_offset, 4096);
        assert_eq!(candidate.diff_length, 222);
        assert_eq!(candidate.original_file_name, "old.dat");
        assert_eq!(candidate.original_file_size, 333);
        assert_eq!(candidate.original_file_md5, "old-md5");
        assert_eq!(candidate.encryption, None);
        assert_eq!(candidate.compression, None);
    }

    /// No entry carries the local tag: no candidate, and that is not an
    /// error. An empty manifest list selects nothing the same way.
    #[test]
    fn a_missing_tag_selects_nothing() {
        let manifests = vec![manifest(
            0,
            vec![patch_file(
                "game/a.dat",
                vec![info("4.5.0", Some(diff_file("from-4.5")))],
            )],
        )];
        assert!(select_patch_candidates(&manifests, "4.6.0").is_empty());
        assert!(select_patch_candidates(&[], "4.6.0").is_empty());
    }

    /// First-entry semantics: the first entry matching the local tag
    /// decides. When it carries no `diff_file`, the file gets no
    /// candidate even though a later entry with the same tag does.
    #[test]
    fn the_first_matching_entry_decides_even_when_its_diff_file_is_empty() {
        let manifests = vec![manifest(
            2,
            vec![patch_file(
                "game/a.dat",
                vec![
                    info("4.6.0", None),
                    info("4.6.0", Some(diff_file("second"))),
                ],
            )],
        )];
        assert!(select_patch_candidates(&manifests, "4.6.0").is_empty());
    }

    /// Two entries with the local tag: the first one's diff is the
    /// candidate, verbatim.
    #[test]
    fn a_duplicate_local_tag_picks_the_first_entry() {
        let manifests = vec![manifest(
            2,
            vec![patch_file(
                "game/a.dat",
                vec![
                    info("4.6.0", Some(diff_file("first"))),
                    info("4.6.0", Some(diff_file("second"))),
                ],
            )],
        )];
        let picked = select_patch_candidates(&manifests, "4.6.0");
        assert_eq!(picked["game/a.dat"].diff_id, "first");
    }

    /// Across manifests, the first candidate selected for a path wins;
    /// a later manifest's entry for the same path — even under a
    /// different patch mode — does not replace it. Other paths in the
    /// later manifest still select.
    #[test]
    fn the_first_candidate_for_a_path_wins_across_manifests() {
        let manifests = vec![
            manifest(
                2,
                vec![patch_file(
                    "game/a.dat",
                    vec![info("4.6.0", Some(diff_file("first-manifest")))],
                )],
            ),
            manifest(
                0,
                vec![
                    patch_file(
                        "game/a.dat",
                        vec![info("4.6.0", Some(diff_file("second-manifest")))],
                    ),
                    patch_file("game/b.dat", vec![info("4.6.0", Some(diff_file("b-diff")))]),
                ],
            ),
        ];

        let picked = select_patch_candidates(&manifests, "4.6.0");

        assert_eq!(picked.len(), 2);
        assert_eq!(picked["game/a.dat"].diff_id, "first-manifest");
        assert_eq!(picked["game/a.dat"].patch_mode, 2);
        assert_eq!(picked["game/b.dat"].diff_id, "b-diff");
        assert_eq!(picked["game/b.dat"].patch_mode, 0);
    }
}
