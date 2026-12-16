//! Identity comparisons for fast resume: the run fingerprint, the recorded
//! target, and the per-manifest roll decisions built from the observations.

use std::collections::{HashMap, HashSet};
use std::io;

use girpr_dispatch::DispatchInfo;
use girpr_fast_resume::{
    DispatchIdentity, Fingerprint, ManifestFamily, ManifestIdentity, StateError, TargetIdentity,
};

use super::observations::{ManifestObservations, TargetObservations};
use crate::config::{RunCtx, RunFailure};
use crate::repair::Meta;

/// Sentinel for `TargetIdentity::deprecated_list_hash` when the list was not
/// fetched (read-only mode) or the fetch failed.
///
/// This is the one place the sentinel is defined. Only two *different real*
/// hashes count as positive evidence of a roll; the sentinel on either side
/// never does, so a skipped or failed fetch cannot discard a record.
pub(super) const DEPRECATED_HASH_UNAVAILABLE: &str = "";

/// Record every output-affecting field of `ctx`, and none of the environmental
/// ones. The shape is destructured on purpose: a mismatch must be able to name
/// the field that differed via [`Fingerprint::differences`].
pub fn fingerprint_of(ctx: &RunCtx) -> Fingerprint {
    // The record stores plain spellings, sorted as strings; the codes'
    // spellings are their values, so the stored bytes are unchanged.
    let mut audio: Vec<String> = ctx
        .audio
        .iter()
        .map(|code| code.as_str().to_owned())
        .collect();
    audio.sort();
    Fingerprint {
        biz: ctx.biz.as_str().to_owned(),
        audio,
        audio_explicit: ctx.audio_explicit,
        include: patterns(ctx.path_scope.written_includes()),
        exclude: patterns(ctx.path_scope.written_excludes()),
        max_files: ctx.limits.files,
        max_delete_bytes: ctx.limits.delete_bytes,
        max_download_bytes: ctx.limits.download_bytes,
        max_write_bytes: ctx.limits.write_bytes,
        max_verified_download_bytes: ctx.limits.verified_download_bytes,
        max_verified_write_bytes: ctx.limits.verified_write_bytes,
        repair_mode: ctx.repair_mode.as_str().to_owned(),
        repair_mode_explicit: ctx.repair_mode_explicit,
        with_persistent: ctx.with_persistent,
        check_only: ctx.check_only,
        purge_only: ctx.purge_only,
        dry_run: ctx.dry_run,
        print_plan: ctx.print_plan,
        scan: ctx.scan,
        purge_before: ctx.purge_before,
        purge_after: ctx.purge_after,
        fail_fast: ctx.fail_fast,
        plan_out_requested: ctx.plan_out_requested,
        update_trusted: ctx.update_trusted,
        persistent_dispatch_override: ctx.persistent_dispatch_override.is_some(),
    }
}

/// Normalize each written glob the same way `PathScope::new` compiles it.
///
/// The accessors used here return one row per user-supplied pattern, never a
/// joined string, so a glob containing `", "` stays one row on both sides of
/// the `--resume` round-trip. `forward_slash` applies the same `\`-to-`/`
/// normalization the compiler applies, so two spellings of one glob are one
/// fingerprint.
fn patterns(written: Vec<String>) -> Vec<String> {
    written
        .iter()
        .map(|pattern| girpr_fs_names::forward_slash(pattern.as_str(), true))
        .collect()
}

/// The API-derived identity of the target this run is patching toward.
///
/// URLs, channel/server names and the on-disk `config.ini` version are absent
/// on purpose: they route or progress a run but do not describe verified bytes.
/// `biz` comes from the run config, not from `meta.config.game`: that field is
/// optional and may be empty, while the CLI/`--resume` biz always selects the
/// endpoints the metadata was fetched from. The deprecated-list hash comes from
/// the plan-phase observations; a missing one becomes the sentinel and is never
/// positive evidence. The build id, the patch identity and the dispatcher
/// revisions / hashes / manifest digests are per-manifest identities instead —
/// a roll in one of them does not invalidate unrelated verified rows.
pub fn target_identity_of(
    ctx: &RunCtx,
    meta: &Meta,
    observations: &TargetObservations,
) -> TargetIdentity {
    let mut diff_tags = meta.branch.diff_tags.clone();
    diff_tags.sort();
    let mut audio: Vec<String> = meta
        .audio
        .iter()
        .map(|code| code.as_str().to_owned())
        .collect();
    audio.sort();
    let mut ignore: Vec<String> = meta.ignore.iter().cloned().collect();
    ignore.sort();
    let mut blacklist: Vec<String> = meta.blacklist.iter().cloned().collect();
    blacklist.sort();

    let deprecated_list_hash = observations
        .deprecated_list_hash
        .clone()
        .unwrap_or_else(|| DEPRECATED_HASH_UNAVAILABLE.to_owned());

    TargetIdentity {
        biz: ctx.biz.as_str().to_owned(),
        branch: meta.branch.branch.clone(),
        package_id: meta.branch.package_id.clone(),
        latest_tag: meta.latest.clone(),
        latest_build_tag: meta.latest_build.tag.clone(),
        diff_tags,
        exe_file_name: meta.config.exe_file_name.clone(),
        default_download_mode: meta.config.default_download_mode.clone(),
        audio_scan_dir: meta.config.audio_pkg_scan_dir.clone(),
        audio_res_dir: meta.config.audio_pkg_res_dir.clone(),
        audio_cache_dir: meta.config.audio_pkg_cache_dir.clone(),
        audio,
        ignore,
        blacklist,
        deprecated_list_hash,
        dispatch: meta.dispatch.as_ref().map(dispatch_identity),
    }
}

/// Compare a fresh identity against the recorded one.
///
/// The leaf's [`TargetIdentity::differences`] compares every field literally,
/// which would report a roll when a best-effort fetch was skipped or failed.
/// Neutralize the one observation-backed field left here — the deprecated-list
/// hash — on *both* sides for that base comparison, then compare it here with
/// positive evidence only: a roll needs a recorded value and a fresh value that
/// are both present and different. The patch identity has moved to the
/// `patch:patch` manifest identity, so a patch roll is detected there instead
/// of here and does not discard unrelated rows. This is the one whole-record
/// identity check, run after the network fetch and before any mutation.
pub fn identity_differences(
    fresh: &TargetIdentity,
    recorded: &TargetIdentity,
) -> Vec<&'static str> {
    let mut base_fresh = fresh.clone();
    let mut base_recorded = recorded.clone();
    for side in [&mut base_fresh, &mut base_recorded] {
        side.deprecated_list_hash = DEPRECATED_HASH_UNAVAILABLE.to_owned();
    }
    let mut out = base_fresh.differences(&base_recorded);

    if present_and_different(&fresh.deprecated_list_hash, &recorded.deprecated_list_hash) {
        out.push("deprecated_list_hash");
    }
    out
}

/// Two real hashes that differ are positive evidence; either sentinel is not.
fn present_and_different(fresh: &str, recorded: &str) -> bool {
    fresh != DEPRECATED_HASH_UNAVAILABLE
        && recorded != DEPRECATED_HASH_UNAVAILABLE
        && fresh != recorded
}

/// Carry the recorded value into the observation this run could not make.
///
/// A skipped or failed deprecated-list fetch is absence of evidence, so
/// writing its sentinel over a recorded real value would destroy the ability
/// to notice a later roll. Every other field is freshly derived from the live
/// APIs. On a fresh run there is no recorded identity, so the sentinel stays
/// exactly as `target_identity_of` produced it. The patch observation is
/// carried forward separately, at the manifest-identity level, in
/// [`super::store`].
pub(super) fn carried_identity(
    mut fresh: TargetIdentity,
    recorded: Option<&TargetIdentity>,
) -> TargetIdentity {
    let Some(recorded) = recorded else {
        return fresh;
    };
    if fresh.deprecated_list_hash == DEPRECATED_HASH_UNAVAILABLE
        && recorded.deprecated_list_hash != DEPRECATED_HASH_UNAVAILABLE
    {
        fresh.deprecated_list_hash = recorded.deprecated_list_hash.clone();
    }
    fresh
}

/// Carry the recorded patch identity forward when this run could not observe
/// it. The patch fetch is the one best-effort manifest fetch whose failure is
/// not recorded anywhere else: without this, the next run would have nothing
/// to compare against and a real patch roll would be silently reused. Other
/// manifest families come from required fetches and are *not* merged — an
/// identity that genuinely disappeared must be removable by
/// [`super::store`].
pub fn carried_manifest_identities(
    fresh: &ManifestObservations,
    recorded: &[ManifestIdentity],
) -> Vec<ManifestIdentity> {
    let mut out: Vec<ManifestIdentity> = fresh.all().into_iter().cloned().collect();
    if fresh.patch.is_none() {
        let key = ManifestFamily::Patch.key("patch");
        if let Some(patch) = recorded.iter().find(|identity| identity.key() == key) {
            out.push(patch.clone());
        }
    }
    out
}

/// The partial-roll decision from comparing fresh manifest identities with the
/// record's. Kept as a plain value so the plan phase can act on it and unit
/// tests can exercise the comparison without a database.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestRoll {
    /// Keys whose verified rows are invalidated: a recorded digest changed, or
    /// a required-family key disappeared. A brand-new key never appears here.
    pub changed: Vec<String>,
    /// Whether the `manifests` table will differ after the store. Also true for
    /// a brand-new key, which adds an identity row but drops no rows.
    pub identities_changed: bool,
}

/// Compare fresh manifest identities with the recorded ones by table key.
///
/// A recorded key whose digest changed, or that vanished from a required
/// family, rolls only that manifest's rows. A brand-new key merely adds an
/// identity row. The best-effort `patch:patch` identity is carried forward by
/// [`super::store`] when its fetch failed, so its absence here is absence of
/// evidence:
/// it is neither a disappearance nor an identity-row change.
pub fn manifest_roll_of(
    fresh: &ManifestObservations,
    recorded: &[ManifestIdentity],
) -> ManifestRoll {
    let fresh_by_key: HashMap<String, String> = fresh
        .all()
        .into_iter()
        .map(|identity| (identity.key(), identity.digest.clone()))
        .collect();
    let recorded_keys: HashSet<String> = recorded.iter().map(|identity| identity.key()).collect();
    let patch_key = ManifestFamily::Patch.key("patch");

    let mut changed = Vec::new();
    for identity in recorded {
        let key = identity.key();
        match fresh_by_key.get(&key) {
            // Same key, same digest: this manifest proved the same bytes.
            Some(digest) if *digest == identity.digest => {}
            // Same key, different digest: this manifest rolled.
            Some(_) => changed.push(key),
            // The patch fetch is best-effort. Its failure is absence of
            // evidence, and `store` carries the recorded digest forward.
            None if key == patch_key => {}
            // A required-family key genuinely disappeared: its rows are stale.
            None => changed.push(key),
        }
    }

    let identities_changed =
        !changed.is_empty() || fresh_by_key.keys().any(|key| !recorded_keys.contains(key));

    ManifestRoll {
        changed,
        identities_changed,
    }
}

fn dispatch_identity(dispatch: &DispatchInfo) -> DispatchIdentity {
    DispatchIdentity {
        game_version: dispatch.game_version.clone(),
        codename: dispatch.codename.clone(),
    }
}

/// Classify a failure to open or read the fast-resume record.
///
/// An I/O failure (permission, a vanished or unreadable file, a full disk)
/// and a busy sidecar are environment failures: the caller did nothing
/// wrong, and the same failure while storing the record is already the
/// write class, so reading it must agree. A record that is present but
/// unusable — corrupt bytes, an unknown state version or config revision —
/// stays a usage error: under `--resume` that is the documented class for
/// a missing/corrupt/incompatible record, and the record is kept either
/// way. Callers intercept the no-record case (a not-found at open) before
/// this classification; it is never routed here.
///
/// Two I/O kinds are corrupt-record evidence, not disk failures: the
/// database layer reports a file that is not a database (a bad header, an
/// empty or truncated file) as `InvalidData`/`UnexpectedEof` I/O errors.
/// Genuine operating-system failures carry their own kinds (permission,
/// storage full, read-only file system, …), so the kind is what separates
/// "the bytes cannot be trusted" from "the disk cannot be reached".
pub(crate) fn record_failure(message: String, error: &StateError) -> RunFailure {
    match error {
        StateError::Io(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            RunFailure::usage(anyhow::Error::msg(message))
        }
        StateError::Io(_) | StateError::Busy => RunFailure::write(anyhow::Error::msg(message)),
        StateError::Corrupt(_)
        | StateError::VersionMismatch { .. }
        | StateError::ConfigRevisionMismatch { .. } => {
            RunFailure::usage(anyhow::Error::msg(message))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::manifest_observations_of;
    use super::super::tests::{dispatch, identity, meta, observations, verified};
    use super::super::{Session, SessionMode, VerifiedFile};
    use super::*;
    use crate::Biz;
    use crate::repair::persistent::DispatchOverride;
    use crate::repair::scope::Limits;
    use crate::retry::BackoffPolicy;
    use crate::test_support::ctx_default;
    use girpr_fast_resume::{CONFIG_REVISION, ManifestFamily, STATE_VERSION, StateError};
    use girpr_repair_policy::RepairMode;
    use std::collections::HashSet;
    use std::io;
    use std::path::PathBuf;

    fn reuse_with(files: Vec<VerifiedFile>) -> Session {
        let mut session = Session::new(PathBuf::from("unused-state"));
        session.mode = SessionMode::Reuse {
            files,
            session_end_ns: 3,
        };
        session
    }

    #[test]
    fn fingerprint_records_every_output_field_and_the_test_seam() {
        let mut ctx = ctx_default(PathBuf::from("game"));
        let plain = fingerprint_of(&ctx);
        assert_eq!(plain.biz, "hk4e_global");
        assert_eq!(plain.repair_mode, "auto");
        assert!(!plain.persistent_dispatch_override);
        assert!(!plain.plan_out_requested);
        assert!(!plain.update_trusted);

        ctx.biz = Biz::Hk4eCn;
        ctx.audio = HashSet::from([
            girpr_audio_language::AudioCode::JA_JP,
            girpr_audio_language::AudioCode::EN_US,
        ]);
        ctx.audio_explicit = true;
        ctx.path_scope =
            girpr_repair_plan::PathScope::new(&["game\\*.blk".into()], &["**/tmp/**".into()])
                .unwrap();
        ctx.limits = Limits {
            files: Some(1),
            delete_bytes: Some(2),
            download_bytes: Some(3),
            write_bytes: Some(4),
            verified_download_bytes: Some(5),
            verified_write_bytes: Some(6),
            global_mem_budget_bytes: Some(7),
            job_mem_budget_bytes: Some(8),
        };
        ctx.repair_mode = RepairMode::Temp;
        ctx.repair_mode_explicit = true;
        ctx.with_persistent = true;
        ctx.check_only = true;
        ctx.purge_only = true;
        ctx.dry_run = true;
        ctx.print_plan = true;
        ctx.scan = true;
        ctx.purge_before = true;
        ctx.purge_after = true;
        ctx.fail_fast = true;
        ctx.plan_out = Some(PathBuf::from("plan.json"));
        ctx.plan_out_requested = true;
        ctx.update_trusted = true;
        ctx.persistent_dispatch_override = Some(DispatchOverride::new(|_, _| Err("seam".into())));

        let fp = fingerprint_of(&ctx);
        assert_eq!(fp.biz, "hk4e_cn");
        assert_eq!(fp.audio, vec!["en-us", "ja-jp"]);
        assert_eq!(fp.include, vec!["game/*.blk"]);
        assert_eq!(fp.exclude, vec!["**/tmp/**"]);
        assert_eq!(fp.max_files, Some(1));
        assert_eq!(fp.max_delete_bytes, Some(2));
        assert_eq!(fp.max_download_bytes, Some(3));
        assert_eq!(fp.max_write_bytes, Some(4));
        assert_eq!(fp.max_verified_download_bytes, Some(5));
        assert_eq!(fp.max_verified_write_bytes, Some(6));
        assert_eq!(fp.repair_mode, "temp");
        assert!(fp.repair_mode_explicit);
        assert!(fp.with_persistent && fp.check_only && fp.purge_only && fp.dry_run);
        assert!(fp.print_plan && fp.scan && fp.purge_before && fp.purge_after && fp.fail_fast);
        assert!(fp.plan_out_requested);
        assert!(fp.update_trusted);
        assert!(fp.persistent_dispatch_override);
    }

    #[test]
    fn fingerprint_ignores_environmental_fields() {
        let mut ctx = ctx_default(PathBuf::from("game"));
        let before = fingerprint_of(&ctx);
        ctx.game_dir = PathBuf::from("elsewhere");
        ctx.jobs = 16;
        ctx.chunk_window = 9;
        ctx.endpoints.hyp_base_override = Some("http://elsewhere".into());
        ctx.endpoints.sophon_base_override = Some("http://elsewhere".into());
        ctx.endpoints.hyp_base_env_override = Some("http://elsewhere".into());
        ctx.endpoints.sophon_base_env_override = Some("http://elsewhere".into());
        ctx.output = crate::report::OutputFormat::Json;
        ctx.backoff = BackoffPolicy::real();
        // The RAM budgets are environmental like `--jobs` (P6): they change
        // how a file is repaired, never what a verified row means.
        ctx.limits.global_mem_budget_bytes = Some(4096);
        ctx.limits.job_mem_budget_bytes = Some(2048);
        // Staging is environmental too: the store path, the stage-only mode
        // bit and the stage target never enter the fingerprint (a stage-only
        // run conflicts with both resume modes, so there is no record to
        // restore a target into).
        ctx.staging_dir = Some(PathBuf::from("elsewhere-store"));
        ctx.stage_only = true;
        ctx.stage_target = crate::config::StageTarget::Predownload;
        // `--patch` is environmental too: it is supplied per resumed
        // run like the staging path and never fingerprinted -- patching
        // changes spend, never what a verified row means (every patched
        // byte still passes the same whole-file gate a chunk writes
        // through), so `CONFIG_REVISION` stays put.
        ctx.patch_enabled = true;
        assert_eq!(fingerprint_of(&ctx), before);
    }

    #[test]
    fn fingerprint_round_trips_a_glob_containing_comma_space() {
        let mut ctx = ctx_default(PathBuf::from("game"));
        // A glob with a literal ", " used to be split by the describe/split
        // path into two bogus rows. The exact rows must survive the round-trip
        // `--resume` performs when it rebuilds `PathScope` from the record.
        ctx.path_scope =
            girpr_repair_plan::PathScope::new(&["a, b/*.dat".into()], &["skip, me/*.dat".into()])
                .unwrap();
        let fp = fingerprint_of(&ctx);
        assert_eq!(fp.include, vec!["a, b/*.dat"]);
        assert_eq!(fp.exclude, vec!["skip, me/*.dat"]);

        let mut restored = ctx_default(PathBuf::from("game"));
        restored.resume = true;
        restored.path_scope = girpr_repair_plan::PathScope::new(&fp.include, &fp.exclude).unwrap();
        assert_eq!(fingerprint_of(&restored), fp);
    }

    #[test]
    fn target_identity_uses_api_values_and_compares_versions_exactly() {
        let ctx = ctx_default(PathBuf::from("game"));
        let none = TargetObservations::default();
        let base = meta(None);
        let identity = target_identity_of(&ctx, &base, &none);
        assert_eq!(identity.biz, "hk4e_global");
        assert_eq!(identity.branch, "main");
        assert_eq!(identity.package_id, "pkg");
        assert_eq!(identity.latest_tag, "7.2.0");
        assert_eq!(identity.latest_build_tag, "7.2.0");
        assert_eq!(identity.diff_tags, vec!["7.0.0", "7.1.0"]);
        assert_eq!(identity.exe_file_name, "game.exe");
        assert_eq!(identity.audio, vec!["en-us", "zh-cn"]);
        assert_eq!(identity.ignore, vec!["x"]);
        assert_eq!(identity.blacklist, vec!["y"]);
        assert!(identity.dispatch.is_none());
        assert_eq!(identity.deprecated_list_hash, DEPRECATED_HASH_UNAVAILABLE);
        assert!(
            identity_differences(&identity, &target_identity_of(&ctx, &base, &none)).is_empty()
        );

        let with_dispatch = meta(Some(dispatch("7.2.0")));
        let recorded = target_identity_of(&ctx, &with_dispatch, &none);
        let mut respelled = meta(Some(dispatch("7.2_live")));
        respelled.latest = "7.2.1".into(); // latest_tag is a roll on its own, too
        let respelled = target_identity_of(&ctx, &respelled, &none);
        assert_eq!(
            identity_differences(&respelled, &recorded),
            vec!["latest_tag", "dispatch.game_version"]
        );

        let mut rolled = meta(Some(dispatch("7.3.0")));
        rolled.config.exe_file_name = "other.exe".into();
        let rolled = target_identity_of(&ctx, &rolled, &none);
        assert_eq!(
            identity_differences(&rolled, &recorded),
            vec!["exe_file_name", "dispatch.game_version"]
        );
    }

    #[test]
    fn target_biz_comes_from_ctx_not_the_optional_game_config() {
        let mut m = meta(None);
        m.config.game.as_mut().unwrap().biz = "a_different_biz".into();
        let mut ctx = ctx_default(PathBuf::from("game"));
        ctx.biz = Biz::Hk4eCn;
        let identity = target_identity_of(&ctx, &m, &TargetObservations::default());
        assert_eq!(identity.biz, "hk4e_cn");
    }

    #[test]
    fn a_changed_deprecated_hash_rolls_the_target() {
        let ctx = ctx_default(PathBuf::from("game"));
        let base = meta(None);
        let recorded =
            target_identity_of(&ctx, &base, &observations(Some("hash-a"), Some("7.2.0")));
        let fresh = target_identity_of(&ctx, &base, &observations(Some("hash-b"), Some("7.2.0")));
        assert_eq!(
            identity_differences(&fresh, &recorded),
            vec!["deprecated_list_hash"]
        );
    }

    #[test]
    fn a_changed_patch_build_rolls_only_the_patch_manifest_identity() {
        let ctx = ctx_default(PathBuf::from("game"));
        let base = meta(None);
        let recorded =
            target_identity_of(&ctx, &base, &observations(Some("hash-a"), Some("7.2.0")));
        let fresh = target_identity_of(&ctx, &base, &observations(Some("hash-a"), Some("7.3.0")));
        // A patch change no longer rolls the whole record: it is a per-manifest
        // identity, so unrelated verified rows survive it.
        assert!(identity_differences(&fresh, &recorded).is_empty());

        let recorded_patch =
            manifest_observations_of(&base, &[], &observations(Some("hash-a"), Some("7.2.0")))
                .patch
                .expect("a patch observation yields a manifest identity");
        let fresh_patch =
            manifest_observations_of(&base, &[], &observations(Some("hash-a"), Some("7.3.0")))
                .patch
                .expect("a patch observation yields a manifest identity");
        assert_eq!(recorded_patch.key(), "patch:patch");
        assert_ne!(recorded_patch.digest, fresh_patch.digest);
    }

    #[test]
    fn missing_or_failed_observations_are_not_positive_evidence() {
        let ctx = ctx_default(PathBuf::from("game"));
        let base = meta(None);
        let recorded =
            target_identity_of(&ctx, &base, &observations(Some("hash-a"), Some("7.2.0")));

        // The deprecated-list fetch failed this time: its sentinel is not a
        // roll, in this direction or the reverse one.
        let skipped = target_identity_of(&ctx, &base, &TargetObservations::default());
        assert!(identity_differences(&skipped, &recorded).is_empty());
        assert!(identity_differences(&recorded, &skipped).is_empty());

        // A missing deprecated hash must not hide a real roll of it.
        let partial = target_identity_of(&ctx, &base, &observations(None, Some("7.3.0")));
        assert!(identity_differences(&partial, &recorded).is_empty());
        let partial = target_identity_of(&ctx, &base, &observations(Some("hash-b"), None));
        assert_eq!(
            identity_differences(&partial, &recorded),
            vec!["deprecated_list_hash"]
        );
    }

    /// A changed chunk digest drops only that subsystem's rows: the other
    /// chunk's rows survive, and the record itself is untouched.
    #[test]
    fn a_changed_chunk_digest_drops_only_that_subsystems_rows() {
        let recorded = vec![
            identity(ManifestFamily::Chunk, "en-us", "d1"),
            identity(ManifestFamily::Chunk, "zh-cn", "d2"),
        ];
        let fresh = ManifestObservations {
            chunk: vec![
                identity(ManifestFamily::Chunk, "en-us", "d1-rolled"),
                identity(ManifestFamily::Chunk, "zh-cn", "d2"),
            ],
            ..ManifestObservations::default()
        };
        let roll = manifest_roll_of(&fresh, &recorded);
        assert_eq!(roll.changed, vec!["chunk:en-us"]);
        assert!(roll.identities_changed);

        let mut session = reuse_with(vec![
            verified("en.pkg", "chunk:en-us"),
            verified("zh.pkg", "chunk:zh-cn"),
        ]);
        assert_eq!(session.note_manifest_roll(&roll.changed), vec!["en.pkg"]);
        assert_eq!(session.verified().len(), 1);
        assert_eq!(session.verified()[0].rel, "zh.pkg");
        assert!(
            session.manifest_rolled,
            "a partial roll is reported as updated"
        );
        assert!(!session.rolled, "a partial roll is not a whole-record roll");
        assert!(session.should_store(), "the record is kept, not discarded");
    }

    /// A persistent-family change is just as selective as a chunk change.
    #[test]
    fn a_persistent_digest_change_drops_only_persistent_rows() {
        let recorded = vec![
            identity(ManifestFamily::Persistent, "res", "r1"),
            identity(ManifestFamily::Chunk, "en-us", "c1"),
        ];
        let fresh = ManifestObservations {
            chunk: vec![identity(ManifestFamily::Chunk, "en-us", "c1")],
            persistent: vec![identity(ManifestFamily::Persistent, "res", "r2")],
            ..ManifestObservations::default()
        };
        let roll = manifest_roll_of(&fresh, &recorded);
        assert_eq!(roll.changed, vec!["persistent:res"]);

        let mut session = reuse_with(vec![
            verified("res.pkg", "persistent:res"),
            verified("en.pkg", "chunk:en-us"),
        ]);
        assert_eq!(session.note_manifest_roll(&roll.changed), vec!["res.pkg"]);
        assert_eq!(session.verified().len(), 1);
        assert_eq!(session.verified()[0].rel, "en.pkg");
    }

    /// A new subsystem is an added identity row, not a roll: nothing is
    /// invalidated even though the `manifests` table will change.
    #[test]
    fn a_new_manifest_adds_no_drops() {
        let recorded = vec![identity(ManifestFamily::Chunk, "en-us", "d1")];
        let fresh = ManifestObservations {
            chunk: vec![
                identity(ManifestFamily::Chunk, "en-us", "d1"),
                identity(ManifestFamily::Chunk, "game", "new"),
            ],
            ..ManifestObservations::default()
        };
        let roll = manifest_roll_of(&fresh, &recorded);
        assert!(
            roll.changed.is_empty(),
            "a brand-new key never invalidates rows"
        );
        assert!(
            roll.identities_changed,
            "the new identity row still makes the store an update"
        );

        let mut session = reuse_with(vec![verified("en.pkg", "chunk:en-us")]);
        assert!(session.note_manifest_roll(&roll.changed).is_empty());
        assert_eq!(session.verified().len(), 1);
    }

    /// A required-family key that vanished from the fresh observations rolls
    /// only the rows that key proved.
    #[test]
    fn a_disappeared_required_manifest_drops_its_rows() {
        let recorded = vec![
            identity(ManifestFamily::Chunk, "en-us", "d1"),
            identity(ManifestFamily::Chunk, "fr-fr", "d3"),
        ];
        let fresh = ManifestObservations {
            chunk: vec![identity(ManifestFamily::Chunk, "en-us", "d1")],
            ..ManifestObservations::default()
        };
        let roll = manifest_roll_of(&fresh, &recorded);
        assert_eq!(roll.changed, vec!["chunk:fr-fr"]);
        assert!(roll.identities_changed);

        let mut session = reuse_with(vec![
            verified("en.pkg", "chunk:en-us"),
            verified("fr.pkg", "chunk:fr-fr"),
        ]);
        assert_eq!(session.note_manifest_roll(&roll.changed), vec!["fr.pkg"]);
        assert_eq!(session.verified().len(), 1);
        assert_eq!(session.verified()[0].rel, "en.pkg");
    }

    /// The patch fetch is best-effort: its absence is absence of evidence, so
    /// the recorded digest is carried forward and no row is dropped. A real
    /// patch digest change, by contrast, is a roll (of an identity with no
    /// verified rows).
    #[test]
    fn a_failed_patch_observation_is_not_a_roll() {
        let recorded = vec![
            identity(ManifestFamily::Patch, "patch", "p1"),
            identity(ManifestFamily::Chunk, "en-us", "c1"),
        ];
        let chunk = vec![identity(ManifestFamily::Chunk, "en-us", "c1")];

        let absent = manifest_roll_of(
            &ManifestObservations {
                chunk: chunk.clone(),
                ..ManifestObservations::default()
            },
            &recorded,
        );
        assert_eq!(
            absent,
            ManifestRoll {
                changed: Vec::new(),
                identities_changed: false,
            },
            "a failed patch fetch is not positive evidence of a roll"
        );

        let rolled = manifest_roll_of(
            &ManifestObservations {
                chunk,
                patch: Some(identity(ManifestFamily::Patch, "patch", "p2")),
                ..ManifestObservations::default()
            },
            &recorded,
        );
        assert_eq!(rolled.changed, vec!["patch:patch"]);
        assert!(rolled.identities_changed);
        let mut session = reuse_with(vec![verified("en.pkg", "chunk:en-us")]);
        assert!(
            session.note_manifest_roll(&rolled.changed).is_empty(),
            "the patch identity owns no verified rows"
        );
        assert_eq!(session.verified().len(), 1);
    }

    /// Every record-error arm keeps its class: I/O and busy are the write
    /// class (the store path's class for the same failures), a corrupt or
    /// wrongly-versioned record is usage, and the caller's message naming
    /// the path and operation survives either way.
    #[test]
    fn record_failures_split_io_and_busy_from_unusable_records() {
        let cases = [
            (
                StateError::Io(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the record cannot be opened",
                )),
                crate::config::RunExit::Write,
            ),
            (StateError::Busy, crate::config::RunExit::Write),
            // A file that is not a database (bad header, empty, truncated)
            // arrives dressed as I/O of these kinds; it is corrupt-record
            // evidence, so it keeps the usage class.
            (
                StateError::Io(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Not a redb database: magic number mismatch",
                )),
                crate::config::RunExit::Usage,
            ),
            (
                StateError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "failed to fill whole buffer",
                )),
                crate::config::RunExit::Usage,
            ),
            (
                StateError::Corrupt("bad row".into()),
                crate::config::RunExit::Usage,
            ),
            (
                StateError::VersionMismatch {
                    found: 99,
                    expected: STATE_VERSION,
                },
                crate::config::RunExit::Usage,
            ),
            (
                StateError::ConfigRevisionMismatch {
                    found: 99,
                    expected: CONFIG_REVISION,
                },
                crate::config::RunExit::Usage,
            ),
        ];
        for (error, expected) in cases {
            let failure = record_failure("cannot read the record at X".into(), &error);
            assert_eq!(failure.exit_code, expected, "{error}");
            assert_eq!(
                format!("{failure:#}"),
                "cannot read the record at X",
                "{error}"
            );
        }
    }
}
