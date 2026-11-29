//! Session lifecycle and identity checks for fast resume.
//!
//! This is the facade-side half of the feature. The [`girpr_fast_resume`] leaf
//! owns the byte format and the pure comparisons; this module answers the two
//! questions the phases have to ask: *is this record usable for this run?* and
//! *did the target roll while the live APIs were queried?*
//!
//! Nothing here writes a row or skips a file. Those hooks arrive in later
//! commits; this one only prepares the session, warns, and discards a record
//! when there is positive evidence that its verdicts no longer describe the
//! target. A failed fetch or a record I/O error never deletes evidence.

use std::io;
use std::path::{Path, PathBuf};

use anyhow::anyhow;

use girpr_fast_resume::{
    DispatchIdentity, Fingerprint, ManifestDigestIdentity, MetaRows, StateDb, StateError,
    TargetIdentity, VerifiedRec, lock_sidecar_path, state_path,
};

use crate::config::{RunCtx, RunFailure};
use crate::repair::Meta;

/// One verified path as loaded from the record's `files` table.
///
/// The stat guard (a later commit) folds these into the plan as skips; until
/// then they are carried unchanged from the one snapshot taken in [`prepare`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedFile {
    pub rel: String,
    pub rec: VerifiedRec,
}

/// What this run may do with the session record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionMode {
    /// Neither opt-in: the record was discarded (if one existed) and stays
    /// untouched by the rest of the run.
    Plain,
    /// Opt-in with no usable record: a fresh session that a later commit will
    /// write before `execute_phase` returns.
    Fresh,
    /// A compatible record: verified rows and the session-end guard value came
    /// from one read snapshot.
    Reuse {
        files: Vec<VerifiedFile>,
        session_end_ns: i64,
    },
    /// Positive evidence invalidated the record this run: no skip and no store.
    Discarded,
}

/// The prepared session, lent to both phases.
///
/// `fingerprint` is the configuration a later store would write; `dropped_rows`
/// collects rows the future stat guard removes. Both are public because the
/// recorder and the store are part of this same module family.
pub struct Session {
    pub mode: SessionMode,
    pub fingerprint: Option<Fingerprint>,
    /// Rows the later stat guard drops; kept here so recorder and store share
    /// the same session value.
    #[allow(dead_code)]
    pub dropped_rows: Vec<String>,
    /// The record's path, kept so a roll can discard it without reopening redb.
    state_path: PathBuf,
    /// The record's target identity, when a compatible record was loaded.
    target: Option<TargetIdentity>,
}

impl Session {
    fn new(state_path: PathBuf) -> Self {
        Self {
            mode: SessionMode::Plain,
            fingerprint: None,
            dropped_rows: Vec::new(),
            state_path,
            target: None,
        }
    }

    /// The verified rows this run may skip, empty unless a record was reused.
    #[allow(dead_code)] // consumed by the scan/store hooks in a later commit
    pub fn verified(&self) -> &[VerifiedFile] {
        match &self.mode {
            SessionMode::Reuse { files, .. } => files,
            _ => &[],
        }
    }

    /// The identity recorded by the reused record, if any.
    pub(crate) fn recorded_target(&self) -> Option<&TargetIdentity> {
        self.target.as_ref()
    }

    /// A live target roll: warn, best-effort-discard the record, and make sure
    /// neither the scan nor the store treats this run as a resume.
    ///
    /// A failed delete is a warning, never a run failure: the record may already
    /// be gone, and the run against the new target must proceed either way.
    pub fn note_target_roll(&mut self) {
        tracing::warn!(
            path = %self.state_path.display(),
            "fast-resume record discarded: the live target rolled"
        );
        discard_best_effort(&self.state_path);
        self.mode = SessionMode::Discarded;
        self.target = None;
    }

    /// Only a fresh or reused session may write a record. Plain and discarded
    /// runs leave the file alone after the prepare-time discard.
    #[allow(dead_code)] // consumed by the store hook in a later commit
    pub fn should_store(&self) -> bool {
        matches!(self.mode, SessionMode::Fresh | SessionMode::Reuse { .. })
    }
}

/// Record every output-affecting field of `ctx`, and none of the environmental
/// ones. The shape is destructured on purpose: a mismatch must be able to name
/// the field that differed via [`Fingerprint::differences`].
pub fn fingerprint_of(ctx: &RunCtx) -> Fingerprint {
    let mut audio: Vec<String> = ctx.audio.iter().cloned().collect();
    audio.sort();
    Fingerprint {
        biz: ctx.biz.as_str().to_owned(),
        audio,
        audio_explicit: ctx.audio_explicit,
        include: patterns(ctx.path_scope.describe_includes()),
        exclude: patterns(ctx.path_scope.describe_excludes()),
        max_files: ctx.limits.files,
        max_delete_bytes: ctx.limits.delete_bytes,
        max_download_bytes: ctx.limits.download_bytes,
        max_write_bytes: ctx.limits.write_bytes,
        max_verified_download_bytes: ctx.limits.verified_download_bytes,
        max_verified_write_bytes: ctx.limits.verified_write_bytes,
        max_ram_bytes: ctx.limits.ram_bytes,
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
        plan_out_requested: ctx.plan_out.is_some(),
        persistent_dispatch_override: ctx.persistent_dispatch_override.is_some(),
    }
}

/// Turn `PathScope`'s compiled-pattern description back into canonical rows.
///
/// `describe_includes` / `describe_excludes` are the only read access the
/// compiled scope exposes; they join the written patterns with `", "`. Splitting
/// on that same separator reproduces the rows, and `forward_slash` applies the
/// same `\`-to-`/` normalization `PathScope::new` compiles with, so two spellings
/// of one glob are one fingerprint. (A glob that literally contains `", "`
/// cannot be represented in this one string; the conservative result is a
/// fingerprint mismatch rather than a silent reuse.)
fn patterns(description: String) -> Vec<String> {
    if description.is_empty() {
        Vec::new()
    } else {
        description
            .split(", ")
            .map(|pattern| girpr_fs_names::forward_slash(pattern, true))
            .collect()
    }
}

/// The API-derived identity of the target `meta` describes.
///
/// URLs, channel/server names and the on-disk `config.ini` version are absent
/// on purpose: they route or progress a run but do not describe verified bytes.
/// The deprecated-name list and the patch build are fetched by later phases, so
/// this commit pins their stable placeholders; both the recorded and the fresh
/// side go through this one function, so no false roll results.
pub fn target_identity_of(meta: &Meta) -> TargetIdentity {
    let mut diff_tags = meta.branch.diff_tags.clone();
    diff_tags.sort();
    let mut audio: Vec<String> = meta.audio.iter().cloned().collect();
    audio.sort();
    let mut ignore: Vec<String> = meta.ignore.iter().cloned().collect();
    ignore.sort();
    let mut blacklist: Vec<String> = meta.blacklist.iter().cloned().collect();
    blacklist.sort();

    // The deprecated response has no version field; its names are content, so
    // they are hashed. Until that response is carried on `Meta`, the empty-list
    // digest is the stable value on both sides of the comparison.
    let deprecated_list_hash = girpr_digest::sha256_hex(&[]);

    TargetIdentity {
        biz: meta
            .config
            .game
            .as_ref()
            .map(|game| game.biz.clone())
            .unwrap_or_default(),
        branch: meta.branch.branch.clone(),
        package_id: meta.branch.package_id.clone(),
        latest_tag: meta.latest.clone(),
        latest_build_id: meta.latest_build.build_id.clone(),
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
        patch_build_id: None,
        patch_id: None,
        patch_tag: None,
        dispatch: meta.dispatch.as_ref().map(dispatch_identity),
    }
}

fn dispatch_identity(dispatch: &girpr_dispatch::DispatchInfo) -> DispatchIdentity {
    DispatchIdentity {
        game_version: dispatch.game_version.clone(),
        codename: dispatch.codename.clone(),
        res_revision: dispatch.res_revision.to_string(),
        data_revision: dispatch.data_revision.to_string(),
        silence_revision: dispatch.silence_revision.to_string(),
        audio_revision: dispatch.audio_revision.to_string(),
        res_hash: dispatch.res_hash.clone(),
        data_hash: dispatch.data_hash.clone(),
        silence_hash: dispatch.silence_hash.clone(),
        audio_hash: dispatch.audio_hash.clone(),
        manifest_digests: dispatch
            .manifest_digests
            .iter()
            .map(|digest| ManifestDigestIdentity {
                expected_md5: digest.expected_md5.clone(),
                expected_size: digest.expected_size,
                mirror_rel: digest.mirror_rel.clone(),
            })
            .collect(),
    }
}

/// Called from `run()` after argument validation and before `plan_phase`.
///
/// The plain run only discards; the two opt-ins open the record read-only, take
/// one snapshot of its rows, and leave the handle closed so a later store can
/// take the exclusive sidecar under the install lock.
pub fn prepare(ctx: &RunCtx) -> Result<Session, RunFailure> {
    let session = Session::new(state_path(&ctx.game_dir));

    // Unflagged: self-cleaning, best-effort, warning only. A delete failure is
    // not a run failure and the warning is stderr only — no SUMMARY key.
    if !ctx.fast_resume && !ctx.resume {
        if session.state_path.exists() || lock_sidecar_path(&session.state_path).exists() {
            discard_best_effort(&session.state_path);
            tracing::warn!(
                path = %session.state_path.display(),
                "discarded the fast-resume record: an unflagged run does not reuse it"
            );
        }
        return Ok(session);
    }

    let current = fingerprint_of(ctx);
    let db = match StateDb::open_existing(&ctx.game_dir) {
        Ok(db) => db,
        Err(StateError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            // `--fast-resume` starts fresh; under `--resume` the file vanished
            // between `into_ctx` and here, which is worth a warning but is not
            // a reason to invent a config or fail the run.
            if ctx.resume {
                tracing::warn!(
                    path = %session.state_path.display(),
                    "the fast-resume record vanished after configuration was loaded; running fresh"
                );
            }
            return fresh(session, current);
        }
        Err(StateError::VersionMismatch { found, expected }) if ctx.fast_resume => {
            tracing::warn!(
                path = %session.state_path.display(),
                found,
                expected,
                "discarded the fast-resume record: unsupported state version"
            );
            discard_best_effort(&session.state_path);
            return fresh(session, current);
        }
        Err(StateError::ConfigRevisionMismatch { found, expected }) if ctx.fast_resume => {
            tracing::warn!(
                path = %session.state_path.display(),
                found,
                expected,
                "discarded the fast-resume record: incompatible config revision"
            );
            discard_best_effort(&session.state_path);
            return fresh(session, current);
        }
        Err(StateError::Corrupt(reason)) if ctx.fast_resume => {
            tracing::warn!(
                path = %session.state_path.display(),
                %reason,
                "discarded the fast-resume record: the database could not be decoded"
            );
            discard_best_effort(&session.state_path);
            return fresh(session, current);
        }
        // Busy, a real I/O error, or any unusable record under `--resume`: the
        // CLI has already refused those once, and here they stay usage errors.
        // Nothing is deleted — an I/O failure is not evidence that the recorded
        // verdicts are wrong, so the file is kept for inspection.
        Err(e) => {
            return Err(RunFailure::usage(anyhow!(
                "cannot use the fast-resume record at {}: {e}",
                session.state_path.display()
            )));
        }
    };

    let meta_rows = db.read_meta().map_err(|e| {
        RunFailure::usage(anyhow!(
            "cannot read the fast-resume record at {}: {e}",
            session.state_path.display()
        ))
    })?;

    if ctx.fast_resume {
        let differences = current.differences(&meta_rows.fingerprint);
        if !differences.is_empty() {
            // Keep the record: the caller may want to fix the flags and retry.
            return Err(RunFailure::usage(anyhow!(
                "--fast-resume cannot reuse the recorded session; differing config fields: {} \
                 (record kept at {})",
                differences.join(", "),
                session.state_path.display()
            )));
        }
    } else {
        // `into_ctx` built the config from this record. Re-validate it here in
        // case the file was replaced in between. The plan-out *path* is
        // environmental and deliberately not restored by `into_ctx`, so its
        // presence bit alone is not a fresh mismatch on this side.
        let mut comparable = current.clone();
        comparable.plan_out_requested = meta_rows.fingerprint.plan_out_requested;
        let differences = comparable.differences(&meta_rows.fingerprint);
        if !differences.is_empty() {
            return Err(RunFailure::usage(anyhow!(
                "--resume record at {} no longer matches the loaded config: {}",
                session.state_path.display(),
                differences.join(", ")
            )));
        }
    }

    let files = db
        .snapshot_files()
        .map_err(|e| {
            RunFailure::usage(anyhow!(
                "cannot read verified rows from the fast-resume record at {}: {e}",
                session.state_path.display()
            ))
        })?
        .into_iter()
        .map(|(rel, rec)| VerifiedFile { rel, rec })
        .collect();
    // Close the shared sidecar before any later writer needs the exclusive one.
    drop(db);

    reuse(session, current, meta_rows, files, ctx.resume)
}

fn fresh(mut session: Session, fingerprint: Fingerprint) -> Result<Session, RunFailure> {
    session.mode = SessionMode::Fresh;
    session.fingerprint = Some(fingerprint);
    Ok(session)
}

fn reuse(
    mut session: Session,
    fingerprint: Fingerprint,
    rows: MetaRows,
    files: Vec<VerifiedFile>,
    resumed: bool,
) -> Result<Session, RunFailure> {
    let MetaRows {
        target,
        session_end_ns,
        fingerprint: recorded_fingerprint,
        ..
    } = rows;
    session.mode = SessionMode::Reuse {
        files,
        session_end_ns,
    };
    // A resumed run carries the recorded shape forward (its plan-out path was
    // deliberately not restored); a `--fast-resume` run reuses only an
    // identical fingerprint, so either spelling is the same there.
    session.fingerprint = Some(if resumed {
        recorded_fingerprint
    } else {
        fingerprint
    });
    session.target = Some(target);
    Ok(session)
}

/// Remove the database and its sidecar, warning on any real failure.
fn discard_best_effort(path: &Path) {
    for candidate in [path.to_path_buf(), lock_sidecar_path(path)] {
        match std::fs::remove_file(&candidate) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(
                path = %candidate.display(),
                error = %e,
                "could not discard the fast-resume record"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Biz;
    use crate::repair::persistent::DispatchOverride;
    use crate::repair::scope::Limits;
    use crate::retry::BackoffPolicy;
    use crate::test_support::ctx_default;
    use girpr_dispatch::{DispatchInfo, ManifestDescriptor, ManifestKind};
    use girpr_fetch::hyp::{ChunkBuild, GameBranchPackage, GameConfig, GameIdRef, HypClient};
    use girpr_repair_policy::RepairMode;
    use std::collections::HashSet;
    use std::path::PathBuf;

    fn meta(dispatch: Option<DispatchInfo>) -> Meta {
        let descriptor = ManifestDescriptor {
            kind: ManifestKind::Res,
            url: "http://127.0.0.1:1/manifest".into(),
            expected_md5: "md5".into(),
            expected_size: 42,
            mirror_rel: "res/manifest".into(),
        };
        let dispatch = dispatch.map(|mut d| {
            d.manifest_digests = [descriptor.clone(), descriptor.clone(), descriptor.clone()];
            d
        });
        Meta {
            hyp: HypClient::new_with_bases(
                Biz::Hk4eGlobal,
                "http://127.0.0.1:1".into(),
                "http://127.0.0.1:1".into(),
                BackoffPolicy::none(),
            )
            .expect("a loopback client is built without I/O"),
            config: GameConfig {
                exe_file_name: "game.exe".into(),
                audio_pkg_scan_dir: "scan".into(),
                audio_pkg_res_dir: "res".into(),
                audio_pkg_cache_dir: "cache".into(),
                default_download_mode: "chunk".into(),
                res_category_dir: "categories".into(),
                blacklist_dir: "blacklist".into(),
                enable_resource_blacklist: true,
                game: Some(GameIdRef {
                    id: "id".into(),
                    biz: "hk4e_global".into(),
                }),
            },
            branch: GameBranchPackage {
                package_id: "pkg".into(),
                branch: "main".into(),
                password: "pw".into(),
                tag: "7.2.0".into(),
                diff_tags: vec!["7.1.0".into(), "7.0.0".into()],
            },
            latest: "7.2.0".into(),
            latest_build: ChunkBuild {
                build_id: "b1".into(),
                tag: "7.2.0".into(),
                manifests: Vec::new(),
            },
            local_build: None,
            local_version: None,
            ignore: HashSet::from(["x".into()]),
            blacklist: HashSet::from(["y".into()]),
            audio: HashSet::from(["en-us".into(), "zh-cn".into()]),
            dispatch,
        }
    }

    fn dispatch(version: &str) -> DispatchInfo {
        DispatchInfo {
            game_version: version.into(),
            channel_name: "not identity".into(),
            server_name: "not identity".into(),
            codename: "hk4e_global".into(),
            res_revision: 1,
            data_revision: 2,
            silence_revision: 3,
            audio_revision: 4,
            res_hash: "r".into(),
            data_hash: "d".into(),
            silence_hash: "s".into(),
            audio_hash: "a".into(),
            client_game_res_url: "http://url".into(),
            client_design_data_url: "http://url".into(),
            client_silence_data_url: "http://url".into(),
            client_audio_assets_url: "http://url".into(),
            manifest_digests: [
                ManifestDescriptor {
                    kind: ManifestKind::Res,
                    url: "http://url".into(),
                    expected_md5: "m1".into(),
                    expected_size: 1,
                    mirror_rel: "res/1".into(),
                },
                ManifestDescriptor {
                    kind: ManifestKind::Data,
                    url: "http://url".into(),
                    expected_md5: "m2".into(),
                    expected_size: 2,
                    mirror_rel: "data/2".into(),
                },
                ManifestDescriptor {
                    kind: ManifestKind::Silence,
                    url: "http://url".into(),
                    expected_md5: "m3".into(),
                    expected_size: 3,
                    mirror_rel: "silence/3".into(),
                },
            ],
        }
    }

    #[test]
    fn fingerprint_records_every_output_field_and_the_test_seam() {
        let mut ctx = ctx_default(PathBuf::from("game"));
        let plain = fingerprint_of(&ctx);
        assert_eq!(plain.biz, "hk4e_global");
        assert_eq!(plain.repair_mode, "auto");
        assert!(!plain.persistent_dispatch_override);
        assert!(!plain.plan_out_requested);

        ctx.biz = Biz::Hk4eCn;
        ctx.audio = HashSet::from(["ja-jp".into(), "en-us".into()]);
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
            ram_bytes: Some(7),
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
        assert_eq!(fp.max_ram_bytes, Some(7));
        assert_eq!(fp.repair_mode, "temp");
        assert!(fp.repair_mode_explicit);
        assert!(fp.with_persistent && fp.check_only && fp.purge_only && fp.dry_run);
        assert!(fp.print_plan && fp.scan && fp.purge_before && fp.purge_after && fp.fail_fast);
        assert!(fp.plan_out_requested);
        assert!(fp.persistent_dispatch_override);
    }

    #[test]
    fn fingerprint_ignores_environmental_fields() {
        let mut ctx = ctx_default(PathBuf::from("game"));
        let before = fingerprint_of(&ctx);
        ctx.game_dir = PathBuf::from("elsewhere");
        ctx.jobs = 16;
        ctx.chunk_window = 9;
        ctx.hyp_base_override = Some("http://elsewhere".into());
        ctx.sophon_base_override = Some("http://elsewhere".into());
        ctx.output = crate::report::OutputFormat::Json;
        ctx.backoff = BackoffPolicy::real();
        assert_eq!(fingerprint_of(&ctx), before);
    }

    #[test]
    fn target_identity_uses_api_values_and_compares_versions_by_minor() {
        let base = meta(None);
        let identity = target_identity_of(&base);
        assert_eq!(identity.biz, "hk4e_global");
        assert_eq!(identity.branch, "main");
        assert_eq!(identity.package_id, "pkg");
        assert_eq!(identity.latest_tag, "7.2.0");
        assert_eq!(identity.latest_build_id, "b1");
        assert_eq!(identity.diff_tags, vec!["7.0.0", "7.1.0"]);
        assert_eq!(identity.exe_file_name, "game.exe");
        assert_eq!(identity.audio, vec!["en-us", "zh-cn"]);
        assert_eq!(identity.ignore, vec!["x"]);
        assert_eq!(identity.blacklist, vec!["y"]);
        assert!(identity.dispatch.is_none());
        assert_eq!(
            identity.differences(&target_identity_of(&base)),
            Vec::<&str>::new()
        );

        let with_dispatch = meta(Some(dispatch("7.2.0")));
        let recorded = target_identity_of(&with_dispatch);
        let mut same_minor = meta(Some(dispatch("7.2_live")));
        same_minor.latest = "7.2.1".into(); // latest_tag is a real roll on its own
        let same_minor = target_identity_of(&same_minor);
        assert_eq!(same_minor.differences(&recorded), vec!["latest_tag"]);

        let mut rolled = meta(Some(dispatch("7.3.0")));
        rolled.config.exe_file_name = "other.exe".into();
        let rolled = target_identity_of(&rolled);
        assert_eq!(
            rolled.differences(&recorded),
            vec!["exe_file_name", "dispatch.game_version"]
        );
    }

    #[test]
    fn session_helpers_track_reuse_and_roll() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "helpers");
        let path = state_path(&scratch);
        std::fs::write(&path, b"fake").unwrap();
        let mut session = Session::new(path.clone());
        assert!(!session.should_store());
        assert!(session.verified().is_empty());

        session.mode = SessionMode::Reuse {
            files: vec![VerifiedFile {
                rel: "a.dat".into(),
                rec: VerifiedRec {
                    size: 1,
                    mtime_ns: 2,
                },
            }],
            session_end_ns: 3,
        };
        assert!(session.should_store());
        assert_eq!(session.verified().len(), 1);
        assert_eq!(session.verified()[0].rel, "a.dat");

        session.note_target_roll();
        assert!(!session.should_store());
        assert!(session.verified().is_empty());
        assert!(!path.exists());
    }
}
