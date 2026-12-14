//! Manifest selection: which of a build's manifests a run fetches.
//!
//! The primary rule is upstream's category rule: a category matches under
//! the FULL scenario, is not dropped by the `matching_field` ignore gate,
//! and is either RESOURCE or selected AUDIO; build entries whose
//! `category_id` matched are selected in build order. Starward parity at
//! `reference-projects/Starward`
//! @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`:
//! `GameConfigService.GetMatchedCategoryIds` and
//! `GameConfigService.MatcheAudioLanguage` in
//! `src/Starward.GameInstall/GameConfigService.cs` (lines 336-376), with
//! the ignore set sourced by
//! `GameConfigService.GetIgnoreMatchingFieldsAsync` (lines 305-324), whose
//! entries are `matching_field` spellings, not category ids.
//!
//! Girpr deviations around that rule, all deliberate:
//!
//! - no categories (absent, `null`, or `[]` on the branch package — all
//!   three collapse to empty in the DTO) falls back to the pre-category
//!   heuristic below, verbatim, with one `warn!` per selection call.
//!   Upstream parses `null` fine (a non-nullable `List` under STJ
//!   defaults) and then throws a `NullReferenceException` in
//!   `GetMatchedCategoryIds` (`foreach package.Categories`,
//!   `item.Scenarios.Contains`, no null guards) — a crash unlikely to
//!   be intended, deviated from deliberately. This top-level `null`
//!   tolerance supersedes the earlier parse-error decision (2026-12-15);
//! - categories present but selecting nothing, or no RESOURCE manifest,
//!   is a hard error instead of a silent zero plan;
//! - a category whose `scenarios` is null or empty reads as FULL (a
//!   girpr-side tolerance inside the category, unchanged; upstream's
//!   null handling is on the scenario parameter, not the entry list);
//! - a chunk build with no manifests at all is an error, while a patch
//!   build with none is an empty success;
//! - selected entries are deduplicated by [`ManifestIdentity`], first
//!   occurrence winning (upstream has no such dedup; it is harmless).
//!
//! The fallback heuristic is today's rule kept verbatim: drop ignores
//! (field or category id) and audio-shaped fields, then re-add selected
//! audio. Its length test counts characters; the measured fields are
//! ASCII codes, where the counts agree, and a multibyte name is then not
//! misread as a 5- or 10-character code by its byte count alone.
use std::collections::HashSet;

use anyhow::Result;
use girpr_audio_language::AudioCode;

use crate::hyp::{
    CATEGORY_SCENARIO_FULL, CATEGORY_TYPE_AUDIO, CATEGORY_TYPE_RESOURCE, ChunkBuild,
    ChunkManifestMeta, GameBranchCategory, PatchBuild, PatchManifestMeta,
};

/// The shared keep predicate of the fallback heuristic, before selected
/// audio is re-added.
///
/// Both manifest families carry the same two ignore keys (`matching_field` and
/// `category_id`) and the same audio heuristic. Keeping the decision here is
/// what stops the chunk and patch fallbacks from drifting. This predicate is
/// fallback-only: the category rule matches ignores against the category's
/// `matching_field` alone, checked before type and audio.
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

/// The fallback selection (categories absent, null-collapsed, or empty):
/// today's heuristic verbatim over either manifest family — keep pass,
/// then the audio re-add pass that bypasses the ignore set. One seen-set
/// is shared by both passes, so a manifest is pushed once, at its first
/// occurrence, and the result order is keep-pass order followed by
/// audio-only picks.
fn select_by_fallback<'a, T>(
    manifests: &'a [T],
    key: impl Fn(&'a T) -> (&'a str, &'a str, ManifestIdentity<'a>),
    audio_langs: &HashSet<AudioCode>,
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
        // The field is the server's spelling, so it crosses into the
        // selection through the canonical-code lookup; a spelling that is
        // not one of the four codes selects nothing here.
        let selected =
            AudioCode::from_canonical_str(field).is_some_and(|code| audio_langs.contains(&code));
        if selected && seen.insert(identity) {
            out.push(m);
        }
    }
    out
}

/// Whether a category belongs to the FULL scenario: an explicit FULL
/// entry, or a null/absent/empty scenario list (girpr's tolerance, read
/// as FULL). A BASE-only category never matches a FULL selection.
fn is_full_scenario(category: &GameBranchCategory) -> bool {
    match &category.scenarios {
        None => true,
        Some(scenarios) => {
            scenarios.is_empty() || scenarios.iter().any(|s| s == CATEGORY_SCENARIO_FULL)
        }
    }
}

/// Whether an AUDIO category's field names a selected language: the
/// field is non-empty, the selection is non-empty, and the field
/// contains a selected canonical code (`zh-cn` / `en-us` / `ja-jp` /
/// `ko-kr`, via [`AudioCode::as_str`]) — upstream's `Contains` check.
fn matches_audio_language(field: &str, audio_langs: &HashSet<AudioCode>) -> bool {
    !field.is_empty()
        && !audio_langs.is_empty()
        && audio_langs.iter().any(|code| field.contains(code.as_str()))
}

/// Compute the matched category ids, and among them the ids matched via a
/// RESOURCE category. The scenario gate runs first, then the ignore gate
/// (`matching_field` only), then the type/audio gate.
fn matched_category_ids(
    categories: &[GameBranchCategory],
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
) -> (HashSet<String>, HashSet<String>) {
    let mut matched: HashSet<String> = HashSet::new();
    let mut resource: HashSet<String> = HashSet::new();
    for category in categories {
        if !is_full_scenario(category) {
            continue;
        }
        if ignore.contains(&category.matching_field) {
            continue;
        }
        if category.category_type == CATEGORY_TYPE_RESOURCE {
            matched.insert(category.category_id.clone());
            resource.insert(category.category_id.clone());
        } else if category.category_type == CATEGORY_TYPE_AUDIO
            && matches_audio_language(&category.matching_field, audio_langs)
        {
            matched.insert(category.category_id.clone());
        }
    }
    (matched, resource)
}

/// Run the one selection rule over either manifest family: the category
/// rule when `categories` is non-empty, the fallback heuristic when it
/// is empty, and a hard error for the present-but-faulty shapes. A chunk
/// build (`allow_empty_build == false`) also refuses an empty manifest
/// list outright; a patch build may be empty.
fn select_core<'a, T>(
    manifests: &'a [T],
    key: impl Fn(&'a T) -> (&'a str, &'a str, ManifestIdentity<'a>),
    categories: &[GameBranchCategory],
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
    family: &'static str,
    allow_empty_build: bool,
) -> Result<Vec<&'a T>> {
    if manifests.is_empty() && !allow_empty_build {
        return Err(anyhow::anyhow!(
            "{family} manifest selection failed: chunk build has 0 manifests \
             (manifests received=0, categories received={}, selected=0)",
            categories.len()
        ));
    }
    if categories.is_empty() {
        tracing::warn!(
            family,
            manifests = manifests.len(),
            "branch package carries no categories; falling back to the \
             pre-category manifest selection heuristic"
        );
        return Ok(select_by_fallback(manifests, key, audio_langs, ignore));
    }
    let (matched, resource_ids) = matched_category_ids(categories, audio_langs, ignore);
    let mut out: Vec<&T> = Vec::new();
    let mut seen: HashSet<ManifestIdentity<'_>> = HashSet::new();
    for m in manifests {
        let (_, category_id, identity) = key(m);
        if matched.contains(category_id) && seen.insert(identity) {
            out.push(m);
        }
    }
    let has_resource = out.iter().any(|m| resource_ids.contains(key(m).1));
    if !manifests.is_empty() && (out.is_empty() || !has_resource) {
        return Err(anyhow::anyhow!(
            "{family} manifest selection selected {} of {} manifests from {} categories \
             under scenario {CATEGORY_SCENARIO_FULL}: present categories selected \
             no RESOURCE manifest",
            out.len(),
            manifests.len(),
            categories.len()
        ));
    }
    Ok(out)
}

/// Filter chunk manifests by the category rule (or the no-categories
/// fallback heuristic). See the module doc for the deviations; the
/// internal scenario is always FULL.
pub fn select_manifests<'a>(
    build: &'a ChunkBuild,
    categories: &[GameBranchCategory],
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
) -> Result<Vec<&'a ChunkManifestMeta>> {
    select_core(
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
        categories,
        audio_langs,
        ignore,
        "chunk",
        false,
    )
}

/// Filter patch manifests with exactly the rule [`select_manifests`] uses.
///
/// `diff_download` is never part of the selection or the dedup identity:
/// it names the patch bundle, which this tool never fetches as a manifest
/// blob. An empty patch build is an empty success, not an error.
pub fn select_patch_manifests<'a>(
    build: &'a PatchBuild,
    categories: &[GameBranchCategory],
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
) -> Result<Vec<&'a PatchManifestMeta>> {
    select_core(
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
        categories,
        audio_langs,
        ignore,
        "patch",
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hyp::{
        CATEGORY_SCENARIO_BASE, ChunkBuild, ChunkManifestMeta, GameBranchPackage, ManifestFile,
        ManifestUrl, PatchBuild, PatchManifestMeta,
    };
    use std::collections::HashSet;

    fn meta(field: &str) -> ChunkManifestMeta {
        meta_with_id(field, field)
    }

    /// A manifest whose `category_id` is spelled independently of its
    /// `matching_field`, as live payloads spell them.
    fn meta_with_id(field: &str, category_id: &str) -> ChunkManifestMeta {
        ChunkManifestMeta {
            category_id: category_id.to_string(),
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

    fn cat(
        category_id: &str,
        matching_field: &str,
        category_type: &str,
        scenarios: Option<Vec<&str>>,
    ) -> GameBranchCategory {
        GameBranchCategory {
            category_id: category_id.to_string(),
            matching_field: matching_field.to_string(),
            category_type: category_type.to_string(),
            scenarios: scenarios.map(|list| list.into_iter().map(ToString::to_string).collect()),
        }
    }

    fn full_resource(category_id: &str, matching_field: &str) -> GameBranchCategory {
        cat(
            category_id,
            matching_field,
            CATEGORY_TYPE_RESOURCE,
            Some(vec![CATEGORY_SCENARIO_FULL]),
        )
    }

    fn full_audio(category_id: &str, matching_field: &str) -> GameBranchCategory {
        cat(
            category_id,
            matching_field,
            CATEGORY_TYPE_AUDIO,
            Some(vec![CATEGORY_SCENARIO_FULL]),
        )
    }

    fn chunk_build(manifests: Vec<ChunkManifestMeta>) -> ChunkBuild {
        ChunkBuild {
            build_id: "b".into(),
            tag: "5.0".into(),
            manifests,
        }
    }

    fn patch_build(manifests: Vec<PatchManifestMeta>) -> PatchBuild {
        PatchBuild {
            build_id: "b".into(),
            patch_id: "p".into(),
            tag: "5.0".into(),
            manifests,
        }
    }

    fn chunk_fields<'a>(sel: &[&'a ChunkManifestMeta]) -> Vec<&'a str> {
        sel.iter().map(|m| m.matching_field.as_str()).collect()
    }

    fn patch_fields<'a>(sel: &[&'a PatchManifestMeta]) -> Vec<&'a str> {
        sel.iter().map(|m| m.matching_field.as_str()).collect()
    }

    /// Fallback mode (no categories): the heuristic drops the ignored
    /// field and the unselected audio field, and keeps game + selected
    /// audio.
    #[test]
    fn manifest_filter_audio_and_ignore_in_fallback_mode() {
        let build = chunk_build(vec![
            meta("game"),
            meta("en-us"),
            meta("ja-jp"),
            meta("10302"),
        ]);
        let audio: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let ignore: HashSet<String> = ["10302".to_string()].into_iter().collect();
        let sel = select_manifests(&build, &[], &audio, &ignore).expect("fallback selects");
        assert_eq!(chunk_fields(&sel), vec!["game", "en-us"]);
    }

    /// Absent categories, an explicit `[]`, and a `null` list all collapse
    /// (in the DTO) to the same empty list, and all drive the identical
    /// fallback.
    #[test]
    fn absent_empty_and_null_categories_all_use_the_fallback_heuristic() {
        let build = chunk_build(vec![meta("game"), meta("en-us"), meta("ja-jp")]);
        let audio: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let ignore = HashSet::new();
        let absent_pkg = GameBranchPackage::default();
        assert!(absent_pkg.categories.is_empty());
        let null_pkg: GameBranchPackage =
            serde_json::from_str(r#"{"categories":null}"#).expect("null categories parse");
        assert!(null_pkg.categories.is_empty());
        let from_absent =
            select_manifests(&build, &absent_pkg.categories, &audio, &ignore).expect("fallback");
        let from_empty = select_manifests(&build, &[], &audio, &ignore).expect("fallback");
        let from_null =
            select_manifests(&build, &null_pkg.categories, &audio, &ignore).expect("fallback");
        assert_eq!(chunk_fields(&from_absent), vec!["game", "en-us"]);
        assert_eq!(chunk_fields(&from_empty), vec!["game", "en-us"]);
        assert_eq!(chunk_fields(&from_null), vec!["game", "en-us"]);
    }

    /// The fallback is today's heuristic verbatim, including the audio
    /// re-add loop that bypasses the ignore set — the deliberate
    /// difference from the category rule, where the same shape drops.
    #[test]
    fn fallback_mode_keeps_the_audio_readd_ignore_bypass() {
        let build = chunk_build(vec![meta("game"), meta("en-us")]);
        let audio: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let ignore: HashSet<String> = ["en-us".to_string()].into_iter().collect();
        let sel = select_manifests(&build, &[], &audio, &ignore).expect("fallback selects");
        assert_eq!(
            chunk_fields(&sel),
            vec!["game", "en-us"],
            "the fallback re-adds selected audio even when its field is ignored"
        );
    }

    /// The patch filter must mirror the chunk filter: game + selected
    /// audio, unselected audio dropped, ignored category dropped. This
    /// pins the shared predicate used by the patch-delete union.
    #[test]
    fn patch_manifest_filter_matches_the_chunk_filter() {
        let build = patch_build(vec![
            patch_meta("game"),
            patch_meta("en-us"),
            patch_meta("ja-jp"),
            patch_meta("10302"),
        ]);
        let categories = vec![
            full_resource("game", "game"),
            full_audio("en-us", "en-us"),
            full_audio("ja-jp", "ja-jp"),
            full_resource("10302", "10302"),
        ];
        let audio: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let ignore: HashSet<String> = ["10302".to_string()].into_iter().collect();
        let sel = select_patch_manifests(&build, &categories, &audio, &ignore)
            .expect("categories select game + audio");
        assert_eq!(patch_fields(&sel), vec!["game", "en-us"]);

        // Same rule even when the selected audio field is also in the
        // ignore set: the ignore gate runs before the audio check, so
        // the ignored audio category is now dropped (the old bypass is
        // gone in category mode).
        let ignore: HashSet<String> = ["en-us".to_string(), "10302".to_string()]
            .into_iter()
            .collect();
        let sel = select_patch_manifests(&build, &categories, &audio, &ignore)
            .expect("game still selects");
        assert_eq!(
            patch_fields(&sel),
            vec!["game"],
            "an ignored selected-audio category is dropped, not re-added"
        );
    }

    /// One RESOURCE and one selected AUDIO category each select their
    /// manifest exactly once; the unselected audio category selects none.
    #[test]
    fn game_and_selected_audio_are_each_selected_once() {
        let build = chunk_build(vec![meta("game"), meta("en-us"), meta("ja-jp")]);
        let categories = vec![
            full_resource("game", "game"),
            full_audio("en-us", "en-us"),
            full_audio("ja-jp", "ja-jp"),
        ];
        let audio: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let ignore = HashSet::new();
        let sel = select_manifests(&build, &categories, &audio, &ignore).expect("categories");
        assert_eq!(chunk_fields(&sel), vec!["game", "en-us"]);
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
        let build = chunk_build(vec![
            same_game.clone(),
            same_game,
            other_game,
            same_audio.clone(),
            same_audio,
        ]);
        let categories = vec![full_resource("game", "game"), full_audio("en-us", "en-us")];
        let audio: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let ignore = HashSet::new();
        let sel = select_manifests(&build, &categories, &audio, &ignore).expect("categories");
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
    /// This shape survives only in the fallback, so the test runs there.
    #[test]
    fn the_audio_shape_counts_characters_not_bytes_in_fallback_mode() {
        let build = chunk_build(vec![
            // "éééé-" is 5 characters (9 bytes); "éab-" is 4 characters (5 bytes).
            meta("éééé-"),
            meta("éab-"),
            meta("game"),
        ]);
        let ignore = HashSet::new();
        let sel = select_manifests(&build, &[], &HashSet::new(), &ignore).expect("fallback");
        assert_eq!(
            chunk_fields(&sel),
            vec!["éab-", "game"],
            "the 5-character hyphenated name is audio-shaped and dropped unselected"
        );
    }

    /// The patch family deduplicates under the same shared rule: a repeated
    /// entry is selected once. The unfetched `diff_download` prefix does not
    /// split the identity: an entry differing only there still fetches the
    /// same manifest blob. (Fallback mode here, category mode above.)
    #[test]
    fn patch_selection_deduplicates_repeated_entries() {
        let mut game_other_diff = patch_meta("game");
        game_other_diff.diff_download.url_prefix = "https://diff.test/other".into();
        let build = patch_build(vec![
            patch_meta("game"),
            patch_meta("game"),
            game_other_diff,
            patch_meta("en-us"),
            patch_meta("en-us"),
        ]);
        let audio: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let ignore = HashSet::new();
        let sel = select_patch_manifests(&build, &[], &audio, &ignore).expect("fallback");
        assert_eq!(patch_fields(&sel), vec!["game", "en-us"]);
    }

    /// Scenario gate first: an explicit FULL matches, as do a null list
    /// and an empty list (both read as FULL); a BASE-only category never
    /// matches a FULL selection, even when FULL also appears beside BASE
    /// in another entry.
    #[test]
    fn scenario_gate_full_null_and_empty_match_base_only_never_does() {
        let build = chunk_build(vec![
            meta("full"),
            meta("baseonly"),
            meta("nullscen"),
            meta("emptyscen"),
            meta("basefull"),
        ]);
        let categories = vec![
            cat(
                "full",
                "full",
                CATEGORY_TYPE_RESOURCE,
                Some(vec![CATEGORY_SCENARIO_FULL]),
            ),
            cat(
                "baseonly",
                "baseonly",
                CATEGORY_TYPE_RESOURCE,
                Some(vec![CATEGORY_SCENARIO_BASE]),
            ),
            cat("nullscen", "nullscen", CATEGORY_TYPE_RESOURCE, None),
            cat(
                "emptyscen",
                "emptyscen",
                CATEGORY_TYPE_RESOURCE,
                Some(vec![]),
            ),
            cat(
                "basefull",
                "basefull",
                CATEGORY_TYPE_RESOURCE,
                Some(vec![CATEGORY_SCENARIO_BASE, CATEGORY_SCENARIO_FULL]),
            ),
        ];
        let sel = select_manifests(&build, &categories, &HashSet::new(), &HashSet::new())
            .expect("resource categories select");
        assert_eq!(
            chunk_fields(&sel),
            vec!["full", "nullscen", "emptyscen", "basefull"]
        );
    }

    /// Ignore gate before type/audio, on the category's `matching_field`
    /// only: an ignored RESOURCE and an ignored selected AUDIO are both
    /// dropped, while an ignore entry naming a category *id* (not the
    /// field) excludes nothing.
    #[test]
    fn ignore_gate_runs_first_and_matches_matching_field_only() {
        let build = chunk_build(vec![
            meta_with_id("gamefield", "game-id"),
            meta_with_id("en-us", "en-id"),
            meta_with_id("keepfield", "keep-id"),
        ]);
        let categories = vec![
            full_resource("game-id", "gamefield"),
            full_audio("en-id", "en-us"),
            full_resource("keep-id", "keepfield"),
        ];
        let audio: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let ignore: HashSet<String> = [
            "gamefield".to_string(),
            "en-us".to_string(),
            "keep-id".to_string(),
        ]
        .into_iter()
        .collect();
        let sel = select_manifests(&build, &categories, &audio, &ignore).expect("keep selects");
        assert_eq!(
            chunk_fields(&sel),
            vec!["keepfield"],
            "only the field-ignored entries drop; the id-valued ignore matches nothing"
        );
    }

    /// Audio matching is upstream's `Contains`: a composite field
    /// containing a selected canonical code matches, a field naming an
    /// unselected code does not, an empty field never matches, and an
    /// empty audio selection matches no audio category at all.
    #[test]
    fn audio_category_matches_on_contains_of_a_selected_canonical_code() {
        let build = chunk_build(vec![
            meta_with_id("game", "game-id"),
            meta_with_id("pack-en-us", "audio-en"),
            meta_with_id("ja-jp", "audio-ja"),
            meta_with_id("", "audio-empty"),
        ]);
        let categories = vec![
            full_resource("game-id", "game"),
            full_audio("audio-en", "pack-en-us"),
            full_audio("audio-ja", "ja-jp"),
            full_audio("audio-empty", ""),
        ];
        let ignore = HashSet::new();
        let en: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let sel = select_manifests(&build, &categories, &en, &ignore).expect("game selects");
        assert_eq!(chunk_fields(&sel), vec!["game", "pack-en-us"]);

        let none: HashSet<AudioCode> = HashSet::new();
        let sel = select_manifests(&build, &categories, &none, &ignore).expect("game selects");
        assert_eq!(
            chunk_fields(&sel),
            vec!["game"],
            "an empty audio selection matches no audio category"
        );
    }

    /// Manifest ids no category names are ignored, category ids no
    /// manifest carries are ignored, and an unknown category type
    /// matches nothing.
    #[test]
    fn unmatched_manifest_ids_and_unknown_types_are_ignored() {
        let build = chunk_build(vec![meta("game"), meta("stray"), meta("other")]);
        let categories = vec![
            full_resource("game", "game"),
            full_resource("ghost", "ghost"),
            cat(
                "other",
                "other",
                "CATEGORY_TYPE_OTHER",
                Some(vec![CATEGORY_SCENARIO_FULL]),
            ),
        ];
        let sel = select_manifests(&build, &categories, &HashSet::new(), &HashSet::new())
            .expect("game selects");
        assert_eq!(chunk_fields(&sel), vec!["game"]);
    }

    /// Categories present but selecting nothing is a hard error with
    /// counts, never the fallback and never a silent zero plan.
    #[test]
    fn present_but_selecting_nothing_is_an_error() {
        let build = chunk_build(vec![meta("game"), meta("extra")]);
        let categories = vec![full_resource("ghost", "ghost")];
        let err = select_manifests(&build, &categories, &HashSet::new(), &HashSet::new())
            .expect_err("present-but-faulty categories must fail");
        let message = format!("{err:#}");
        assert!(message.contains("selected 0 of 2"), "{message}");
        assert!(message.contains("1 categories"), "{message}");
        assert!(message.contains("RESOURCE"), "{message}");
    }

    /// Categories selecting audio only (zero RESOURCE) is the same hard
    /// error: a game-only run with no game manifest must not proceed.
    #[test]
    fn present_but_audio_only_is_an_error() {
        let build = chunk_build(vec![meta("game"), meta("en-us")]);
        let categories = vec![full_audio("en-us", "en-us")];
        let audio: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let err = select_manifests(&build, &categories, &audio, &HashSet::new())
            .expect_err("audio-only selection must fail");
        let message = format!("{err:#}");
        assert!(message.contains("selected 1 of 2"), "{message}");
        assert!(message.contains("RESOURCE"), "{message}");
    }

    /// PD3: a chunk build with no manifests is an error in both modes;
    /// a patch build with none is an empty success in both modes.
    #[test]
    fn chunk_empty_build_is_an_error_patch_empty_build_is_not() {
        let categories = vec![full_resource("game", "game")];
        let empty_chunk = chunk_build(vec![]);
        let err = select_manifests(&empty_chunk, &categories, &HashSet::new(), &HashSet::new())
            .expect_err("an empty chunk build must fail");
        assert!(format!("{err:#}").contains("0 manifests"), "{err:#}");
        let err = select_manifests(&empty_chunk, &[], &HashSet::new(), &HashSet::new())
            .expect_err("an empty chunk build fails in fallback mode too");
        assert!(format!("{err:#}").contains("0 manifests"), "{err:#}");

        let empty_patch = patch_build(vec![]);
        let sel =
            select_patch_manifests(&empty_patch, &categories, &HashSet::new(), &HashSet::new())
                .expect("an empty patch build is an empty success");
        assert!(sel.is_empty());
        let sel = select_patch_manifests(&empty_patch, &[], &HashSet::new(), &HashSet::new())
            .expect("an empty patch build is an empty success in fallback mode too");
        assert!(sel.is_empty());
    }

    /// The live GI shape: a RESOURCE game category and AUDIO categories
    /// naming canonical codes, spelled with the full wire const names.
    /// Selected audio joins the game manifest in build order (not
    /// category order); with no audio selected only the game remains.
    #[test]
    fn gi_shaped_package_selects_game_and_selected_audio_like_the_live_probe() {
        let build = chunk_build(vec![
            meta_with_id("game", "10016"),
            meta_with_id("en-us", "10018"),
            meta_with_id("ja-jp", "10020"),
        ]);
        // Audio listed first on purpose: selection order is build order.
        let categories = vec![
            cat(
                "10018",
                "en-us",
                "CATEGORY_TYPE_AUDIO",
                Some(vec!["CATEGORY_SCENARIO_FULL"]),
            ),
            cat(
                "10016",
                "game",
                "CATEGORY_TYPE_RESOURCE",
                Some(vec!["CATEGORY_SCENARIO_FULL"]),
            ),
            cat(
                "10020",
                "ja-jp",
                "CATEGORY_TYPE_AUDIO",
                Some(vec!["CATEGORY_SCENARIO_FULL"]),
            ),
        ];
        let ignore = HashSet::new();
        let en: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let sel = select_manifests(&build, &categories, &en, &ignore).expect("live shape selects");
        assert_eq!(chunk_fields(&sel), vec!["game", "en-us"]);
        assert_eq!(sel[0].category_id, "10016");
        assert_eq!(sel[1].category_id, "10018");

        let sel = select_manifests(&build, &categories, &HashSet::new(), &ignore)
            .expect("game alone still selects");
        assert_eq!(chunk_fields(&sel), vec!["game"]);
    }
}
