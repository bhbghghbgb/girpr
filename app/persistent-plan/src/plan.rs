//! The fold that produces a [`PersistentPlan`] from already-fetched values.
//!
//! No I/O: raw manifest bytes arrive from the fetch module (already verified
//! against their descriptors), rows are parsed by [`crate::manifest`], and the
//! caller supplies the unfiltered Sophon `clean_rel -> md5` entries in
//! manifest order and the bytes of `StreamingAssets/res_versions_streaming`
//! if that file exists.

use girpr_dispatch::{DispatchInfo, ManifestDescriptor};

use crate::marker::render_markers;
use crate::placement::{BaseIndex, asset_rel, asset_urls, folder_for, rel_key};
use crate::value::{BaseTree, PersistentAsset, PersistentPlan, PersistentRow};
use crate::{PlanError, Result};

/// One fetched-and-verified manifest, with its parsed rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestInput {
    pub descriptor: ManifestDescriptor,
    /// Raw bytes, mirrored verbatim by the post phase.
    pub raw: Vec<u8>,
    pub rows: Vec<PersistentRow>,
}

/// Build the complete inspectable plan.
///
/// The force rule runs against the *pre-scope* base map: a scoped run may not
/// see the base file, but a dispatcher row that collides with it is still a
/// hotfix. Scope filtering of the resulting assets is the caller's next step.
pub fn build_plan(
    exe_file_name: &str,
    dispatch: &DispatchInfo,
    base_entries: &[(String, String)],
    manifests: Vec<ManifestInput>,
    res_versions_streaming: Option<&[u8]>,
) -> Result<PersistentPlan> {
    // Validate the exe parameter once, before any decision uses it.
    crate::placement::data_dir_name(exe_file_name)?;

    // Fold every base rel once for the whole plan instead of once per row.
    let base_index = BaseIndex::new(base_entries);

    // Keep the descriptor check ahead of every row, as it was when the plan
    // borrowed its inputs: a missing mirror rel is reported before any row
    // path error, whichever manifest carries it.
    for input in &manifests {
        if input.descriptor.mirror_rel.is_empty() {
            return Err(PlanError::MissingValue("descriptor mirror_rel"));
        }
    }

    let mut assets: Vec<PersistentAsset> = Vec::new();
    let mut mirrors: Vec<(String, Vec<u8>)> = Vec::with_capacity(manifests.len());
    for input in manifests {
        let ManifestInput {
            descriptor,
            raw,
            rows,
        } = input;
        for row in rows {
            let PersistentRow {
                remote_name,
                md5,
                hash,
                file_size,
            } = row;
            // The folder is derived from the original remote name; the rel is
            // cleaned only once, inside `asset_rel`.
            let folder = folder_for(&remote_name);
            let rel = asset_rel(
                exe_file_name,
                BaseTree::StreamingAssets,
                folder,
                &remote_name,
            )?;
            // The base map is keyed by the *default* rel: Collapse compares the
            // dispatcher row's path (base tree included) before forcing it to
            // Persistent.
            let placement = match base_index.placement_for(&rel, &md5) {
                crate::placement::PlacementDecision::Omit => continue,
                crate::placement::PlacementDecision::Keep(base) => base,
            };
            let rel = asset_rel(exe_file_name, placement, folder, &remote_name)?;
            let (primary_url, alternate_url) = asset_urls(
                dispatch,
                descriptor.kind,
                folder,
                &remote_name,
                placement == BaseTree::Persistent,
            )?;
            assets.push(PersistentAsset {
                rel,
                placement,
                size: file_size,
                md5,
                hash,
                primary_url,
                alternate_url,
                source: descriptor.kind,
            });
        }
        // The caller's verified body is moved, not copied: the plan is its new
        // owner and the post phase publishes these exact bytes.
        let mirror_rel = descriptor.mirror_rel;
        let rel = girpr_util_path::clean_rel(&mirror_rel).map_err(|e| PlanError::Rel {
            value: mirror_rel,
            reason: e.to_string(),
        })?;
        mirrors.push((rel, raw));
    }

    // First row in manifest order wins a folded rel. Deduplication runs
    // before any sorting: sorting by exact spelling first would let an
    // uppercase variant (which sorts before lowercase) override an earlier
    // manifest row that differs only in case. The sorts below then put the
    // kept rows in their pinned output order.
    let mut seen = std::collections::HashSet::new();
    assets.retain(|a| seen.insert(rel_key(&a.rel)));
    let total_bytes = assets
        .iter()
        .fold(0u64, |sum, a| sum.saturating_add(a.size));

    // Render the block once. The caller publishes these exact bytes after the
    // base repair, rather than rendering the same dispatcher values again; the
    // post-repair hash replacement is the only intentional difference.
    let markers = render_markers(exe_file_name, dispatch, res_versions_streaming)?;

    // The expected set dedups in construction order — assets in manifest
    // order, then mirrors in manifest order, then markers in render order —
    // so its first spelling for a folded rel is the same first-wins choice,
    // and only then is the set sorted for the purge keep-set.
    let mut expected: Vec<String> = assets
        .iter()
        .map(|a| a.rel.clone())
        .chain(mirrors.iter().map(|(rel, _)| rel.clone()))
        .chain(markers.iter().map(|m| m.path.clone()))
        .collect();
    let mut seen_rels = std::collections::HashSet::new();
    expected.retain(|rel| seen_rels.insert(rel_key(rel)));
    expected.sort();

    assets.sort_by(|a, b| a.rel.cmp(&b.rel));
    mirrors.sort_by(|a, b| a.0.cmp(&b.0));

    Ok(PersistentPlan {
        assets,
        mirrors,
        markers,
        expected_rels: expected.into(),
        total_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ManifestKind, parse_rows};

    const RES: &[u8] =
        include_bytes!("../../../tests/fixtures/persistent_inputs/samples/fixtures/res.ndjson");
    const DATA: &[u8] =
        include_bytes!("../../../tests/fixtures/persistent_inputs/samples/fixtures/data.ndjson");
    const SILENCE: &[u8] =
        include_bytes!("../../../tests/fixtures/persistent_inputs/samples/fixtures/silence.ndjson");

    fn dispatch() -> DispatchInfo {
        DispatchInfo {
            game_version: "9.9.0".into(),
            channel_name: "OSRELWin".into(),
            server_name: "os_asia".into(),
            codename: "hk4e_global".into(),
            res_revision: 99000001,
            data_revision: 99000002,
            silence_revision: 99000003,
            audio_revision: 99000004,
            res_hash: "aabbccddeeff".into(),
            data_hash: "112233445566".into(),
            silence_hash: "ffeeddccbbaa".into(),
            audio_hash: "001122334455".into(),
            client_game_res_url: "https://mock.girpr.test/output_1_aabbccddeeff/client".into(),
            client_design_data_url: "https://mock.girpr.test/output_2_112233445566/client/General"
                .into(),
            client_silence_data_url:
                "https://mock.girpr.test/output_3_ffeeddccbbaa/client_silence/General".into(),
            client_audio_assets_url: "https://mock.girpr.test/output_4_001122334455/client".into(),
            manifest_digests: std::array::from_fn(|_| ManifestDescriptor {
                kind: ManifestKind::Res,
                url: String::new(),
                expected_md5: String::new(),
                expected_size: 0,
                mirror_rel: String::new(),
            }),
        }
    }

    fn descriptor(kind: ManifestKind) -> ManifestDescriptor {
        ManifestDescriptor {
            kind,
            url: String::new(),
            expected_md5: String::new(),
            expected_size: 0,
            mirror_rel: format!(
                "GenshinImpact_Data/Persistent/{}_versions_persist",
                kind.as_str()
            ),
        }
    }

    fn inputs() -> Vec<ManifestInput> {
        vec![
            ManifestInput {
                descriptor: descriptor(ManifestKind::Res),
                raw: RES.to_vec(),
                rows: parse_rows(RES).unwrap(),
            },
            ManifestInput {
                descriptor: descriptor(ManifestKind::Data),
                raw: DATA.to_vec(),
                rows: parse_rows(DATA).unwrap(),
            },
            ManifestInput {
                descriptor: descriptor(ManifestKind::Silence),
                raw: SILENCE.to_vec(),
                rows: parse_rows(SILENCE).unwrap(),
            },
        ]
    }

    #[test]
    fn fixtures_fold_into_a_sorted_deduped_plan() {
        let plan = build_plan("GenshinImpact.exe", &dispatch(), &[], inputs(), None).unwrap();
        // Five fixture rows, all new paths: StreamingAssets, suffix folders.
        assert_eq!(plan.assets.len(), 5);
        assert!(plan.assets.windows(2).all(|w| w[0].rel <= w[1].rel));
        assert!(
            plan.assets
                .iter()
                .all(|a| a.placement == BaseTree::StreamingAssets)
        );
        assert_eq!(plan.total_bytes, 64 + 48 + 48 + 48 + 64);
        assert_eq!(plan.mirrors.len(), 3);
        assert!(plan.mirrors.windows(2).all(|w| w[0].0 <= w[1].0));
        assert_eq!(
            plan.mirrors
                .iter()
                .find(|(rel, _)| rel.contains("silence_data_versions_persist"))
                .unwrap()
                .1,
            SILENCE
        );
        assert_eq!(plan.markers.len(), 8);
        assert_eq!(plan.marker_paths().count(), 8);
        assert_eq!(plan.expected_rels.len(), 5 + 3 + 8);
        assert!(
            plan.rels()
                .all(|rel| rel.starts_with("GenshinImpact_Data/"))
        );

        let blk = plan
            .assets
            .iter()
            .find(|a| a.rel.contains("11111111.blk"))
            .unwrap();
        assert_eq!(
            blk.rel,
            "GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/11111111.blk"
        );
        assert!(
            blk.primary_url
                .contains("StandaloneWindows64/AssetBundles/")
        );
        assert!(blk.primary_url.contains("output_4_001122334455"));
        assert!(blk.alternate_url.contains("output_1_aabbccddeeff"));

        // Mirrors keep the exact verified bytes, including the blank line in
        // data.ndjson.
        let data_mirror = plan
            .mirrors
            .iter()
            .find(|(rel, _)| rel.contains("data_versions_persist"))
            .unwrap();
        assert_eq!(data_mirror.1, DATA);
    }

    #[test]
    fn the_plan_carries_the_single_marker_render() {
        let source = b"res_versions_streaming bytes";
        let dispatch = dispatch();
        let plan = build_plan("GenshinImpact.exe", &dispatch, &[], inputs(), Some(source)).unwrap();
        // One render feeds both the expected set and the post publish: the
        // bytes and their pinned order must be exactly the marker render's.
        assert_eq!(
            plan.markers,
            render_markers("GenshinImpact.exe", &dispatch, Some(source)).unwrap()
        );
        assert_eq!(plan.markers[0].value, girpr_digest::md5_hex(source));
        assert!(plan.rels().any(|rel| rel == plan.markers[0].path.as_str()));
    }

    #[test]
    fn base_collisions_force_persistent_or_omit_a_row() {
        let base = vec![
            // Different MD5 at the colliding rel: forced to Persistent.
            (
                "GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/11111111.blk".to_owned(),
                "00000000000000000000000000000000".to_owned(),
            ),
            // Equal MD5 (case-insensitive): omitted from the download set.
            (
                "genshinimpact_data/streamingassets/audioassets/english(us)/vo_test.pck".to_owned(),
                "5117F4269CA5456F8DD0E47DDD3E0832".to_owned(),
            ),
        ];
        let plan = build_plan("GenshinImpact.exe", &dispatch(), &base, inputs(), None).unwrap();
        // One equal-MD5 row is omitted; the different-MD5 row stays as a
        // forced hotfix; the three new paths stay in StreamingAssets.
        assert_eq!(plan.assets.len(), 4);
        assert!(plan.assets.iter().all(|a| !a.rel.contains("VO_TEST.pck")));
        let forced = plan
            .assets
            .iter()
            .find(|a| a.rel.contains("11111111.blk"))
            .unwrap();
        assert_eq!(forced.placement, BaseTree::Persistent);
        assert!(forced.rel.contains("/Persistent/AssetBundles/"));
        // A hotfix res row swaps the two res prefixes.
        assert!(forced.primary_url.contains("output_1_aabbccddeeff"));
        assert!(forced.alternate_url.contains("output_4_001122334455"));
    }

    #[test]
    fn base_collision_winner_is_the_first_entry_in_manifest_order() {
        let rel = "GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/11111111.blk";
        let row_md5 = "b2d3f56bc197fd985d5965079b5e7148";
        // The different-MD5 entry comes first: it wins the folded key on every
        // build, so the row is forced to Persistent every time. No map seed is
        // an input, so 64 fresh builds must produce the identical plan.
        let different_first = vec![
            (
                rel.to_owned(),
                "00000000000000000000000000000000".to_owned(),
            ),
            (rel.to_uppercase(), row_md5.to_owned()),
        ];
        let first_plan = build_plan(
            "GenshinImpact.exe",
            &dispatch(),
            &different_first,
            inputs(),
            None,
        )
        .unwrap();
        for _ in 0..64 {
            let plan = build_plan(
                "GenshinImpact.exe",
                &dispatch(),
                &different_first,
                inputs(),
                None,
            )
            .unwrap();
            assert_eq!(plan, first_plan, "repeated builds decide identically");
            let blk = plan.assets.iter().find(|a| a.rel.contains("11111111.blk"));
            let blk = blk.expect("a different-MD5 winner forces the row");
            assert_eq!(blk.placement, BaseTree::Persistent);
        }
        // Reversing the entry order makes the equal-MD5 entry the winner: the
        // row is omitted. Entry order, not spelling, decides the collision.
        let equal_first = vec![
            (rel.to_uppercase(), row_md5.to_owned()),
            (
                rel.to_owned(),
                "00000000000000000000000000000000".to_owned(),
            ),
        ];
        let plan = build_plan(
            "GenshinImpact.exe",
            &dispatch(),
            &equal_first,
            inputs(),
            None,
        )
        .unwrap();
        assert!(
            plan.assets.iter().all(|a| !a.rel.contains("11111111.blk")),
            "an equal-MD5 winner omits the row"
        );
    }

    #[test]
    fn first_manifest_row_wins_for_a_case_variant_asset() {
        fn colliding_inputs(lower_first: bool) -> Vec<ManifestInput> {
            let lower = PersistentRow {
                remote_name: "blocks/00/a.blk".into(),
                md5: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                hash: None,
                file_size: 11,
            };
            let upper = PersistentRow {
                remote_name: "BLOCKS/00/A.BLK".into(),
                md5: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                hash: None,
                file_size: 22,
            };
            vec![ManifestInput {
                descriptor: descriptor(ManifestKind::Res),
                raw: Vec::new(),
                rows: if lower_first {
                    vec![lower, upper]
                } else {
                    vec![upper, lower]
                },
            }]
        }

        // The lowercase row is first in manifest order. Exact-spelling sort
        // would put the uppercase row first ('B' < 'b'); manifest order wins
        // instead, on every repeated build.
        let plan = build_plan(
            "GenshinImpact.exe",
            &dispatch(),
            &[],
            colliding_inputs(true),
            None,
        )
        .unwrap();
        assert_eq!(plan.assets.len(), 1, "case variants are one asset");
        assert_eq!(
            plan.assets[0].md5, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "first manifest row wins"
        );
        assert_eq!(plan.assets[0].size, 11);
        assert!(
            plan.assets[0].rel.ends_with("/blocks/00/a.blk"),
            "the kept spelling is the first row's: {}",
            plan.assets[0].rel
        );
        let winner_key = rel_key(&plan.assets[0].rel);
        assert_eq!(
            plan.rels().filter(|rel| rel_key(rel) == winner_key).count(),
            1,
            "the expected set carries the winner once, in its spelling"
        );
        let again = build_plan(
            "GenshinImpact.exe",
            &dispatch(),
            &[],
            colliding_inputs(true),
            None,
        )
        .unwrap();
        assert_eq!(again, plan, "repeated builds produce the same plan");

        // With the uppercase row first in manifest order, it is the winner —
        // proving manifest order, not spelling sort, decides.
        let plan = build_plan(
            "GenshinImpact.exe",
            &dispatch(),
            &[],
            colliding_inputs(false),
            None,
        )
        .unwrap();
        assert_eq!(plan.assets.len(), 1);
        assert_eq!(plan.assets[0].md5, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        assert_eq!(plan.assets[0].size, 22);
        assert!(plan.assets[0].rel.ends_with("/BLOCKS/00/A.BLK"));
    }

    #[test]
    fn mirror_and_exe_inputs_are_validated() {
        let mut inputs = inputs();
        inputs[0].descriptor.mirror_rel.clear();
        assert_eq!(
            build_plan("GenshinImpact.exe", &dispatch(), &[], inputs.clone(), None).unwrap_err(),
            PlanError::MissingValue("descriptor mirror_rel")
        );
        assert!(build_plan("", &dispatch(), &[], inputs, None).is_err());
    }
}
