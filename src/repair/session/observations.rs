//! The plan-phase observations: what the live fetches proved about each
//! manifest, folded into identities and their verified-rel owners.

use std::collections::HashMap;

use girpr_dispatch::{ManifestDescriptor, ManifestKind};
use girpr_fast_resume::{ManifestFamily, ManifestIdentity};

use crate::hyp::{ChunkManifestMeta, PatchBuildIdentity};
use crate::repair::Meta;
use crate::sophon::FetchedManifest;
use crate::util;

/// The best-effort observations collected during the plan-phase network fetch.
///
/// Every field is `None` when that value was not fetched (read-only mode) or
/// the fetch failed. `None` is absence of evidence, never evidence of a roll.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetObservations {
    /// SHA-256 of the normalized deprecated-name list, when it was fetched.
    pub deprecated_list_hash: Option<String>,
    /// The `getPatchBuild` identity, when the patch fetch ran and succeeded.
    pub patch_build: Option<PatchBuildIdentity>,
}

/// The per-manifest identities derived from the plan-phase fetches.
///
/// Every identity here is folded from values the caller already fetched: no
/// full API response and no manifest file list is stored. The four families
/// use pinned subsystem keys:
///
/// | key | source |
/// | --- | --- |
/// | `chunk:<matching_field>` | one per selected chunk manifest (`game`, `en-us`, …) |
/// | `persistent:<ManifestKind::as_str()>` | `res`, `data`, `silence_data`, plus `audio` |
/// | `patch:patch` | the `getPatchBuild` identity, folded — **no** verified rows |
/// | `chunk:build` | the latest chunk build id — **no** verified rows |
///
/// The last two are *no-row* identities: a roll in a patch build or a build id
/// must not invalidate a row, it is only recorded so a later run can see the
/// change. `owners` maps each verified rel to the subsystem key that proved it,
/// so `store` can tag a row without a caller having to guess its provenance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestObservations {
    /// One identity per selected chunk manifest, in selection order.
    pub chunk: Vec<ManifestIdentity>,
    /// One identity per dispatcher descriptor, plus `persistent:audio`.
    pub persistent: Vec<ManifestIdentity>,
    /// The no-row patch identity, `None` when the patch fetch was absent.
    pub patch: Option<ManifestIdentity>,
    /// The no-row latest-build identity, `None` when no build id was fetched.
    pub build: Option<ManifestIdentity>,
    /// Verified rel -> subsystem key (the `manifests` table key) that proved it.
    pub owners: HashMap<String, String>,
}

impl ManifestObservations {
    /// Every fresh identity, in a stable order: chunk, persistent, patch, build.
    pub fn all(&self) -> Vec<&ManifestIdentity> {
        let mut out: Vec<&ManifestIdentity> =
            self.chunk.iter().chain(self.persistent.iter()).collect();
        if let Some(patch) = self.patch.as_ref() {
            out.push(patch);
        }
        if let Some(build) = self.build.as_ref() {
            out.push(build);
        }
        out
    }

    /// Add owners for the built persistent plan's assets.
    ///
    /// Called once the persistent plan exists (inside `build_and_assert_plan`),
    /// because its authoritative `rel` values are the ones the executor may
    /// prove. First wins, matching the chunk owner rule: a rel proved by two
    /// sources belongs to the first one in plan order.
    pub fn note_persistent_owners<'a>(
        &mut self,
        assets: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) {
        for (rel, source) in assets {
            let key = ManifestFamily::Persistent.key(source);
            self.owners.entry(rel.to_owned()).or_insert(key);
        }
    }
}

/// Append one labelled value to a manifest digest.
///
/// A decimal length prefix keeps two concatenations distinct even if a value
/// itself contains a separator, and keeps the digest deterministic across runs
/// (the fields are appended in a caller-chosen, pinned order).
fn digest_field(out: &mut String, label: &str, value: &str) {
    if !out.is_empty() {
        out.push(';');
    }
    out.push_str(label);
    out.push('=');
    out.push_str(&value.len().to_string());
    out.push(':');
    out.push_str(value);
}

/// The identity of one selected chunk manifest.
///
/// The manifest's own checksum, id and declared length describe the manifest's
/// bytes. The build id is deliberately *not* here: it has its own no-row
/// `chunk:build` identity, so a build-id-only roll leaves these rows valid.
fn chunk_manifest_digest(meta: &ChunkManifestMeta) -> String {
    let mut out = String::new();
    digest_field(&mut out, "checksum", &meta.manifest.checksum);
    digest_field(&mut out, "id", &meta.manifest.id);
    digest_field(
        &mut out,
        "size",
        &meta.manifest.uncompressed_size.to_string(),
    );
    out
}

/// The identity of one dispatcher-persisted manifest.
///
/// The descriptor's MD5 gate and size come from the dispatcher NDJSON; the
/// revision and hash come from the same response's matching fields. Both are
/// needed: either rolling means this manifest proved different bytes.
fn persistent_manifest_digest(
    descriptor: &ManifestDescriptor,
    revision: u64,
    hash: &str,
) -> String {
    let mut out = String::new();
    digest_field(&mut out, "md5", &descriptor.expected_md5);
    digest_field(&mut out, "size", &descriptor.expected_size.to_string());
    digest_field(&mut out, "rev", &revision.to_string());
    digest_field(&mut out, "hash", hash);
    out
}

/// The identity of the dispatcher's audio manifest, which has no descriptor.
fn audio_manifest_digest(revision: u64, hash: &str) -> String {
    let mut out = String::new();
    digest_field(&mut out, "rev", &revision.to_string());
    digest_field(&mut out, "hash", hash);
    out
}

/// Fold a patch-build identity into a compact, deterministic string.
fn patch_manifest_digest(build: &PatchBuildIdentity) -> String {
    let mut out = String::new();
    digest_field(&mut out, "build_id", &build.build_id);
    digest_field(&mut out, "patch_id", &build.patch_id);
    digest_field(&mut out, "tag", &build.tag);
    out
}

/// Derive every manifest identity and owner from values already in hand.
///
/// `per_manifest` and `select_manifests` are both in selection order, so they
/// are zipped to pair each subsystem with its file list. The subsystem comes
/// from `matching_field`. No network request is made here and no full API
/// response is retained.
pub fn manifest_observations_of(
    meta: &Meta,
    per_manifest: &[FetchedManifest],
    observations: &TargetObservations,
) -> ManifestObservations {
    let mut out = ManifestObservations::default();

    // The categories are the main package's: this selection reads
    // `latest_build` (the pre-existing divergence from `effective_build`
    // a selected predownload target has), so it takes that same
    // package's categories and does not widen the divergence. A
    // selection error here is unreachable after the plan phase selected
    // successfully; warn and produce no chunk owners for this call.
    let selected = match crate::sophon::select_manifests(
        &meta.latest_build,
        &meta.branch.categories,
        &meta.audio,
        &meta.ignore,
    ) {
        Ok(selected) => selected,
        Err(e) => {
            tracing::warn!("chunk manifest selection failed; skipping chunk owners: {e:#}");
            Vec::new()
        }
    };
    // Both lists come from the same selection rule and are in selection order;
    // a silent truncation here would tag trailing rows with the wrong subsystem.
    let aligned = selected.len() == per_manifest.len();
    if !aligned {
        tracing::warn!(
            selected = selected.len(),
            fetched = per_manifest.len(),
            "chunk manifest identities and fetched lists disagree; skipping chunk owners"
        );
    }
    if aligned {
        for (manifest, fetched) in selected.into_iter().zip(per_manifest.iter()) {
            let subsystem = manifest.matching_field.clone();
            out.chunk.push(ManifestIdentity {
                family: ManifestFamily::Chunk,
                subsystem: subsystem.clone(),
                digest: chunk_manifest_digest(manifest),
            });
            let key = ManifestFamily::Chunk.key(&subsystem);
            for file in &fetched.files {
                // The same skip as `build_plan`: folders and empty names name no
                // file, so they cannot own a verified row.
                if file.is_folder() || file.file.is_empty() {
                    continue;
                }
                // The same normalization `build_plan` applies before a rel enters
                // the plan. A rel that cannot be cleaned earns no owner, so the
                // recorder skips it conservatively.
                if let Ok(rel) = util::clean_rel(&file.file) {
                    out.owners.entry(rel).or_insert_with(|| key.clone());
                }
            }
        }
    }

    if let Some(dispatch) = meta.dispatch.as_ref() {
        for descriptor in &dispatch.manifest_digests {
            let (revision, hash) = match descriptor.kind {
                ManifestKind::Res => (dispatch.res_revision, dispatch.res_hash.as_str()),
                ManifestKind::Data => (dispatch.data_revision, dispatch.data_hash.as_str()),
                ManifestKind::Silence => {
                    (dispatch.silence_revision, dispatch.silence_hash.as_str())
                }
            };
            out.persistent.push(ManifestIdentity {
                family: ManifestFamily::Persistent,
                subsystem: descriptor.kind.as_str().to_owned(),
                digest: persistent_manifest_digest(descriptor, revision, hash),
            });
        }
        out.persistent.push(ManifestIdentity {
            family: ManifestFamily::Persistent,
            subsystem: "audio".to_owned(),
            digest: audio_manifest_digest(dispatch.audio_revision, &dispatch.audio_hash),
        });
    }

    if let Some(patch) = observations.patch_build.as_ref() {
        out.patch = Some(ManifestIdentity {
            family: ManifestFamily::Patch,
            subsystem: "patch".to_owned(),
            digest: patch_manifest_digest(patch),
        });
    }
    if !meta.latest_build.build_id.is_empty() {
        let mut digest = String::new();
        digest_field(&mut digest, "build", &meta.latest_build.build_id);
        out.build = Some(ManifestIdentity {
            family: ManifestFamily::Chunk,
            subsystem: "build".to_owned(),
            digest,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::{dispatch, meta, observations};
    use super::*;
    use crate::sophon::SophonChunkFile;
    use girpr_fetch::hyp::ManifestFile;

    fn chunk_meta(field: &str, checksum: &str, id: &str, size: i64) -> ChunkManifestMeta {
        ChunkManifestMeta {
            category_id: field.to_owned(),
            category_name: field.to_owned(),
            matching_field: field.to_owned(),
            manifest: ManifestFile {
                id: id.to_owned(),
                checksum: checksum.to_owned(),
                compressed_size: size,
                uncompressed_size: size,
            },
            chunk_download: Default::default(),
            manifest_download: Default::default(),
        }
    }

    fn chunk_file(rel: &str) -> SophonChunkFile {
        SophonChunkFile {
            file: rel.to_owned(),
            chunks: Vec::new(),
            r#type: 0,
            size: 1,
            md5: "m".into(),
        }
    }

    /// The subsystem keys are pinned spellings; a fetched manifest's URL
    /// prefix is never mistaken for a subsystem or manifest id.
    #[test]
    fn manifest_observations_use_the_pinned_subsystem_keys() {
        let mut m = meta(None);
        m.dispatch = Some(dispatch("7.2.0"));
        m.latest_build.manifests = vec![
            chunk_meta("game", "c0", "m0", 10),
            chunk_meta("en-us", "c1", "m1", 20),
        ];
        let per = vec![
            FetchedManifest {
                url_prefix: "http://prefix/game".to_owned(),
                files: vec![chunk_file("game.pkg")],
            },
            FetchedManifest {
                url_prefix: "http://prefix/en".to_owned(),
                files: vec![chunk_file("vo.pkg")],
            },
        ];
        let obs = manifest_observations_of(&m, &per, &observations(Some("h"), Some("7.2.0")));

        let keys: Vec<String> = obs.all().iter().map(|identity| identity.key()).collect();
        assert_eq!(
            keys,
            vec![
                "chunk:game",
                "chunk:en-us",
                "persistent:res",
                "persistent:data",
                "persistent:silence_data",
                "persistent:audio",
                "patch:patch",
                "chunk:build",
            ]
        );
        assert_eq!(obs.owners["game.pkg"], "chunk:game");
        assert_eq!(obs.owners["vo.pkg"], "chunk:en-us");
    }

    /// Each file is cleaned exactly as `build_plan` cleans it, and the first
    /// manifest in selection order wins a duplicated rel.
    #[test]
    fn chunk_owners_clean_rels_and_keep_the_first_manifest() {
        let mut m = meta(None);
        m.latest_build.manifests = vec![
            chunk_meta("game", "c0", "m0", 10),
            chunk_meta("en-us", "c1", "m1", 20),
        ];
        let per = vec![
            FetchedManifest {
                url_prefix: "p0".to_owned(),
                files: vec![chunk_file("a\\b\\shared.pkg"), chunk_file("only.pkg")],
            },
            FetchedManifest {
                url_prefix: "p1".to_owned(),
                files: vec![chunk_file("a/b/shared.pkg")],
            },
        ];
        let obs = manifest_observations_of(&m, &per, &TargetObservations::default());
        assert_eq!(obs.owners["a/b/shared.pkg"], "chunk:game");
        assert_eq!(obs.owners["only.pkg"], "chunk:game");

        let mut folder = chunk_file("folder/");
        folder.r#type = 0x40;
        let per = vec![FetchedManifest {
            url_prefix: "p0".to_owned(),
            files: vec![folder, chunk_file("")],
        }];
        let obs = manifest_observations_of(&m, &per, &TargetObservations::default());
        assert!(
            obs.owners.is_empty(),
            "folders and empty names own no verified row"
        );
    }

    #[test]
    fn persistent_owners_use_the_built_plan_asset_source() {
        let mut obs = ManifestObservations::default();
        obs.note_persistent_owners([
            ("StreamingAssets/a.pkg", "res"),
            ("StreamingAssets/b.pkg", "data"),
        ]);
        assert_eq!(obs.owners["StreamingAssets/a.pkg"], "persistent:res");
        assert_eq!(obs.owners["StreamingAssets/b.pkg"], "persistent:data");
        // First wins, as with chunk owners.
        obs.note_persistent_owners([("StreamingAssets/a.pkg", "silence_data")]);
        assert_eq!(obs.owners["StreamingAssets/a.pkg"], "persistent:res");
    }

    /// Each digest folds only the fields that describe that manifest's bytes.
    #[test]
    fn manifest_digests_derive_from_the_expected_fields() {
        let d = dispatch("7.2.0");
        let base = persistent_manifest_digest(&d.manifest_digests[0], d.res_revision, &d.res_hash);
        assert!(base.contains("md5=2:m1"), "{base}");
        assert!(base.contains("size=1:1"), "{base}");
        assert!(base.contains("rev=1:1"), "{base}");
        assert!(base.contains("hash=1:r"), "{base}");

        let changed_md5 = ManifestDescriptor {
            expected_md5: "other".into(),
            ..d.manifest_digests[0].clone()
        };
        assert_ne!(
            base,
            persistent_manifest_digest(&changed_md5, d.res_revision, &d.res_hash)
        );
        assert_ne!(
            base,
            persistent_manifest_digest(&d.manifest_digests[0], 9, &d.res_hash)
        );
        assert_ne!(
            base,
            persistent_manifest_digest(&d.manifest_digests[0], d.res_revision, "other")
        );

        let chunk = chunk_meta("game", "c1", "m1", 10);
        let digest = chunk_manifest_digest(&chunk);
        assert!(digest.contains("checksum=2:c1"), "{digest}");
        assert!(digest.contains("id=2:m1"), "{digest}");
        assert!(digest.contains("size=2:10"), "{digest}");
        let mut changed_checksum = chunk.clone();
        changed_checksum.manifest.checksum = "c2".into();
        assert_ne!(digest, chunk_manifest_digest(&changed_checksum));

        // The build id is a separate no-row identity: a build-only roll moves
        // `chunk:build` while leaving the chunk manifest digest untouched.
        let per = vec![FetchedManifest {
            url_prefix: "p".to_owned(),
            files: vec![chunk_file("only.pkg")],
        }];
        let mut build_only = meta(None);
        build_only.latest_build.manifests = vec![chunk.clone()];
        let mut rolled = meta(None);
        rolled.latest_build.build_id = "b2".into();
        rolled.latest_build.manifests = vec![chunk.clone()];
        let a = manifest_observations_of(&build_only, &per, &TargetObservations::default());
        let b = manifest_observations_of(&rolled, &per, &TargetObservations::default());
        assert_eq!(a.chunk[0].digest, b.chunk[0].digest);
        assert_ne!(a.build.unwrap().digest, b.build.unwrap().digest);

        let audio = audio_manifest_digest(d.audio_revision, &d.audio_hash);
        assert!(audio.contains("rev=1:4"), "{audio}");
        assert!(audio.contains("hash=1:a"), "{audio}");
    }
}
