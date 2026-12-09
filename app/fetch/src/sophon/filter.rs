//! Filter manifests: drop res_category ignores + non-selected audio fields (Starward parity).
//! NOTE(starward-parity): the `len is 5 or 10 && contains('-')` audio heuristic
//! (`zh-cn` / `mini-zh-cn`) and the audio re-add loop that bypasses the ignore
//! set are both verbatim ports of `GetAvailableGameSophonChunkManifests` — the
//! heuristic is fragile upstream, but diverging here would break parity.
//! Do not "fix" without checking upstream first. The length is counted in
//! characters: the measured fields are ASCII codes, where the counts agree,
//! and a multibyte name is then not misread as a 5- or 10-character code by
//! its byte count alone.
//! Starward parity (pinned checkout): `GamePackageService.GetAvailableGameSophonChunkManifests`
//! (`rg -n 'GetAvailableGameSophonChunkManifests|GetAvaliableGameSophonPatchManifests'
//! reference-projects/Starward/src/Starward.RPC/GameInstall/GamePackageService.cs`).
//! `docs/01` owns the pinned-checkout/head-tree caveat.
//! Audio fields look like `zh-cn` (len 5 with '-') or `mini-zh-cn` (len 10 with '-').
use std::collections::HashSet;

use crate::hyp::{ChunkBuild, ChunkManifestMeta, PatchBuild, PatchManifestMeta};

/// The shared keep predicate, before selected audio is re-added.
///
/// Both manifest families carry the same two ignore keys (`matching_field` and
/// `category_id`) and the same audio heuristic. Keeping the decision here is
/// what stops the chunk and patch filters from drifting: Starward applies the
/// same `GetAvaliable…Manifests` rule to both, including the audio re-add loop
/// that deliberately bypasses the ignore set.
fn keep_manifest(field: &str, category_id: &str, ignore: &HashSet<String>) -> bool {
    if ignore.contains(field) || ignore.contains(category_id) {
        return false;
    }
    // audio/mini -> re-add only if selected; the length is a character
    // count, so a multibyte name is judged by the shape `xx-xx` would have
    // in characters, not by how many bytes its letters occupy.
    let chars = field.chars().count();
    !((chars == 5 || chars == 10) && field.contains('-'))
}

/// The coordinates that together name one fetched manifest: its selection
/// fields, the manifest blob's id and checksum, and the download
/// prefix(es) this tool actually fetches under it — the manifest prefix
/// always, plus the chunk prefix for the chunk family. The patch family's
/// `diff_download` prefix is never fetched, so it is not part of the
/// identity (its slot repeats the manifest prefix). Two entries with
/// these coordinates in common fetch the same blob under the same
/// subsystem, so selecting both would only fetch and list it twice; an
/// entry differing in any coordinate — a different manifest id under the
/// same field, say — is a distinct manifest and stays selected.
type ManifestIdentity<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, &'a str);

/// Run the one selection rule over either manifest family.
///
/// The two DTOs share no trait, so `key` projects the fields the rule reads
/// and the [`ManifestIdentity`] it deduplicates on; the pass that re-adds
/// selected audio is the same in both cases too. The passes share one
/// seen-set, so a manifest the keep pass already selected is not pushed
/// again by the audio pass merely for also being named there, and a
/// repeated server entry (same identity twice in the array) is selected
/// once, at its first occurrence. The keep pass still comes first, so the
/// result order is the keep-pass order followed by any audio-only picks in
/// array order.
fn select_by<'a, T>(
    manifests: &'a [T],
    key: impl Fn(&'a T) -> (&'a str, &'a str, ManifestIdentity<'a>),
    audio_langs: &HashSet<String>,
    ignore: &HashSet<String>,
) -> Vec<&'a T> {
    let mut out: Vec<&T> = Vec::new();
    let mut seen: HashSet<ManifestIdentity<'_>> = HashSet::new();
    for m in manifests {
        let (field, category_id, identity) = key(m);
        if keep_manifest(field, category_id, ignore) && seen.insert(identity) {
            out.push(m);
        }
    }
    for m in manifests {
        let (field, _, identity) = key(m);
        if audio_langs.contains(field) && seen.insert(identity) {
            out.push(m);
        }
    }
    out
}

/// Filter chunk manifests: drop res_category ignores + non-selected audio fields (Starward parity).
pub fn select_manifests<'a>(
    build: &'a ChunkBuild,
    audio_langs: &HashSet<String>,
    ignore: &HashSet<String>,
) -> Vec<&'a ChunkManifestMeta> {
    select_by(
        &build.manifests,
        |m| {
            (
                m.matching_field.as_str(),
                m.category_id.as_str(),
                (
                    m.matching_field.as_str(),
                    m.category_id.as_str(),
                    m.manifest.id.as_str(),
                    m.manifest.checksum.as_str(),
                    m.manifest_download.url_prefix.as_str(),
                    m.chunk_download.url_prefix.as_str(),
                ),
            )
        },
        audio_langs,
        ignore,
    )
}

/// Filter patch manifests with exactly the rule [`select_manifests`] uses.
///
/// NOTE(starward-parity): Starward's `GetAvaliableGameSophonPatchManifests` is
/// the same loop as its chunk-manifest counterpart, so both DTOs go through
/// the private `select_by` helper. `diff_download` is never part of the selection.
pub fn select_patch_manifests<'a>(
    build: &'a PatchBuild,
    audio_langs: &HashSet<String>,
    ignore: &HashSet<String>,
) -> Vec<&'a PatchManifestMeta> {
    select_by(
        &build.manifests,
        |m| {
            (
                m.matching_field.as_str(),
                m.category_id.as_str(),
                (
                    m.matching_field.as_str(),
                    m.category_id.as_str(),
                    m.manifest.id.as_str(),
                    m.manifest.checksum.as_str(),
                    m.manifest_download.url_prefix.as_str(),
                    // `diff_download` is never fetched (see the note
                    // above), so it must not split the identity: the
                    // manifest prefix repeats in its slot.
                    m.manifest_download.url_prefix.as_str(),
                ),
            )
        },
        audio_langs,
        ignore,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hyp::{
        ChunkBuild, ChunkManifestMeta, ManifestFile, ManifestUrl, PatchBuild, PatchManifestMeta,
    };
    use std::collections::HashSet;

    fn meta(field: &str) -> ChunkManifestMeta {
        ChunkManifestMeta {
            category_id: field.to_string(),
            category_name: field.to_string(),
            matching_field: field.to_string(),
            manifest: ManifestFile::default(),
            chunk_download: ManifestUrl::default(),
            manifest_download: ManifestUrl::default(),
        }
    }

    /// A manifest whose fetched blob coordinates are spelled out, so two
    /// entries can be told apart by identity (or made identical).
    fn meta_with_coords(field: &str, id: &str) -> ChunkManifestMeta {
        let mut m = meta(field);
        m.manifest.id = id.into();
        m.manifest.checksum = format!("checksum-{id}");
        m.manifest_download.url_prefix = format!("https://manifest.test/{id}");
        m.chunk_download.url_prefix = format!("https://chunk.test/{id}");
        m
    }

    fn patch_meta(field: &str) -> PatchManifestMeta {
        PatchManifestMeta {
            category_id: field.to_string(),
            category_name: field.to_string(),
            matching_field: field.to_string(),
            manifest: ManifestFile::default(),
            diff_download: ManifestUrl::default(),
            manifest_download: ManifestUrl::default(),
        }
    }

    #[test]
    fn manifest_filter_audio_and_ignore() {
        let build = ChunkBuild {
            build_id: "b".into(),
            tag: "5.0".into(),
            manifests: vec![meta("game"), meta("en-us"), meta("ja-jp"), meta("10302")],
        };
        let audio: HashSet<String> = ["en-us".to_string()].into_iter().collect();
        let ignore: HashSet<String> = ["10302".to_string()].into_iter().collect();
        let sel = select_manifests(&build, &audio, &ignore);
        let fields: Vec<_> = sel.iter().map(|m| m.matching_field.as_str()).collect();
        assert_eq!(fields, vec!["game", "en-us"]);
    }

    /// The patch filter must mirror the chunk filter above: game + selected
    /// audio, unselected audio dropped, ignored category dropped. This pins the
    /// shared predicate used by the patch-delete union.
    #[test]
    fn patch_manifest_filter_matches_the_chunk_filter() {
        let build = PatchBuild {
            build_id: "b".into(),
            patch_id: "p".into(),
            tag: "5.0".into(),
            manifests: vec![
                patch_meta("game"),
                patch_meta("en-us"),
                patch_meta("ja-jp"),
                patch_meta("10302"),
            ],
        };
        let audio: HashSet<String> = ["en-us".to_string()].into_iter().collect();
        let ignore: HashSet<String> = ["10302".to_string()].into_iter().collect();
        let sel = select_patch_manifests(&build, &audio, &ignore);
        let fields: Vec<_> = sel.iter().map(|m| m.matching_field.as_str()).collect();
        assert_eq!(fields, vec!["game", "en-us"]);

        // Same rule even when the selected audio field is also in the ignore
        // set: the re-add loop bypasses ignores in both families (Starward parity).
        let audio: HashSet<String> = ["en-us".to_string()].into_iter().collect();
        let ignore: HashSet<String> = ["en-us".to_string(), "10302".to_string()]
            .into_iter()
            .collect();
        let sel = select_patch_manifests(&build, &audio, &ignore);
        let fields: Vec<_> = sel.iter().map(|m| m.matching_field.as_str()).collect();
        assert_eq!(fields, vec!["game", "en-us"]);
    }

    /// A manifest that passes the keep rule *and* is named in the audio set
    /// must be selected once, not once per pass. Canonical audio codes are
    /// audio-shaped, so the keep pass drops them first; a non-audio-shaped
    /// name in the audio set is the overlap the two passes used to double.
    #[test]
    fn a_manifest_selected_by_both_rules_is_selected_once() {
        let build = ChunkBuild {
            build_id: "b".into(),
            tag: "5.0".into(),
            manifests: vec![meta("game"), meta("en-us"), meta("ja-jp")],
        };
        let audio: HashSet<String> = ["game".to_string(), "en-us".to_string()]
            .into_iter()
            .collect();
        let ignore = HashSet::new();
        let sel = select_manifests(&build, &audio, &ignore);
        let fields: Vec<_> = sel.iter().map(|m| m.matching_field.as_str()).collect();
        assert_eq!(fields, vec!["game", "en-us"]);
    }

    /// A repeated server entry fetches the same blob twice under the old
    /// two-pass rule. The selection is deduplicated by the coordinates the
    /// fetch uses (field, category, manifest id and checksum, and both
    /// download prefixes), first occurrence winning and order preserved,
    /// while a same-field entry naming a different blob stays selected.
    #[test]
    fn a_repeated_server_entry_is_selected_once_but_a_distinct_blob_is_kept() {
        let same_game = meta_with_coords("game", "m1");
        let other_game = meta_with_coords("game", "m2");
        let same_audio = meta_with_coords("en-us", "m3");
        let build = ChunkBuild {
            build_id: "b".into(),
            tag: "5.0".into(),
            manifests: vec![
                same_game.clone(),
                same_game,
                other_game,
                same_audio.clone(),
                same_audio,
            ],
        };
        let audio: HashSet<String> = ["en-us".to_string()].into_iter().collect();
        let ignore = HashSet::new();
        let sel = select_manifests(&build, &audio, &ignore);
        let chosen: Vec<_> = sel
            .iter()
            .map(|m| (m.matching_field.as_str(), m.manifest.id.as_str()))
            .collect();
        assert_eq!(
            chosen,
            vec![("game", "m1"), ("game", "m2"), ("en-us", "m3")]
        );
    }

    /// The audio shape is measured in characters, not bytes: a five-byte
    /// name of four characters is not the `xx-xx` shape, and a five-character
    /// name with a hyphen is, however many bytes its letters take. The
    /// production vocabulary is ASCII, where the measures agree; counting
    /// characters keeps a multibyte name from being misread by byte accident.
    #[test]
    fn the_audio_shape_counts_characters_not_bytes() {
        let build = ChunkBuild {
            build_id: "b".into(),
            tag: "5.0".into(),
            // "éééé-" is 5 characters (9 bytes); "éab-" is 4 characters (5 bytes).
            manifests: vec![meta("éééé-"), meta("éab-"), meta("game")],
        };
        let ignore = HashSet::new();
        let sel = select_manifests(&build, &HashSet::new(), &ignore);
        let fields: Vec<_> = sel.iter().map(|m| m.matching_field.as_str()).collect();
        assert_eq!(
            fields,
            vec!["éab-", "game"],
            "the 5-character hyphenated name is audio-shaped and dropped unselected"
        );

        let audio: HashSet<String> = ["éééé-".to_string()].into_iter().collect();
        let sel = select_manifests(&build, &audio, &ignore);
        let fields: Vec<_> = sel.iter().map(|m| m.matching_field.as_str()).collect();
        assert_eq!(
            fields,
            vec!["éab-", "game", "éééé-"],
            "selected, the audio-shaped name is re-added after the keep pass"
        );
    }

    /// The patch family deduplicates under the same shared rule: a repeated
    /// entry, and an entry named by both passes, is selected once. The
    /// unfetched `diff_download` prefix does not split the identity: an
    /// entry differing only there still fetches the same manifest blob.
    #[test]
    fn patch_selection_deduplicates_repeated_and_audio_named_entries() {
        let mut game_other_diff = patch_meta("game");
        game_other_diff.diff_download.url_prefix = "https://diff.test/other".into();
        let build = PatchBuild {
            build_id: "b".into(),
            patch_id: "p".into(),
            tag: "5.0".into(),
            manifests: vec![
                patch_meta("game"),
                patch_meta("game"),
                game_other_diff,
                patch_meta("en-us"),
                patch_meta("en-us"),
            ],
        };
        let audio: HashSet<String> = ["game".to_string(), "en-us".to_string()]
            .into_iter()
            .collect();
        let ignore = HashSet::new();
        let sel = select_patch_manifests(&build, &audio, &ignore);
        let fields: Vec<_> = sel.iter().map(|m| m.matching_field.as_str()).collect();
        assert_eq!(fields, vec!["game", "en-us"]);
    }
}
