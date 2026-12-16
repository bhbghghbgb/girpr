//! What a state row *is*: the version gates and the record shapes.
//!
//! The types here carry no encoding and no redb — [`super::wire`] turns them
//! into bytes and this module says what the bytes mean. The shapes are
//! deliberately *destructured*: a rejection has to be able to name the field
//! that differed, so a hash of the configuration is not enough.
//!
//! There are two scopes of identity. [`Fingerprint`] and [`TargetIdentity`]
//! gate the *whole* record: if one of their values rolls, every verified row
//! describes different bytes. [`ManifestIdentity`] gates only the rows proved
//! by one manifest/subsystem, so a rolled build id or dispatcher revision
//! invalidates that manifest's rows without discarding unrelated evidence.
//! [`VerifiedRow`] carries the subsystem label that makes that link possible.

use serde::{Deserialize, Serialize};

/// Layout version of the state database.
///
/// `2` adds the `manifests` table and changes `files` values to
/// [`VerifiedRow`] (the stat guard plus the subsystem that proved it), while
/// narrowing [`TargetIdentity`] to whole-record fields only. These are
/// `postcard` layouts written positionally and a changed table set, so a v1
/// record cannot be decoded under this layout: it is refused before any row
/// is read and discarded once. See
/// [`StateError::VersionMismatch`](crate::StateError::VersionMismatch).
pub const STATE_VERSION: u32 = 2;

/// Semantics version of the fingerprint.
///
/// Bumped when a fingerprint field is added, removed or given a different
/// meaning — an ordinary program update does not invalidate a record. The
/// mismatch is reported separately from [`STATE_VERSION`], because the two
/// call for different handling.
///
/// `2` adds [`Fingerprint::update_trusted`]: a trust bit changes which bytes
/// a run may skip unread, so a revision-`1` record describes different
/// verified bytes than a revision-`2` run with the opposite bit.
///
/// `3` removes `max_ram_bytes`: the RAM budgets change *how* a file is
/// repaired, never what the install becomes, so they are environmental like
/// `--jobs` and recording them was wrong. A removed field shifts the
/// positional `postcard` layout, so a revision-`2` record cannot be decoded
/// under it; the revision is checked in the meta rows before the fingerprint
/// is decoded, so the old record is discarded once with the documented
/// warning instead of being misread.
///
/// (Revision `1` was carried unchanged into the v2 layout: only the *record*
/// identity was split into whole-record and per-manifest scopes there, and
/// fingerprint semantics were unchanged.)
pub const CONFIG_REVISION: u32 = 3;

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

/// Which kind of manifest a per-manifest identity belongs to.
///
/// The declaration order is the wire order: `postcard` stores the variant
/// index as a varint, so reordering these would silently reinterpret stored
/// rows. The order is pinned by a literal-byte test in [`crate::wire`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManifestFamily {
    Chunk,
    Persistent,
    Patch,
}

impl ManifestFamily {
    /// The stable table-key prefix for this family.
    pub fn label(self) -> &'static str {
        match self {
            Self::Chunk => "chunk",
            Self::Persistent => "persistent",
            Self::Patch => "patch",
        }
    }

    /// The `manifests` table key: `"<family>:<subsystem>"`.
    ///
    /// The subsystem is the manifest's own name — a chunk audio code such as
    /// `en-us`, a persistent subsystem such as `Res`, or `patch` for the patch
    /// manifest — so one family can hold several independent identities.
    pub fn key(self, subsystem: &str) -> String {
        format!("{}:{}", self.label(), subsystem)
    }
}

/// The identity of one mirrored manifest, as fetched by the caller.
///
/// The per-manifest identity that gates rows from one manifest/subsystem.
///
/// `digest` is a compact, deterministic string composed of identity values
/// the caller has already fetched: a manifest checksum / build id / category
/// id, or a descriptor's `expected_md5` and `expected_size` together with its
/// revision and hash. It is deliberately *not* a full API response — only the
/// values whose roll means this manifest proved different bytes go into it,
/// in a caller-chosen stable order. This leaf treats it as an opaque string;
/// it never re-parses or re-fetches it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestIdentity {
    pub family: ManifestFamily,
    pub subsystem: String,
    pub digest: String,
}

impl ManifestIdentity {
    /// The `manifests` table key for this identity.
    pub fn key(&self) -> String {
        self.family.key(&self.subsystem)
    }
}

/// One verified file and the manifest/subsystem that proved it.
///
/// `subsystem` is the same label used in the `manifests` table key (for
/// example `en-us`, `Res` or `patch`). A later run can therefore invalidate
/// only the rows whose manifest identity rolled. The stat guard itself stays
/// [`VerifiedRec`]; this wrapper only adds its provenance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedRow {
    pub rec: VerifiedRec,
    pub subsystem: String,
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
/// window, RAM budgets, API base overrides, output path and logging — are
/// deliberately absent: changing them between sessions must never reject a
/// resume.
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
    /// `--update`: files whose whole-file `(md5, size)` is unchanged between
    /// the old and live manifests are trusted unread and skipped. Fingerprinted
    /// because the trust changes which bytes a run may skip — a corrupt-but-
    /// version-correct unchanged file passes silently under it.
    pub update_trusted: bool,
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
            update_trusted,
            persistent_dispatch_override,
        );
        out
    }
}

/// The whole-record API-derived identity of a persistent dispatch, under
/// `--with-persistent`.
///
/// URLs, channel names and server names are left out on purpose: they route a
/// request but do not describe the bytes already verified. `game_version` is
/// stored raw and compared for exact equality: any change to the string rolls
/// the target, including a spelling-only change such as `7.2.0` → `7.2_live`.
/// The four revisions, the four hashes and the manifest digests are *not*
/// here: they are per-manifest values, recorded in the `manifests` table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchIdentity {
    pub game_version: String,
    pub codename: String,
}

/// The compact API-derived identity of the target a session verified.
///
/// Only values whose roll invalidates *every* verified row are here. No full
/// API responses, no manifest file lists, no URL prefixes and no on-disk
/// `config.ini` version (that one changes *because* patching progresses).
/// The latest build id, the patch build fields and the dispatcher revisions /
/// hashes / manifest digests are recorded per manifest instead, so a roll in
/// one of them needs only that manifest's rows re-verified.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetIdentity {
    pub biz: String,
    pub branch: String,
    pub package_id: String,
    /// `GameBranchPackage.tag`: the live tag requested from the API.
    pub latest_tag: String,
    /// `ChunkBuild.tag`. The build *id* is a per-manifest value now.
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
    pub dispatch: Option<DispatchIdentity>,
}

impl TargetIdentity {
    /// Every field that differs, in declaration order. A missing dispatch on
    /// one side is a difference of `dispatch`; two present dispatches name
    /// their individual fields. `game_version` is compared as a raw string,
    /// so any change to the version spelling rolls the target.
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
        );
        match (self.dispatch.as_ref(), other.dispatch.as_ref()) {
            (Some(left), Some(right)) => {
                differing_prefixed!(left, right, out, "dispatch", game_version, codename,);
            }
            (None, None) => {}
            _ => out.push("dispatch"),
        }
        out
    }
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
            update_trusted: false,
            persistent_dispatch_override: false,
        }
    }

    fn dispatch() -> DispatchIdentity {
        DispatchIdentity {
            game_version: "7.2.0".into(),
            codename: "abc".into(),
        }
    }

    fn target() -> TargetIdentity {
        TargetIdentity {
            biz: "hk4e_cn".into(),
            branch: "main".into(),
            package_id: "p".into(),
            latest_tag: "7.2.0".into(),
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
            dispatch: Some(dispatch()),
        }
    }

    fn manifest(family: ManifestFamily, subsystem: &str, digest: &str) -> ManifestIdentity {
        ManifestIdentity {
            family,
            subsystem: subsystem.into(),
            digest: digest.into(),
        }
    }

    #[test]
    fn fingerprint_differences_name_every_changed_field() {
        assert!(fingerprint().differences(&fingerprint()).is_empty());
        let mut changed = fingerprint();
        changed.audio[1] = "ja-jp".into();
        changed.max_files = Some(11);
        changed.dry_run = true;
        changed.update_trusted = true;
        changed.persistent_dispatch_override = true;
        assert_eq!(
            changed.differences(&fingerprint()),
            vec![
                "audio",
                "max_files",
                "dry_run",
                "update_trusted",
                "persistent_dispatch_override"
            ]
        );
    }

    /// Revision `3` removed `max_ram_bytes`: the field set changed, and the
    /// positional layout means a revision-`2` record cannot be decoded under
    /// it, so an older record must not resume under this one.
    #[test]
    fn config_revision_is_three_after_the_ram_budget_removal() {
        assert_eq!(CONFIG_REVISION, 3);
    }

    #[test]
    fn target_differences_name_fields_and_compare_versions_exactly() {
        let base = target();
        assert!(base.differences(&target()).is_empty());

        let mut respelled = target();
        if let Some(d) = respelled.dispatch.as_mut() {
            d.game_version = "7.2_live".into();
        }
        assert_eq!(
            respelled.differences(&base),
            vec!["dispatch.game_version"],
            "any change to the version string rolls the target, even a spelling change"
        );

        let mut rolled = target();
        if let Some(d) = rolled.dispatch.as_mut() {
            d.game_version = "7.3.0".into();
            d.codename = "new".into();
        }
        rolled.latest_build_tag = "7.3.0".into();
        assert_eq!(
            rolled.differences(&base),
            vec![
                "latest_build_tag",
                "dispatch.game_version",
                "dispatch.codename"
            ]
        );

        let mut absent = target();
        absent.dispatch = None;
        assert_eq!(absent.differences(&base), vec!["dispatch"]);
    }

    #[test]
    fn deprecated_list_hash_still_rolls_the_whole_record() {
        let mut changed = target();
        changed.deprecated_list_hash = "new-hash".into();
        assert_eq!(changed.differences(&target()), vec!["deprecated_list_hash"]);
    }

    #[test]
    fn manifest_identities_match_only_when_every_part_matches() {
        let base = manifest(ManifestFamily::Chunk, "en-us", "build=7;md5=abc;size=42");
        assert_eq!(
            base,
            manifest(ManifestFamily::Chunk, "en-us", "build=7;md5=abc;size=42")
        );

        let different_digest = manifest(ManifestFamily::Chunk, "en-us", "build=8;md5=abc;size=42");
        assert_ne!(
            base, different_digest,
            "a rolled digest is a different identity"
        );

        let different_subsystem =
            manifest(ManifestFamily::Chunk, "zh-cn", "build=7;md5=abc;size=42");
        assert_ne!(base, different_subsystem);

        let different_family = manifest(ManifestFamily::Patch, "en-us", "build=7;md5=abc;size=42");
        assert_ne!(base, different_family);
    }

    #[test]
    fn manifest_family_labels_form_the_table_key() {
        assert_eq!(ManifestFamily::Chunk.key("en-us"), "chunk:en-us");
        assert_eq!(ManifestFamily::Persistent.key("Res"), "persistent:Res");
        assert_eq!(ManifestFamily::Patch.key("patch"), "patch:patch");
        assert_eq!(
            manifest(ManifestFamily::Chunk, "en-us", "d").key(),
            "chunk:en-us"
        );
    }
}
