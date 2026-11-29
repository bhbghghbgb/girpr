//! What a state row *is*: the version gates and the three record shapes.
//!
//! The types here carry no encoding and no redb — [`super::wire`] turns them
//! into bytes and this module says what the bytes mean. The shapes are
//! deliberately *destructured*: a rejection has to be able to name the field
//! that differed, so a hash of the configuration is not enough.

use serde::{Deserialize, Serialize};

/// Layout version of the state database.
///
/// Bumped when a row's `postcard` layout changes (fields are written
/// positionally, without names) or when a table's key/value shape changes.
/// An unknown value is refused before any row is decoded; see
/// [`StateError::VersionMismatch`](crate::StateError::VersionMismatch).
pub const STATE_VERSION: u32 = 1;

/// Semantics version of the fingerprint.
///
/// Bumped when a fingerprint field is added, removed or given a different
/// meaning — an ordinary program update does not invalidate a record. The
/// mismatch is reported separately from [`STATE_VERSION`], because the two
/// call for different handling.
pub const CONFIG_REVISION: u32 = 1;

/// One verified file: the whole stat guard, and nothing else.
///
/// Both fields come from the same source girsync's stat cache uses: exact
/// nanoseconds with no rounding. No digest is stored — a resume trusts a row
/// only while size and mtime still match, and re-hashes the file otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedRec {
    pub size: u64,
    pub mtime_ns: i64,
}

/// Append every field name whose two values differ.
///
/// One macro for both record types keeps the naming rule identical: the
/// strings are field spellings, so a rejection can say exactly which field to
/// fix. `postcard` never sees these names.
macro_rules! differing {
    ($left:expr, $right:expr, $out:expr, $($field:ident),+ $(,)?) => {
        $(
            if $left.$field != $right.$field {
                $out.push(stringify!($field));
            }
        )+
    };
}

/// The same rule for a nested record, where an unprefixed name would not say
/// which side of the identity differed.
macro_rules! differing_prefixed {
    ($left:expr, $right:expr, $out:expr, $prefix:literal, $($field:ident),+ $(,)?) => {
        $(
            if $left.$field != $right.$field {
                $out.push(concat!($prefix, ".", stringify!($field)));
            }
        )+
    };
}

/// The output-affecting configuration of a patching session.
///
/// Only flags that can change the plan, the bytes, the version claim or the
/// exit code are here. Environmental inputs — install path, jobs, chunk
/// window, API base overrides, output path and logging — are deliberately
/// absent: changing them between sessions must never reject a resume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub biz: String,
    /// Sorted canonical audio codes.
    pub audio: Vec<String>,
    pub audio_explicit: bool,
    /// Compiled canonical path scope.
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub max_files: Option<u64>,
    pub max_delete_bytes: Option<u64>,
    pub max_download_bytes: Option<u64>,
    pub max_write_bytes: Option<u64>,
    pub max_verified_download_bytes: Option<u64>,
    pub max_verified_write_bytes: Option<u64>,
    pub max_ram_bytes: Option<u64>,
    pub repair_mode: String,
    pub repair_mode_explicit: bool,
    pub with_persistent: bool,
    pub check_only: bool,
    pub purge_only: bool,
    pub dry_run: bool,
    pub print_plan: bool,
    pub scan: bool,
    pub purge_before: bool,
    pub purge_after: bool,
    pub fail_fast: bool,
    pub plan_out_requested: bool,
    /// Hidden test seam: a production run never sets it, so a fixture cannot
    /// silently reuse a production record.
    pub persistent_dispatch_override: bool,
}

impl Fingerprint {
    /// Every field that differs, in declaration order.
    pub fn differences(&self, other: &Self) -> Vec<&'static str> {
        let mut out = Vec::new();
        differing!(
            self,
            other,
            out,
            biz,
            audio,
            audio_explicit,
            include,
            exclude,
            max_files,
            max_delete_bytes,
            max_download_bytes,
            max_write_bytes,
            max_verified_download_bytes,
            max_verified_write_bytes,
            max_ram_bytes,
            repair_mode,
            repair_mode_explicit,
            with_persistent,
            check_only,
            purge_only,
            dry_run,
            print_plan,
            scan,
            purge_before,
            purge_after,
            fail_fast,
            plan_out_requested,
            persistent_dispatch_override,
        );
        out
    }
}

/// The identity of one mirrored manifest: only the bytes gate and the name
/// that locates it. The descriptor's URL and kind are operational, not
/// identity — a mirror move does not change what was verified.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestDigestIdentity {
    pub expected_md5: String,
    pub expected_size: u64,
    pub mirror_rel: String,
}

/// The API-derived identity of a persistent dispatch, under `--with-persistent`.
///
/// URLs, channel names and server names are left out on purpose: they route a
/// request but do not describe the bytes already verified. `game_version` is
/// stored raw and compared by minor version, the way the dispatcher already
/// compares a query's version to its response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchIdentity {
    pub game_version: String,
    pub codename: String,
    pub res_revision: String,
    pub data_revision: String,
    pub silence_revision: String,
    pub audio_revision: String,
    pub res_hash: String,
    pub data_hash: String,
    pub silence_hash: String,
    pub audio_hash: String,
    pub manifest_digests: Vec<ManifestDigestIdentity>,
}

/// The compact API-derived identity of the target a session verified.
///
/// No full API responses, no manifest file lists, no URL prefixes and no
/// on-disk `config.ini` version (that one changes *because* patching
/// progresses). Every field is a value that, if it rolls, means the recorded
/// verdicts describe different bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetIdentity {
    pub biz: String,
    pub branch: String,
    pub package_id: String,
    /// `GameBranchPackage.tag`: the live tag requested from the API.
    pub latest_tag: String,
    /// `ChunkBuild.build_id`.
    pub latest_build_id: String,
    /// `ChunkBuild.tag`.
    pub latest_build_tag: String,
    pub diff_tags: Vec<String>,
    pub exe_file_name: String,
    pub default_download_mode: String,
    /// Cleaned audio directories from `GameConfig`.
    pub audio_scan_dir: String,
    pub audio_res_dir: String,
    pub audio_cache_dir: String,
    /// Effective audio set after parsing the selection.
    pub audio: Vec<String>,
    pub ignore: Vec<String>,
    pub blacklist: Vec<String>,
    /// Content hash of the deprecated-name list; that response has no version.
    pub deprecated_list_hash: String,
    pub patch_build_id: Option<String>,
    pub patch_id: Option<String>,
    pub patch_tag: Option<String>,
    pub dispatch: Option<DispatchIdentity>,
}

impl TargetIdentity {
    /// Every field that differs, in declaration order. A missing dispatch on
    /// one side is a difference of `dispatch`; two present dispatches name
    /// their individual fields. `game_version` is compared by minor version,
    /// matching `dispatch::check_minor_version`.
    pub fn differences(&self, other: &Self) -> Vec<&'static str> {
        let mut out = Vec::new();
        differing!(
            self,
            other,
            out,
            biz,
            branch,
            package_id,
            latest_tag,
            latest_build_id,
            latest_build_tag,
            diff_tags,
            exe_file_name,
            default_download_mode,
            audio_scan_dir,
            audio_res_dir,
            audio_cache_dir,
            audio,
            ignore,
            blacklist,
            deprecated_list_hash,
            patch_build_id,
            patch_id,
            patch_tag,
        );
        match (self.dispatch.as_ref(), other.dispatch.as_ref()) {
            (Some(left), Some(right)) => {
                // The server spells the same version `7.2_live` where the query
                // said `7.2.0`; only the numeric `<major>.<minor>` part is an
                // identity. An unparseable version cannot be compared and is
                // therefore a difference.
                if minor_version(&left.game_version) != minor_version(&right.game_version) {
                    out.push("dispatch.game_version");
                }
                differing_prefixed!(
                    left,
                    right,
                    out,
                    "dispatch",
                    codename,
                    res_revision,
                    data_revision,
                    silence_revision,
                    audio_revision,
                    res_hash,
                    data_hash,
                    silence_hash,
                    audio_hash,
                    manifest_digests,
                );
            }
            (None, None) => {}
            _ => out.push("dispatch"),
        }
        out
    }
}

/// Split off the numeric `<major>.<minor>` part of a version string.
///
/// A mirror of `app/dispatch/src/dispatch.rs::minor_version` kept local so this
/// leaf does not depend on a product crate. The leading digits of the second
/// field are the minor number, so `7.2_live` and `7.2.0` agree.
fn minor_version(version: &str) -> Option<(u64, u64)> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor_field = parts.next()?;
    let leading: String = minor_field
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let minor = leading.parse::<u64>().ok()?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fingerprint() -> Fingerprint {
        Fingerprint {
            biz: "hk4e_cn".into(),
            audio: vec!["zh-cn".into(), "en-us".into()],
            audio_explicit: true,
            include: vec!["**/*.pkg".into()],
            exclude: vec!["**/tmp/**".into()],
            max_files: Some(10),
            max_delete_bytes: Some(20),
            max_download_bytes: None,
            max_write_bytes: None,
            max_verified_download_bytes: Some(30),
            max_verified_write_bytes: Some(40),
            max_ram_bytes: Some(50),
            repair_mode: "inplace".into(),
            repair_mode_explicit: false,
            with_persistent: true,
            check_only: false,
            purge_only: false,
            dry_run: false,
            print_plan: false,
            scan: true,
            purge_before: false,
            purge_after: true,
            fail_fast: false,
            plan_out_requested: true,
            persistent_dispatch_override: false,
        }
    }

    fn dispatch() -> DispatchIdentity {
        DispatchIdentity {
            game_version: "7.2.0".into(),
            codename: "abc".into(),
            res_revision: "1".into(),
            data_revision: "2".into(),
            silence_revision: "3".into(),
            audio_revision: "4".into(),
            res_hash: "r".into(),
            data_hash: "d".into(),
            silence_hash: "s".into(),
            audio_hash: "a".into(),
            manifest_digests: vec![ManifestDigestIdentity {
                expected_md5: "md5".into(),
                expected_size: 42,
                mirror_rel: "res/abc".into(),
            }],
        }
    }

    fn target() -> TargetIdentity {
        TargetIdentity {
            biz: "hk4e_cn".into(),
            branch: "main".into(),
            package_id: "p".into(),
            latest_tag: "7.2.0".into(),
            latest_build_id: "b1".into(),
            latest_build_tag: "7.2.0".into(),
            diff_tags: vec!["7.1.0".into()],
            exe_file_name: "game.exe".into(),
            default_download_mode: "chunk".into(),
            audio_scan_dir: "sc".into(),
            audio_res_dir: "re".into(),
            audio_cache_dir: "ca".into(),
            audio: vec!["zh-cn".into()],
            ignore: vec!["x".into()],
            blacklist: vec!["y".into()],
            deprecated_list_hash: "hash".into(),
            patch_build_id: None,
            patch_id: Some("patch".into()),
            patch_tag: Some("7.2.1".into()),
            dispatch: Some(dispatch()),
        }
    }

    #[test]
    fn fingerprint_differences_name_every_changed_field() {
        assert!(fingerprint().differences(&fingerprint()).is_empty());
        let mut changed = fingerprint();
        changed.audio[1] = "ja-jp".into();
        changed.max_files = Some(11);
        changed.dry_run = true;
        changed.persistent_dispatch_override = true;
        assert_eq!(
            changed.differences(&fingerprint()),
            vec![
                "audio",
                "max_files",
                "dry_run",
                "persistent_dispatch_override"
            ]
        );
    }

    #[test]
    fn target_differences_name_fields_and_compare_versions_by_minor() {
        let base = target();
        assert!(base.differences(&target()).is_empty());

        let mut same_minor = target();
        if let Some(d) = same_minor.dispatch.as_mut() {
            d.game_version = "7.2_live".into();
        }
        assert!(
            same_minor.differences(&base).is_empty(),
            "raw version spellings that share a minor version do not roll the target"
        );

        let mut rolled = target();
        if let Some(d) = rolled.dispatch.as_mut() {
            d.game_version = "7.3.0".into();
            d.res_hash = "new".into();
        }
        rolled.latest_build_id = "b2".into();
        assert_eq!(
            rolled.differences(&base),
            vec![
                "latest_build_id",
                "dispatch.game_version",
                "dispatch.res_hash"
            ]
        );

        let mut absent = target();
        absent.dispatch = None;
        assert_eq!(absent.differences(&base), vec!["dispatch"]);
    }
}
