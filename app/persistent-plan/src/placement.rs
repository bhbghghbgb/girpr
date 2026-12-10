//! Pure placement: suffix → folder, the force-persistent rule, cleaned rels and
//! CDN URLs. A port of Collapse `Fetch.Persistent.cs`
//! (`rg -n 'GetRelativePathByRemoteName|IsRequireForcePersistent'
//! reference-projects/Collapse/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.Persistent.cs`).
//!
//! The suffix tests are case-insensitive. `Contains("blocks")` is deliberate —
//! a different mapper in the same file uses `StartsWith`; this is not it.
//! `isPatch`/`category`/`localName` never enter these decisions.

use std::collections::HashMap;

use girpr_dispatch::{DispatchInfo, ManifestKind};

pub use crate::value::{BaseTree, Folder};
use crate::{PlanError, Result};

/// The suffix table, exactly as Collapse places dispatcher rows.
///
/// | `remoteName` | folder |
/// |---|---|
/// | `*.pck` | `AudioAssets` |
/// | contains `blocks` **and** ends `.blk`, or ends `svc_catalog` | `AssetBundles` |
/// | `*.usm` / `*.cuepoint` | `VideoAssets` |
/// | anything else | root (`""`) |
pub fn folder_for(remote_name: &str) -> Folder {
    let lower = remote_name.to_ascii_lowercase();
    if lower.ends_with(".pck") {
        Folder::AudioAssets
    } else if (lower.contains("blocks") && lower.ends_with(".blk"))
        || lower.ends_with("svc_catalog")
    {
        Folder::AssetBundles
    } else if lower.ends_with(".usm") || lower.ends_with(".cuepoint") {
        Folder::VideoAssets
    } else {
        Folder::Root
    }
}

/// What the unfiltered Sophon base map says about one dispatcher rel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForceDecision {
    /// The base already has these exact bytes: omit from the download set.
    Omit,
    /// The base has the rel with different MD5: a hotfix, force `Persistent`.
    Persistent,
    /// A new path: keep the suffix-derived placement.
    Absent,
}

/// The case-folded key for comparing rels. Game paths are Windows paths, so
/// ASCII case is folded on every host: the pure decision must be identical
/// whether girpr runs on Windows or elsewhere (unlike `util-path::path_key`,
/// which folds only on Windows for filesystem identity).
pub fn rel_key(rel: &str) -> String {
    // The leaf owns the ASCII-fold mechanic; this call site owns the policy:
    // game paths are Windows paths, so fold on every host.
    girpr_util_path::fold_ascii_case(rel, true)
}

/// The three-way force rule over one base MD5 (case-insensitive compare).
pub fn force_persistent_decision(base_md5: Option<&str>, row_md5: &str) -> ForceDecision {
    match base_md5 {
        Some(base) if base.eq_ignore_ascii_case(row_md5) => ForceDecision::Omit,
        Some(_) => ForceDecision::Persistent,
        None => ForceDecision::Absent,
    }
}

/// Where a dispatcher row goes, after consulting the base map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementDecision {
    Omit,
    Keep(BaseTree),
}

/// A case-folded index over the unfiltered Sophon base entries.
///
/// The old lookup re-folded every base rel for every dispatcher row (O(rows ×
/// base_files)). Building this index once makes each row one fold and one hash
/// lookup (O(base_files + rows)). The key is the Windows-style fold of the rel
/// ([`rel_key`]), applied on every host. When two base paths fold to the same
/// key, the first one in entry order wins. Entries arrive as an ordered list
/// (manifest order), never a hash map: a map's iteration order depends on its
/// random seed, so folding one would let the winning MD5 — and with it the
/// Omit-vs-ForcePersistent decision — flip between runs for case-colliding
/// rels that carry different MD5s. The caller's order is the only input order,
/// so the decision is the same on every run for the same entries.
pub struct BaseIndex<'a> {
    md5_by_folded: HashMap<String, &'a str>,
}

impl<'a> BaseIndex<'a> {
    /// Fold every base entry once, in slice order, and index its MD5.
    pub fn new(base_entries: &'a [(String, String)]) -> Self {
        Self::from_entries(
            base_entries
                .iter()
                .map(|(rel, md5)| (rel.as_str(), md5.as_str())),
        )
    }

    fn from_entries(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut md5_by_folded = HashMap::new();
        for (rel, md5) in entries {
            // `or_insert` pins the first folded match in entry order: a later
            // collision never replaces the entry that came first.
            md5_by_folded.entry(rel_key(rel)).or_insert(md5);
        }
        Self { md5_by_folded }
    }

    /// Resolve one dispatcher row against the prebuilt index.
    pub fn placement_for(&self, rel: &str, row_md5: &str) -> PlacementDecision {
        let base = self.md5_by_folded.get(&rel_key(rel)).copied();
        match force_persistent_decision(base, row_md5) {
            ForceDecision::Omit => PlacementDecision::Omit,
            ForceDecision::Persistent => PlacementDecision::Keep(BaseTree::Persistent),
            ForceDecision::Absent => PlacementDecision::Keep(BaseTree::StreamingAssets),
        }
    }
}

/// Apply the force rule to one cleaned rel as a one-off lookup.
///
/// Callers with many rows build a [`BaseIndex`] once and use its method; this
/// convenience wrapper folds the whole base map for a single lookup.
pub fn placement_for(
    rel: &str,
    row_md5: &str,
    base_entries: &[(String, String)],
) -> PlacementDecision {
    BaseIndex::new(base_entries).placement_for(rel, row_md5)
}

/// Turn `meta.config.exe_file_name` into the `<exe>_Data` directory name.
///
/// The game config spells it `GenshinImpact.exe`; the data directory is
/// `GenshinImpact_Data`. A bare stem is accepted too, but nothing is hardcoded
/// and a stem that could name anything but one directory component is refused.
pub fn data_dir_name(exe_file_name: &str) -> Result<String> {
    let stem = if exe_file_name.len() >= 4
        && exe_file_name
            .get(exe_file_name.len() - 4..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(".exe"))
    {
        &exe_file_name[..exe_file_name.len() - 4]
    } else {
        exe_file_name
    };
    if stem.is_empty()
        || stem.contains(['/', '\\', ':', '.', ' '])
        || stem.chars().any(char::is_control)
        || stem == ".."
    {
        return Err(PlanError::ExeName(exe_file_name.into()));
    }
    Ok(format!("{stem}_Data"))
}

/// `rel = <exe>_Data/<base>/<folder>/<remoteName>`, cleaned once so the plan,
/// the scope gate and the filesystem sink all compare the same spelling.
pub fn asset_rel(
    exe_file_name: &str,
    base: BaseTree,
    folder: Folder,
    remote_name: &str,
) -> Result<String> {
    let data = data_dir_name(exe_file_name)?;
    let rel = if folder == Folder::Root {
        format!("{data}/{}/{remote_name}", base.as_str())
    } else {
        format!(
            "{data}/{}/{}/{}",
            base.as_str(),
            folder.as_str(),
            remote_name
        )
    };
    girpr_util_path::clean_rel(&rel).map_err(|e| PlanError::Rel {
        value: rel,
        reason: e.to_string(),
    })
}

/// Assemble the primary and alternate CDN URLs from the **original**
/// `remoteName`, before any rel rewriting.
///
/// Res swaps the audio-assets and game-res prefixes for a hotfix; data and
/// silence use the same prefix for both attempts. The alternate is tried by
/// the downloader on a 404, or after the first URL's transport failures
/// spend its attempt budget — this function only decides the two spellings.
pub fn asset_urls(
    dispatch: &DispatchInfo,
    source: ManifestKind,
    folder: Folder,
    remote_name: &str,
    hotfix: bool,
) -> Result<(String, String)> {
    let (prefix_primary, prefix_alternate, segment): (&str, &str, &str) = match source {
        ManifestKind::Res => (
            &dispatch.client_audio_assets_url,
            &dispatch.client_game_res_url,
            "StandaloneWindows64",
        ),
        ManifestKind::Data => (
            &dispatch.client_design_data_url,
            &dispatch.client_design_data_url,
            "AssetBundles",
        ),
        ManifestKind::Silence => (
            &dispatch.client_silence_data_url,
            &dispatch.client_silence_data_url,
            "AssetBundles",
        ),
    };
    if prefix_primary.is_empty() || prefix_alternate.is_empty() {
        return Err(PlanError::MissingValue("client CDN prefix"));
    }
    let name = girpr_util_path::forward_slash(remote_name, true);
    let build = |prefix: &str| -> Result<String> {
        // `remoteName` uses backslashes; folding them into '/' here lets the
        // leaf's path-segment API own separators and escaping. A trailing slash
        // on the prefix is handled there too.
        let segments = std::iter::once(segment)
            .chain((folder != Folder::Root).then_some(folder.as_str()))
            .chain(name.split('/').filter(|part| !part.is_empty()));
        girpr_request_url::append_path_segments(prefix, segments).map_err(|e| PlanError::Rel {
            value: prefix.to_owned(),
            reason: match e {
                girpr_request_url::AppendPathError::Parse(err) => err.to_string(),
                girpr_request_url::AppendPathError::OpaquePath => "opaque URL path".to_owned(),
            },
        })
    };
    // A hotfix swaps the two res prefixes; the other two sources have identical
    // primary and alternate prefixes by design.
    let (primary, alternate) = if hotfix && source == ManifestKind::Res {
        (build(prefix_alternate)?, build(prefix_primary)?)
    } else {
        (build(prefix_primary)?, build(prefix_alternate)?)
    };
    Ok((primary, alternate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_suffix_table_is_case_insensitive_and_uses_contains_blocks() {
        for name in ["a.pck", "A.PCK", "English(US)/VO_TEST.pck"] {
            assert_eq!(folder_for(name), Folder::AudioAssets, "{name}");
        }
        for name in [
            "blocks/00/11111111.blk",
            "BLOCKS/00/11111111.BLK",
            "notblocks.blk",
            "xx_blocks_yy.blk",
            "some/svc_catalog",
            "SVC_CATALOG",
        ] {
            assert_eq!(folder_for(name), Folder::AssetBundles, "{name}");
        }
        for name in ["intro.usm", "A.CUEPOINT", "clip.cuepoint"] {
            assert_eq!(folder_for(name), Folder::VideoAssets, "{name}");
        }
        // A `.blk` without `blocks`, and `blocks` without `.blk`, are root rows.
        // The other Collapse mapper uses StartsWith; that is not this rule.
        for name in ["other/00/11111111.blk", "blocks/00/x.dat", "config.json"] {
            assert_eq!(folder_for(name), Folder::Root, "{name}");
        }
    }

    fn entries(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    // The reference the indexed lookup must agree with, entry for entry: the
    // first entry in slice order whose folded rel matches.
    fn linear_placement(rel: &str, row_md5: &str, base: &[(String, String)]) -> PlacementDecision {
        let base_md5 = base
            .iter()
            .find(|(key, _)| rel_key(key) == rel_key(rel))
            .map(|(_, md5)| md5.as_str());
        match force_persistent_decision(base_md5, row_md5) {
            ForceDecision::Omit => PlacementDecision::Omit,
            ForceDecision::Persistent => PlacementDecision::Keep(BaseTree::Persistent),
            ForceDecision::Absent => PlacementDecision::Keep(BaseTree::StreamingAssets),
        }
    }

    #[test]
    fn folded_index_keeps_the_first_collision_in_entry_order() {
        let a = "GenshinImpact_Data/Persistent/blocks/00/A.blk".to_owned();
        let b = "genshinimpact_data/persistent/blocks/00/a.blk".to_owned();
        assert_eq!(
            rel_key(&a),
            rel_key(&b),
            "the two paths collide when folded"
        );
        let md5_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
        let md5_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned();
        let query = "GENSHINIMPACT_DATA/PERSISTENT/BLOCKS/00/A.BLK";

        let first_a = BaseIndex::from_entries(vec![
            (a.as_str(), md5_a.as_str()),
            (b.as_str(), md5_b.as_str()),
        ]);
        assert_eq!(
            first_a.placement_for(query, &md5_a),
            PlacementDecision::Omit,
            "the first folded entry supplies the MD5"
        );
        assert_eq!(
            first_a.placement_for(query, &md5_b),
            PlacementDecision::Keep(BaseTree::Persistent),
            "a later collision never replaces the first"
        );

        let first_b = BaseIndex::from_entries(vec![
            (b.as_str(), md5_b.as_str()),
            (a.as_str(), md5_a.as_str()),
        ]);
        assert_eq!(
            first_b.placement_for(query, &md5_a),
            PlacementDecision::Keep(BaseTree::Persistent)
        );
        assert_eq!(
            first_b.placement_for(query, &md5_b),
            PlacementDecision::Omit
        );
    }

    #[test]
    fn folded_index_agrees_with_the_linear_scan_on_collisions() {
        let query = "GenshinImpact_Data/Persistent/blocks/00/A.blk";
        // The colliding pair arrives in a fixed entry order (manifest order).
        // Rebuilding the index from fresh copies of the same ordered entries
        // must decide identically every time: no hash seed is an input, so
        // nothing can flip the winner between runs.
        let ordered = entries(&[
            (query, "11111111111111111111111111111111"),
            ("unrelated/path", "33333333333333333333333333333333"),
        ]);
        let mut with_upper = ordered.clone();
        with_upper.insert(
            1,
            (
                query.to_uppercase(),
                "22222222222222222222222222222222".to_owned(),
            ),
        );
        for _ in 0..64 {
            let base = with_upper.clone();
            let index = BaseIndex::new(&base);
            for row_md5 in [
                "11111111111111111111111111111111",
                "22222222222222222222222222222222",
                "33333333333333333333333333333333",
            ] {
                assert_eq!(
                    index.placement_for(query, row_md5),
                    linear_placement(query, row_md5, &base),
                    "indexed lookup must return the same entry as the linear scan"
                );
            }
        }
        // Reversing the entry order reverses the winner: order, not spelling
        // or hash iteration, decides the collision.
        let mut reversed = with_upper.clone();
        reversed.reverse();
        let index = BaseIndex::new(&reversed);
        assert_eq!(
            index.placement_for(query, "22222222222222222222222222222222"),
            PlacementDecision::Omit,
            "with the uppercase entry first, its MD5 is the folded winner"
        );
        assert_eq!(
            index.placement_for(query, "11111111111111111111111111111111"),
            PlacementDecision::Keep(BaseTree::Persistent)
        );
    }

    #[test]
    fn folded_index_folds_windows_style_on_every_host() {
        // The policy is the literal `true`, not a `cfg!(windows)` branch, so
        // every host derives the same folded key.
        assert_eq!(rel_key("AbC/DeF.blk"), "abc/def.blk");
        let base = entries(&[("abc/def.blk", "same")]);
        assert_eq!(
            BaseIndex::new(&base).placement_for("ABC/DEF.BLK", "same"),
            PlacementDecision::Omit,
            "an upper-case query matches a lower-case base on every host"
        );
        // Folding is ASCII-only: a non-ASCII look-alike stays a distinct key.
        let kelvin = entries(&[("k", "same")]);
        assert_eq!(
            BaseIndex::new(&kelvin).placement_for("\u{212A}", "same"),
            PlacementDecision::Keep(BaseTree::StreamingAssets)
        );
    }

    #[test]
    fn force_rule_same_different_and_missing_base() {
        let md5 = "b2d3f56bc197fd985d5965079b5e7148";
        let same = entries(&[("GenshinImpact_Data/Persistent/blocks/00/a.blk", md5)]);
        let different = entries(&[(
            "GenshinImpact_Data/Persistent/blocks/00/a.blk",
            "5117f4269ca5456f8dd0e47ddd3e0832",
        )]);
        let absent = entries(&[("some/other/path", md5)]);
        let rel = "GenshinImpact_Data/Persistent/blocks/00/a.blk";

        assert_eq!(
            force_persistent_decision(Some(md5), &md5.to_uppercase()),
            ForceDecision::Omit,
            "MD5 comparison is case-insensitive"
        );
        assert_eq!(
            placement_for(rel, md5, &same),
            PlacementDecision::Omit,
            "identical base bytes are not downloaded again"
        );
        assert_eq!(
            placement_for(rel, md5, &different),
            PlacementDecision::Keep(BaseTree::Persistent),
            "a different MD5 forces Persistent regardless of isPatch"
        );
        assert_eq!(
            placement_for(rel, md5, &absent),
            PlacementDecision::Keep(BaseTree::StreamingAssets),
            "a new path keeps its suffix-derived placement"
        );
        assert_eq!(
            placement_for(&rel.to_uppercase(), md5, &different),
            PlacementDecision::Keep(BaseTree::Persistent),
            "rel lookup folds ASCII case like the Windows game tree"
        );
    }

    #[test]
    fn rel_uses_the_parameter_exe_and_the_suffix_folder() {
        let remote = "blocks/00/11111111.blk";
        let folder = folder_for(remote);
        assert_eq!(
            asset_rel(
                "GenshinImpact.exe",
                BaseTree::StreamingAssets,
                folder,
                remote
            )
            .unwrap(),
            "GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/11111111.blk"
        );
        assert_eq!(
            asset_rel("GenshinImpact.exe", BaseTree::Persistent, folder, remote).unwrap(),
            "GenshinImpact_Data/Persistent/AssetBundles/blocks/00/11111111.blk"
        );
        assert_eq!(
            asset_rel("YuanShen.exe", BaseTree::Persistent, folder, remote).unwrap(),
            "YuanShen_Data/Persistent/AssetBundles/blocks/00/11111111.blk"
        );
        assert_eq!(
            asset_rel(
                "GenshinImpact.exe",
                BaseTree::Persistent,
                folder_for("a.pck"),
                "VO.pck"
            )
            .unwrap(),
            "GenshinImpact_Data/Persistent/AudioAssets/VO.pck"
        );
        assert_eq!(
            asset_rel(
                "GenshinImpact.exe",
                BaseTree::Persistent,
                folder_for("x.json"),
                "x.json"
            )
            .unwrap(),
            "GenshinImpact_Data/Persistent/x.json"
        );
        assert!(
            asset_rel("", BaseTree::Persistent, folder, remote).is_err(),
            "the exe stem is a parameter, never a hardcoded default"
        );
    }

    #[test]
    fn exe_stem_validation_refuses_paths() {
        for name in [
            "",
            "dir/game.exe",
            "dir\\game.exe",
            "..",
            "C:game.exe",
            "Gen\tshin.exe",
            "Gen\nshin.exe",
            "Gen\rshin.exe",
            "Gen\u{0}shin.exe",
            "Genshin\t.exe",
            "Genshin.exe\n",
        ] {
            assert!(data_dir_name(name).is_err(), "{name:?}");
        }
        assert_eq!(
            data_dir_name("GenshinImpact.exe").unwrap(),
            "GenshinImpact_Data"
        );
        assert_eq!(data_dir_name("YuanShen.EXE").unwrap(), "YuanShen_Data");
        assert_eq!(data_dir_name("YuanShen").unwrap(), "YuanShen_Data");
    }

    fn dispatch() -> DispatchInfo {
        DispatchInfo {
            game_version: "9.9.0".into(),
            channel_name: "OSRELWin".into(),
            server_name: "os_asia".into(),
            codename: "hk4e_global".into(),
            res_revision: 1,
            data_revision: 2,
            silence_revision: 3,
            audio_revision: 4,
            res_hash: "aa".into(),
            data_hash: "bb".into(),
            silence_hash: "cc".into(),
            audio_hash: "dd".into(),
            client_game_res_url: "https://cdn.test/res/output_1_aa/client".into(),
            client_design_data_url: "https://cdn.test/data/output_2_bb/client/General".into(),
            client_silence_data_url: "https://cdn.test/data/output_3_cc/client_silence/General"
                .into(),
            client_audio_assets_url: "https://cdn.test/res/output_4_dd/client".into(),
            // The descriptors themselves are not read by the URL rule.
            manifest_digests: std::array::from_fn(|_| girpr_dispatch::ManifestDescriptor {
                kind: ManifestKind::Res,
                url: String::new(),
                expected_md5: String::new(),
                expected_size: 0,
                mirror_rel: String::new(),
            }),
        }
    }

    #[test]
    fn res_primary_and_alternate_swap_only_for_hotfixes() {
        let folder = folder_for("blocks/00/a.blk");
        let remote = "blocks/00/a.blk";
        let base = asset_urls(&dispatch(), ManifestKind::Res, folder, remote, false).unwrap();
        let hotfix = asset_urls(&dispatch(), ManifestKind::Res, folder, remote, true).unwrap();
        assert_eq!(
            base,
            (
                "https://cdn.test/res/output_4_dd/client/StandaloneWindows64/AssetBundles/blocks/00/a.blk".into(),
                "https://cdn.test/res/output_1_aa/client/StandaloneWindows64/AssetBundles/blocks/00/a.blk".into(),
            )
        );
        assert_eq!(hotfix, (base.1.clone(), base.0.clone()));
    }

    #[test]
    fn data_and_silence_keep_their_single_prefix_and_use_assetbundles() {
        let d = dispatch();
        // The CDN prefix carries its own `AssetBundles` segment (the manifest
        // lives under it); the suffix folder adds another one for `.blk` rows.
        let folder = folder_for("blocks/a.blk");
        assert_eq!(folder, Folder::AssetBundles);
        for (source, prefix) in [
            (ManifestKind::Data, d.client_design_data_url.as_str()),
            (ManifestKind::Silence, d.client_silence_data_url.as_str()),
        ] {
            for hotfix in [false, true] {
                let urls = asset_urls(&d, source, folder, "blocks/a.blk", hotfix).unwrap();
                let expected = format!("{prefix}/AssetBundles/AssetBundles/blocks/a.blk");
                assert_eq!(
                    urls,
                    (expected.clone(), expected),
                    "{source:?}, hotfix={hotfix}"
                );
            }
        }
    }

    #[test]
    fn urls_use_the_original_remote_name_and_trim_a_trailing_slash() {
        let mut d = dispatch();
        d.client_game_res_url.push('/');
        let urls = asset_urls(
            &d,
            ManifestKind::Res,
            Folder::Root,
            "hardware_model_config.json",
            true,
        )
        .unwrap();
        assert_eq!(
            urls.0,
            "https://cdn.test/res/output_1_aa/client/StandaloneWindows64/hardware_model_config.json"
        );
        assert!(!urls.0.contains("Persistent"), "no rel rewriting in a URL");
        assert!(!urls.0.contains("//StandaloneWindows64"), "one slash only");
    }
}
