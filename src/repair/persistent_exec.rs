//! The execute half of `--with-persistent`: prerequisites and full-file bytes.
//!
//! Everything here is inert unless the caller gated it on the master flag and
//! ruled out `--purge-only`. Read-only modes never reach a write: they list the
//! planned assets and return. The plan (`persistent::PersistentState`) is the
//! sole source of rels, URLs and digests — the exe stem comes from
//! `meta.config.exe_file_name`, never a hardcoded string.
//!
//! This module deliberately publishes no marker and no mirror: that is the
//! post phase's job. A failed hotfix counts as a failed file so the
//! run exits 3 and skips the post phase, which is the all-or-nothing gate.

use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::Ordering;

use anyhow::{Context, anyhow};
use girpr_fetch::persistent::{
    BeforePublishHook, DownloadOutcome, DownloadRequest, PublishRefundHook, WriteCeilingStopped,
    download_hotfix, hotfix_is_intact,
};
use girpr_persistent_plan::{PersistentAsset, PersistentRow, data_dir_name};
use girpr_util_path::atomic::{publish_if_differs, write_atomic_with};
use girpr_util_path::readonly::{ReadOnlyOutcome, clear_readonly};
use reqwest::Client;
use walkdir::WalkDir;

use super::file::{WriteCharge, WriteChargeRefusal, settle_download_reservation};
use super::note_failed;
use super::persistent::PersistentState;
use crate::config::{RunCtx, RunFailure};
use crate::report::{Outcome, StoppedBy, Summary};
use crate::util;

/// What happened to one planned asset. A stop is its own outcome: no file
/// failure is added, because `stopped=` is the run's reason (exit 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AssetOutcome {
    Repaired,
    Skipped,
    Failed,
    Stopped,
}

/// One asset: skip when intact, reserve download bytes, then download, gate
/// and charge write bytes **before** the publish. A charge the publish then
/// refuses is given back by the charge hook itself, and a committed charge
/// whose publish fails before any byte lands is given back by the paired
/// refund hook; the download reservation settles against the bytes that
/// actually crossed the wire, whatever the outcome.
///
/// A ceiling stop does **not** add a file failure: `stopped=` is the run's
/// reason (exit 5), exactly as it is for a base file that hit a live ceiling.
/// The shared summary is held by `Arc` because the pre-publish charge callback
/// must own its meters: with `--jobs N`, N files can be in flight at once, and
/// the write ceiling has to bound all of them at the moment bytes land.
pub(super) async fn download_one(
    backoff: &crate::retry::BackoffPolicy,
    http: &Client,
    game_dir: &Path,
    asset: &PersistentAsset,
    summary: &Arc<Summary>,
) -> AssetOutcome {
    if summary.stopped_by() != StoppedBy::None || summary.aborted() {
        return AssetOutcome::Stopped;
    }

    let row = row_of(asset);
    let target = match target_of_checked(game_dir, asset) {
        Ok(target) => target,
        Err(e) => {
            tracing::error!(path = %asset.rel, error = %format!("{e:#}"), "persistent path refused");
            summary.tick_outcome(Outcome::Failed);
            return AssetOutcome::Failed;
        }
    };

    // An intact target is a pure no-op: no reservation, no request, no write.
    if hotfix_is_intact(&row, &target) {
        tracing::debug!(path = %asset.rel, "persistent file is already intact");
        summary.tick_outcome(Outcome::Skipped);
        return AssetOutcome::Skipped;
    }
    tracing::info!(
        path = %asset.rel,
        bytes = asset.size,
        "repairing persistent file"
    );

    // Charge before the request so a live ceiling stops the run exactly, with
    // N assets in flight, instead of overshooting by N-1 bodies.
    if !summary.reserve_download_bytes(asset.size) {
        summary.stop(StoppedBy::Download);
        tracing::error!(path = %asset.rel, "--max-download-bytes stopped persistent repair");
        return AssetOutcome::Stopped;
    }

    // Charge the write meters inside the downloader, before it publishes.
    // Charging after `download_hotfix` returns would let `--jobs N` land N
    // files before the first reservation — `--max-write-bytes 0` still wrote
    // one. Both meters are charged here, with separate checks, so a refused
    // live reservation no longer skips the settled one. The paired refund
    // hook gives a committed charge back when the publish strands it.
    let (charge_writes, refund_writes) = write_charge_hooks(summary, &asset.rel);
    let mut request = DownloadRequest::new(
        http,
        backoff,
        &asset.primary_url,
        &asset.alternate_url,
        &row,
        &target,
    );
    request.before_publish = Some(charge_writes);
    request.publish_refund = Some(refund_writes);
    // The wire bytes this attempt spent, across every retry and URL switch.
    // The reservation above is settled against this on every outcome: a
    // failure before any body arrives refunds it whole, a partial body
    // keeps only what crossed, and a gated body keeps its size — the same
    // settle-by-consumed rule the base chunk path follows.
    let mut consumed = 0u64;
    request.consumed = Some(&mut consumed);
    match download_hotfix(request).await {
        Ok(outcome) => {
            settle_download_reservation(summary, asset.size, consumed, "a persistent body");
            let bytes = outcome.bytes();
            if outcome.wrote() {
                if !summary.settle_download_bytes(bytes) {
                    summary.stop(StoppedBy::VerifiedDownload);
                }
                summary.tick_outcome(Outcome::Repaired);
                if let DownloadOutcome::TempFallback { path, .. } = outcome {
                    tracing::warn!(
                        path = %path.display(),
                        "read-only target kept the verified bytes at its temp sibling"
                    );
                }
                AssetOutcome::Repaired
            } else {
                // A concurrent task may have published the same rel first.
                // This call spent no wire bytes, so the settle above already
                // refunded the whole reservation.
                summary.tick_outcome(Outcome::Skipped);
                AssetOutcome::Skipped
            }
        }
        Err(e) if e.downcast_ref::<WriteCeilingStopped>().is_some() => {
            // The charge callback already tripped the matching hard-stop
            // marker. No bytes were published, so this is not a failed file.
            // The body did cross the wire, so its reservation settles by
            // consumed like every other outcome.
            settle_download_reservation(summary, asset.size, consumed, "a persistent body");
            AssetOutcome::Stopped
        }
        Err(e) => {
            settle_download_reservation(summary, asset.size, consumed, "a persistent body");
            tracing::error!(
                path = %asset.rel,
                error = %format!("{e:#}"),
                "persistent file failed its download or digest gate"
            );
            note_failed(summary, || {});
            AssetOutcome::Failed
        }
    }
}

/// The write-meter hooks for one hotfix publish, built as a pair so a
/// committed charge always has its give-back beside it, both on the one
/// write-charge guard: the charge hook commits both write figures before
/// the bytes land, and the refund hook takes both back off when the
/// publish route fails before landing any.
///
/// The guard's charge keeps the refusal shape the refund hook does not
/// cover: a live-ceiling refusal commits nothing, and a verified-ceiling
/// refusal gives its own committed charges back before the hook returns
/// `false` — the settle is what measured the crossing, but no byte
/// lands, so neither figure may keep it. The stop marker still trips
/// either way, and each refusal is named here, at the publish boundary.
fn write_charge_hooks(summary: &Arc<Summary>, rel: &str) -> (BeforePublishHook, PublishRefundHook) {
    let rel = rel.to_owned();
    let shared = Arc::clone(summary);
    let charge: BeforePublishHook =
        Arc::new(
            move |bytes: u64| match WriteCharge::new(Arc::clone(&shared)).charge(bytes) {
                Ok(()) => true,
                Err(WriteChargeRefusal::Live) => {
                    tracing::error!(path = %rel, "--max-write-bytes stopped persistent repair");
                    false
                }
                Err(WriteChargeRefusal::Verified) => {
                    tracing::error!(
                        path = %rel,
                        "--max-verified-write-bytes stopped persistent repair"
                    );
                    false
                }
            },
        );
    let shared = Arc::clone(summary);
    let refund: PublishRefundHook = Arc::new(move |bytes: u64| {
        WriteCharge::new(Arc::clone(&shared)).refund(bytes);
    });
    (charge, refund)
}

fn row_of(asset: &PersistentAsset) -> PersistentRow {
    PersistentRow {
        // `remote_name` is not part of the gate; the rel is the stable label.
        remote_name: asset.rel.clone(),
        md5: asset.md5.clone(),
        hash: asset.hash,
        file_size: asset.size,
    }
}

fn target_of_checked(game_dir: &Path, asset: &PersistentAsset) -> anyhow::Result<PathBuf> {
    util::contained_join(game_dir, &asset.rel)
        .with_context(|| format!("resolve persistent rel {}", asset.rel))
}

// ---------------------------------------------------------------------------
// Cheap prerequisites
// ---------------------------------------------------------------------------

/// Create both base trees, drop stale/duplicate state and restore the
/// launcher's `ctable_streaming.dat` when the source is present and differs.
///
/// Every path is resolved through the run's cached root when it has one
/// (`None` keeps the per-call `contained_join`), so a crafted exe stem or a
/// symlink inside the install cannot turn a prerequisite into an escape.
pub(super) fn prerequisites(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    exe_file_name: &str,
) -> Result<(), RunFailure> {
    let (persistent_tree, streaming_tree) = tree_rels(exe_file_name)
        .map_err(|e| RunFailure::write(anyhow!("persistent exe name: {e}")))?;
    let persistent_dir = join(game_dir, root, &persistent_tree).map_err(RunFailure::write)?;
    let streaming_dir = join(game_dir, root, &streaming_tree).map_err(RunFailure::write)?;

    std::fs::create_dir_all(&persistent_dir)
        .with_context(|| format!("create {}", persistent_dir.display()))
        .map_err(RunFailure::write)?;
    std::fs::create_dir_all(&streaming_dir)
        .with_context(|| format!("create {}", streaming_dir.display()))
        .map_err(RunFailure::write)?;

    // A stale `Persistent/ctable.dat` is a launcher artifact, not a game file.
    let stale = join(game_dir, root, &format!("{persistent_tree}/ctable.dat"))
        .map_err(RunFailure::write)?;
    if stale.exists() {
        clear_readonly_before_delete(&stale);
        std::fs::remove_file(&stale)
            .with_context(|| format!("delete {}", stale.display()))
            .map_err(RunFailure::write)?;
    }
    // `DXSETUP/` produces false-positive integrity errors. It is a directory
    // on a real install; tolerate a file at that name as well.
    let dxsetup = join(game_dir, root, "DXSETUP").map_err(RunFailure::write)?;
    if dxsetup.is_dir() {
        std::fs::remove_dir_all(&dxsetup)
            .with_context(|| format!("delete {}", dxsetup.display()))
            .map_err(RunFailure::write)?;
    } else if dxsetup.exists() {
        clear_readonly_before_delete(&dxsetup);
        std::fs::remove_file(&dxsetup)
            .with_context(|| format!("delete {}", dxsetup.display()))
            .map_err(RunFailure::write)?;
    }

    // `ctable_streaming.dat` is a verified Sophon base file. A missing source
    // (torrent/Sophon-only installs) is a no-op, and an equal target is never
    // rewritten with a stale source.
    let source =
        join(game_dir, root, &format!("{streaming_tree}/ctable.dat")).map_err(RunFailure::write)?;
    let target = join(
        game_dir,
        root,
        &format!("{streaming_tree}/ctable_streaming.dat"),
    )
    .map_err(RunFailure::write)?;
    if source.is_file() {
        // Prove the source readable first, with the read error this block
        // has always raised. The comparison and the copy then stream both
        // sides in pieces: a legitimate `ctable.dat` is tens of megabytes,
        // and a replaced one need not be, so neither side is ever held
        // whole in memory here.
        drop(
            std::fs::File::open(&source)
                .with_context(|| format!("read {}", source.display()))
                .map_err(RunFailure::write)?,
        );
        // The compare-then-publish order is the shared helper's; this site's
        // equality classification and copy label stay here. The
        // classification is unchanged: the source was just proved readable,
        // so absence here is the target's — a missing target differs, as it
        // always has — and any other read failure is fatal with the target's
        // read error. The parent creation runs before the publish closure
        // now, so its closure carries the same two contexts the publisher's
        // own parent step used to raise under the copy label.
        publish_if_differs(
            &target,
            || match util::files_equal(&source, &target) {
                Ok(equal) => Ok(equal),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(anyhow!("read {}: {e}", target.display())),
            },
            |parent| {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("create dir {}", parent.display()))
                    .with_context(|| format!("copy ctable.dat to {}", target.display()))
            },
            || {
                write_atomic_with(&target, false, |writer| {
                    let mut file = std::fs::File::open(&source)
                        .with_context(|| format!("read {}", source.display()))?;
                    util::copy_stream(&mut file, writer)?;
                    Ok(())
                })
                .with_context(|| format!("copy ctable.dat to {}", target.display()))
            },
        )
        .map_err(RunFailure::write)?;
    }

    // The stranded-AV relocation is deliberately NOT here: the execute half
    // runs it before `--purge-before`, so a file that is about to be moved is
    // not first deleted as an orphan by a purge planned in the plan half.
    Ok(())
}

/// The two exe-stem-derived tree rels, computed once for both the early move
/// and the later prerequisites so the two cannot disagree about where
/// `Persistent/` and `StreamingAssets/` live.
fn tree_rels(exe_file_name: &str) -> anyhow::Result<(String, String)> {
    let data = data_dir_name(exe_file_name)?;
    Ok((
        format!("{data}/Persistent"),
        format!("{data}/StreamingAssets"),
    ))
}

/// Relocate stranded non-patch AV files, as a standalone execute step.
///
/// This is the same Collapse `TryMovePersistentToStreamingAssets` move that used to be the last
/// step of `prerequisites`. It is split out so `execute_phase` can run it
/// **before** `--purge-before`: a stranded `Persistent/` AV file is in no
/// manifest, so a purge planned up front names it as an orphan and would delete
/// it before this step could move it. Moving first lands it at its
/// `StreamingAssets/` counterpart — which the plan already expects when that
/// destination is in a manifest — so the purge keeps it and the unit executor
/// treats it as an ordinary base-file candidate. Best-effort: an unreadable or
/// out-of-scope entry is logged by `move_non_patch_av` and the run carries on.
pub(crate) fn relocate_stranded_av(
    ctx: &RunCtx,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    exe_file_name: &str,
    state: &PersistentState,
) -> Result<(), RunFailure> {
    let (persistent_tree, streaming_tree) = tree_rels(exe_file_name)
        .map_err(|e| RunFailure::write(anyhow!("persistent exe name: {e}")))?;
    move_non_patch_av(
        ctx,
        game_dir,
        root,
        &persistent_tree,
        &streaming_tree,
        state,
    );
    Ok(())
}

/// Collapse `TryMovePersistentToStreamingAssets` / `TryMoveNonPatchFilesFromPersistent`
/// (`rg -n 'TryMoveNonPatchFilesFromPersistent' reference-projects/Collapse/CollapseLauncher/Classes/RepairManagement/Genshin/Check.cs`):
/// a hotfix that ended leaves `.pck`/`.usm`/`.cuepoint` copies stranded under `Persistent/`.
/// Files the plan still
/// expects there are genuine hotfixes and stay; the rest move back to their
/// `StreamingAssets/` counterpart.
///
/// `plan.expected_rels` is the **unfiltered** expected set, so a hotfix hidden
/// by an active scope is still protected. The protection compares folded
/// rels, like the plan's own dedup: a hotfix whose on-disk spelling differs
/// only in case from the expected rel is still a hotfix, never a stranded
/// copy to move over its `StreamingAssets/` counterpart. A hidden source or
/// destination is left alone rather than silently rewritten, and a name that
/// is not valid UTF-8 is left in place with a warning: no destination can be
/// named byte-exactly for it, so its source is never removed for a lossy
/// copy.
fn move_non_patch_av(
    ctx: &RunCtx,
    game_dir: &Path,
    path_root: Option<&util::PathRoot>,
    persistent_tree: &str,
    streaming_tree: &str,
    state: &PersistentState,
) {
    let walk_root = match join(game_dir, path_root, persistent_tree) {
        Ok(walk_root) => walk_root,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "cannot walk the persistent tree");
            return;
        }
    };
    // Folded once for the whole walk: protection is a folded-key comparison,
    // so the on-disk spelling's case never decides it.
    let expected_folded: std::collections::HashSet<String> = state
        .plan
        .expected_rels
        .iter()
        .map(|r| girpr_persistent_plan::placement::rel_key(r))
        .collect();
    for entry in WalkDir::new(&walk_root).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let is_av = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("pck")
                    || ext.eq_ignore_ascii_case("usm")
                    || ext.eq_ignore_ascii_case("cuepoint")
            });
        if !is_av {
            continue;
        }
        // A name that is not valid UTF-8 has no byte-exact destination
        // spelling: refuse the move and leave the file untouched rather than
        // copying it onto a lossy replacement-character name and removing
        // the byte-exact source.
        if path
            .strip_prefix(game_dir)
            .is_ok_and(|rel_path| rel_path.to_str().is_none())
        {
            tracing::warn!(
                path = %path.display(),
                "leaving a non-patch persistent AV file in place: its name is not valid UTF-8"
            );
            continue;
        }
        let Ok(rel) = rel_from(game_dir, path) else {
            continue;
        };
        if !ctx.path_scope.is_visible(&rel) {
            continue;
        }
        if expected_folded.contains(&girpr_persistent_plan::placement::rel_key(&rel)) {
            continue;
        }
        let Some(rest) = rel.strip_prefix(&format!("{persistent_tree}/")) else {
            continue;
        };
        let dest_rel = format!("{streaming_tree}/{rest}");
        if !ctx.path_scope.is_visible(&dest_rel) {
            continue;
        }
        let Ok(dest) = join(game_dir, path_root, &dest_rel) else {
            continue;
        };
        match move_file(path, &dest) {
            Ok(true) => tracing::info!(
                from = %rel,
                to = %dest_rel,
                "moved a non-patch persistent AV file back to StreamingAssets"
            ),
            Ok(false) => {}
            Err(e) => tracing::warn!(
                from = %rel,
                to = %dest_rel,
                error = %format!("{e:#}"),
                "could not move a non-patch persistent AV file"
            ),
        }
    }
}

/// Move `source` to `dest`, replacing a differing destination atomically.
/// `Ok(false)` means the two already carried the same bytes and only the
/// stranded source was removed.
///
/// Both sides stream in pieces: a stranded AV file is a game audio/video
/// payload that need not fit in memory, so the equality check compares
/// readers and the copy streams through the atomic publisher instead of
/// either side being held whole. The source is proved readable first, so
/// its read error still propagates with nothing moved; any failure to read
/// the destination as equal — missing, unreadable or simply different —
/// takes the copy path, exactly as a destination read error did when both
/// sides were buffered.
fn move_file(source: &Path, dest: &Path) -> anyhow::Result<bool> {
    drop(std::fs::File::open(source).with_context(|| format!("read {}", source.display()))?);
    // The compare-then-publish order is the shared helper's; any failure to
    // read the destination as equal takes the copy path, and the copy's
    // label stays here. The helper's did-publish answer is this move's: a
    // copy happened exactly when it published.
    let published = publish_if_differs(
        dest,
        || Ok(util::files_equal(source, dest).unwrap_or(false)),
        |parent| {
            std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))
        },
        || {
            write_atomic_with(dest, false, |writer| {
                let mut file = std::fs::File::open(source)
                    .with_context(|| format!("read {}", source.display()))?;
                util::copy_stream(&mut file, writer)?;
                Ok(())
            })
            .with_context(|| format!("write {}", dest.display()))
        },
    )?;
    std::fs::remove_file(source).with_context(|| format!("remove {}", source.display()))?;
    Ok(published)
}

/// Clear the read-only bit on this one prerequisite before deleting it.
/// Tree-wide stripping is never done; only the file about to be removed is
/// touched (the same per-path discipline, applied to the stale launcher state).
/// A failed clear is warned about rather than propagated: the delete below is
/// still attempted, and the caller decides how a failed prerequisite counts.
fn clear_readonly_before_delete(path: &Path) {
    if let ReadOnlyOutcome::SetFailed(e) = clear_readonly(path) {
        tracing::warn!(
            path = %path.display(),
            error = %e,
            "could not clear read-only before deleting a stale persistent prerequisite"
        );
    }
}

fn join(game_dir: &Path, root: Option<&util::PathRoot>, rel: &str) -> anyhow::Result<PathBuf> {
    // Both forms run the full lexical check and the filesystem containment
    // check; the root only caches the base and parent resolutions, with a
    // cached parent re-checked against the live tree on every hit. That
    // keeps a directory created or swapped for a link between two joins
    // here from being vouched for by an earlier resolution.
    let joined = match root {
        Some(root) => root.join(rel),
        None => util::contained_join(game_dir, rel),
    };
    joined.with_context(|| format!("resolve {rel}"))
}

/// The cleaned `/` rel of an on-disk path, or an error when the path is not
/// under `game_dir` or its name is not valid UTF-8. Strict on purpose: the
/// caller rebuilds a destination from this rel and removes the source, so a
/// lossy spelling would rename the file onto different bytes.
fn rel_from(game_dir: &Path, path: &Path) -> anyhow::Result<String> {
    let rel = path.strip_prefix(game_dir)?;
    let rel = rel
        .to_str()
        .ok_or_else(|| anyhow!("path is not valid UTF-8: {}", path.display()))?;
    let rel = girpr_fs_names::forward_slash(rel, true);
    util::clean_rel(&rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repair::persistent::PersistentStatus;
    use crate::retry::BackoffPolicy;
    use girpr_dispatch::ManifestKind;
    use girpr_loopback_mock::{Reply, ScriptedServer};
    use girpr_persistent_plan::BaseTree;
    use girpr_tempdir::TempDir;

    const HOTFIX_A: &[u8] =
        include_bytes!("../../tests/fixtures/persistent_inputs/samples/fixtures/hotfix_a.blk");

    fn asset(server: &ScriptedServer) -> PersistentAsset {
        let base = server.base();
        PersistentAsset {
            rel: "GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/a.blk".into(),
            placement: BaseTree::StreamingAssets,
            size: 64,
            md5: "b2d3f56bc197fd985d5965079b5e7148".into(),
            hash: Some(0xf7c6_7301_db67_13f0),
            primary_url: format!("{base}/primary"),
            alternate_url: format!("{base}/alternate"),
            source: ManifestKind::Res,
        }
    }

    /// A live ceiling is charged before the request, so a zero budget refuses
    /// the asset without even opening a socket and trips the hard-stop marker.
    #[tokio::test]
    async fn a_live_download_ceiling_stops_before_the_hotfix_request() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_persistent_exec", "ceiling");
        let a = asset(&server);
        let mut plain = Summary::default();
        plain.set_download_limit(Some(0));
        let summary = Arc::new(plain);

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Stopped);
        assert_eq!(summary.stopped_by(), StoppedBy::Download);
        assert_eq!(summary.download.live(), 0, "a refused charge adds nothing");
        assert_eq!(server.hits(), 0, "no request followed a refused charge");
        assert!(!target_of_checked(dir.as_ref(), &a).unwrap().exists());
    }

    /// An intact target is a pure no-op even under a zero download budget:
    /// the intact check runs before any reservation, so no ceiling trips,
    /// no request is made and the file on disk is untouched.
    #[tokio::test]
    async fn an_intact_hotfix_skips_before_the_download_reservation() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_persistent_exec", "intact_under_cap");
        let a = asset(&server);
        let target = target_of_checked(dir.as_ref(), &a).unwrap();
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, HOTFIX_A).unwrap();
        let mut plain = Summary::default();
        plain.set_download_limit(Some(0));
        let summary = Arc::new(plain);

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Skipped);
        assert_eq!(
            summary.stopped_by(),
            StoppedBy::None,
            "an intact file must not trip the download ceiling"
        );
        assert_eq!(summary.download.live(), 0, "no reservation was charged");
        assert_eq!(server.hits(), 0, "no request followed the intact check");
        assert_eq!(std::fs::read(&target).unwrap(), HOTFIX_A);
    }

    /// A verified hotfix feeds both meters exactly once: settled bytes are the
    /// bytes of the published file, and the file counters move with them.
    #[tokio::test]
    async fn a_verified_hotfix_charges_both_meters_once() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_persistent_exec", "meters");
        let a = asset(&server);
        let summary = Arc::new(Summary::default());

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Repaired);
        assert_eq!(server.hits(), 1);
        assert_eq!(summary.download.live(), 64);
        assert_eq!(summary.download.settled(), 64);
        assert_eq!(summary.write.live(), 64);
        assert_eq!(summary.write.settled(), 64);
        assert_eq!(summary.files_repaired.load(Ordering::Relaxed), 1);
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 0);
    }

    /// The write ceiling is charged inside the downloader, before publish: a
    /// zero budget stops with exit 5's marker and leaves no hotfix on disk.
    #[tokio::test]
    async fn a_zero_write_ceiling_stops_before_the_hotfix_is_published() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_persistent_exec", "write_ceiling");
        let a = asset(&server);
        let mut plain = Summary::default();
        plain.set_write_limit(Some(0));
        let summary = Arc::new(plain);

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Stopped);
        assert_eq!(summary.stopped_by(), StoppedBy::Write);
        assert_eq!(summary.write.live(), 0, "a refused charge adds nothing");
        assert_eq!(
            summary.files_failed.load(Ordering::Relaxed),
            0,
            "a stop, not a failure"
        );
        assert!(
            !target_of_checked(dir.as_ref(), &a).unwrap().exists(),
            "no bytes were published"
        );
    }

    /// The settled variant uses the same pre-publish seam and the same typed
    /// stop, but names the other ceiling in `stopped=`.
    #[tokio::test]
    async fn a_zero_verified_write_ceiling_stops_before_the_hotfix_is_published() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_persistent_exec", "verified_write_ceiling");
        let a = asset(&server);
        let mut plain = Summary::default();
        plain.set_verified_write_limit(Some(0));
        let summary = Arc::new(plain);

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Stopped);
        assert_eq!(summary.stopped_by(), StoppedBy::VerifiedWrite);
        // The settle that crossed the ceiling is given back when the publish
        // is refused: the settled figure counts bytes that landed from a
        // gated source, and no byte landed here. The live charge goes back
        // with it, for the same reason.
        assert_eq!(summary.write.settled(), 0);
        assert_eq!(summary.write.live(), 0);
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 0);
        assert!(!target_of_checked(dir.as_ref(), &a).unwrap().exists());
        // The body did cross the wire before the publish was refused, so the
        // download spend stands.
        assert_eq!(summary.download.live(), 64);
    }

    /// At the boundary the charge succeeds exactly once and the file lands.
    #[tokio::test]
    async fn a_write_ceiling_at_the_boundary_charges_once() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_persistent_exec", "write_boundary");
        let a = asset(&server);
        let mut plain = Summary::default();
        plain.set_write_limit(Some(64));
        let summary = Arc::new(plain);

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Repaired);
        assert_eq!(summary.stopped_by(), StoppedBy::None);
        assert_eq!(summary.write.live(), 64);
        assert_eq!(summary.write.settled(), 64);
        assert_eq!(summary.files_repaired.load(Ordering::Relaxed), 1);
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 0);
    }

    /// The paired refund hook takes a committed charge back off both write
    /// figures and nothing else: the production half of a publish that
    /// landed nothing, with the download meters untouched.
    #[test]
    fn a_refunded_write_charge_returns_both_write_figures_to_zero() {
        let summary = Arc::new(Summary::default());
        let (charge, refund) = write_charge_hooks(&summary, "x/a.blk");
        assert!(charge(64), "no ceiling refuses the charge");
        assert_eq!(summary.write.live(), 64);
        assert_eq!(summary.write.settled(), 64);
        refund(64);
        assert_eq!(summary.write.live(), 0, "the live charge is given back");
        assert_eq!(
            summary.write.settled(),
            0,
            "the settled charge is given back with it"
        );
        assert_eq!(
            summary.download.live(),
            0,
            "download spend is not the refund's"
        );
        assert_eq!(summary.download.settled(), 0);
    }

    /// A directory at the target cannot be opened for writing, so the
    /// verified bytes land at the kept temp sibling instead: a landed
    /// publish, whose write charges stand and whose download spend settles
    /// by the wire bytes as usual.
    #[tokio::test]
    async fn a_temp_sibling_hotfix_keeps_its_write_charges() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_persistent_exec", "temp_sibling");
        let a = asset(&server);
        let target = target_of_checked(dir.as_ref(), &a).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let summary = Arc::new(Summary::default());

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Repaired);
        assert_eq!(
            summary.write.live(),
            64,
            "the kept sibling landed the bytes"
        );
        assert_eq!(summary.write.settled(), 64);
        assert_eq!(summary.download.live(), 64);
        assert_eq!(summary.download.settled(), 64);
        assert_eq!(summary.files_repaired.load(Ordering::Relaxed), 1);
        let parent = target.parent().unwrap();
        let kept: Vec<_> = std::fs::read_dir(parent)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        assert_eq!(kept.len(), 1, "one kept temp sibling: {kept:?}");
        assert_eq!(std::fs::read(&kept[0]).unwrap(), HOTFIX_A);
        assert!(target.is_dir(), "the unopenable target is left untouched");
    }

    /// A failure before any body arrives (both URLs missing) refunds the
    /// whole reservation: nothing crossed the wire, so the spent figure and
    /// every later ceiling read must not carry the declared size.
    #[tokio::test]
    async fn a_missing_hotfix_refunds_the_whole_download_reservation() {
        let server = ScriptedServer::start(vec![Reply::new(404, ""), Reply::new(404, "")]);
        let dir = TempDir::new("girpr_persistent_exec", "missing_refund");
        let a = asset(&server);
        let summary = Arc::new(Summary::default());

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Failed);
        assert_eq!(server.hits(), 2, "primary then alternate");
        assert_eq!(summary.download.live(), 0, "no byte crossed the wire");
        assert_eq!(summary.download.settled(), 0);
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
    }

    /// A body that arrives short settles by what crossed the wire, not by
    /// the reservation: the 32 received bytes stay spent and the rest of
    /// the reservation is refunded.
    #[tokio::test]
    async fn a_short_hotfix_body_settles_by_what_crossed_the_wire() {
        let server = ScriptedServer::start(vec![Reply::new(200, [0xabu8; 32])]);
        let dir = TempDir::new("girpr_persistent_exec", "short_body");
        let a = asset(&server);
        let summary = Arc::new(Summary::default());

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Failed);
        assert_eq!(
            summary.download.live(),
            32,
            "only the received half of the reservation stays spent"
        );
        assert_eq!(
            summary.download.settled(),
            0,
            "nothing gated, nothing settled"
        );
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
    }

    /// A full-size body that fails its digest gate spent the whole
    /// reservation: every byte crossed the wire, so nothing is refunded —
    /// and nothing settles, because no byte passed the gate.
    #[tokio::test]
    async fn a_corrupt_hotfix_body_keeps_its_whole_reservation_spent() {
        let server = ScriptedServer::start(vec![Reply::new(200, [0xabu8; 64])]);
        let dir = TempDir::new("girpr_persistent_exec", "corrupt_body");
        let a = asset(&server);
        let summary = Arc::new(Summary::default());

        let outcome = download_one(
            &BackoffPolicy::none(),
            &Client::new(),
            dir.as_ref(),
            &a,
            &summary,
        )
        .await;

        assert_eq!(outcome, AssetOutcome::Failed);
        assert_eq!(summary.download.live(), 64);
        assert_eq!(summary.download.settled(), 0);
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
        assert!(!target_of_checked(dir.as_ref(), &a).unwrap().exists());
    }

    #[test]
    fn a_row_uses_the_asset_size_and_digest_and_never_the_url() {
        let asset = PersistentAsset {
            rel: "GenshinImpact_Data/Persistent/x.bin".into(),
            placement: girpr_persistent_plan::BaseTree::Persistent,
            size: 64,
            md5: "b2d3f56bc197fd985d5965079b5e7148".into(),
            hash: Some(0xf7c6_7301_db67_13f0),
            primary_url: "http://primary/x".into(),
            alternate_url: "http://alternate/x".into(),
            source: girpr_dispatch::ManifestKind::Res,
        };
        let row = row_of(&asset);
        assert_eq!(row.file_size, 64);
        assert_eq!(row.hash, Some(0xf7c6_7301_db67_13f0));
        assert_eq!(row.md5, asset.md5);
    }

    fn state_with_expected(expected: &[&str]) -> PersistentState {
        use crate::test_support::persistent_dispatch;
        use girpr_persistent_plan::PersistentPlan;
        let dispatch = persistent_dispatch(
            "http://127.0.0.1:1",
            "GenshinImpact",
            [
                (ManifestKind::Res, "res.ndjson", b""),
                (ManifestKind::Data, "data.ndjson", b""),
                (ManifestKind::Silence, "silence.ndjson", b""),
            ],
        );
        PersistentState {
            dispatch,
            plan: PersistentPlan {
                assets: vec![],
                mirrors: vec![],
                markers: vec![],
                expected_rels: Arc::from(
                    expected.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
                ),
                total_bytes: 0,
            },
            suppression: crate::repair::persistent::Suppression::Proceed,
            status: PersistentStatus::Published,
            base_hash_omitted: true,
        }
    }

    /// The expected rel protects the on-disk file it folds to, even when the
    /// on-disk spelling differs only in case: a genuine hotfix is never
    /// treated as stranded and moved over its StreamingAssets counterpart.
    #[test]
    fn a_case_variant_hotfix_on_disk_is_not_relocated() {
        let dir = TempDir::new("girpr_persistent_exec", "case_variant_hotfix");
        let state = state_with_expected(&[
            "GenshinImpact_Data/Persistent/AudioAssets/English(US)/vo_test.pck",
        ]);
        let src = dir.join("GenshinImpact_Data/Persistent/AudioAssets/English(US)/VO_TEST.pck");
        let dest =
            dir.join("GenshinImpact_Data/StreamingAssets/AudioAssets/English(US)/VO_TEST.pck");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&src, b"hotfix").unwrap();
        std::fs::write(&dest, b"base").unwrap();
        let ctx = crate::test_support::ctx_default(dir.as_ref().to_path_buf());
        move_non_patch_av(
            &ctx,
            dir.as_ref(),
            None,
            "GenshinImpact_Data/Persistent",
            "GenshinImpact_Data/StreamingAssets",
            &state,
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"hotfix",
            "case-variant hotfix stays"
        );
        assert_eq!(
            std::fs::read(&dest).unwrap(),
            b"base",
            "streaming counterpart untouched"
        );
    }

    /// A genuinely stranded copy — no expected rel folds to it — still moves
    /// back to StreamingAssets, replacing a differing destination.
    #[test]
    fn a_genuinely_stranded_av_copy_is_still_relocated() {
        let dir = TempDir::new("girpr_persistent_exec", "stranded_av");
        let state = state_with_expected(&[
            "GenshinImpact_Data/Persistent/AudioAssets/English(US)/other.pck",
        ]);
        let src = dir.join("GenshinImpact_Data/Persistent/AudioAssets/English(US)/Stranded.PCK");
        let dest =
            dir.join("GenshinImpact_Data/StreamingAssets/AudioAssets/English(US)/Stranded.PCK");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&src, b"stranded").unwrap();
        std::fs::write(&dest, b"old").unwrap();
        let ctx = crate::test_support::ctx_default(dir.as_ref().to_path_buf());
        // Through one cached root, as the execute half calls it.
        let root = crate::util::PathRoot::new(dir.as_ref()).unwrap();
        move_non_patch_av(
            &ctx,
            dir.as_ref(),
            Some(&root),
            "GenshinImpact_Data/Persistent",
            "GenshinImpact_Data/StreamingAssets",
            &state,
        );
        assert!(
            !src.exists(),
            "the stranded source was moved, not left behind"
        );
        assert_eq!(
            std::fs::read(&dest).unwrap(),
            b"stranded",
            "the destination carries the stranded bytes"
        );
    }

    /// A name that is not valid UTF-8 cannot be spelled as a byte-exact
    /// destination, so the file is left in place with a warning: no lossy
    /// replacement-character copy is made and the source is never removed.
    /// A host that cannot create such a name skips the case, unless
    /// `GIRPR_TEST_REQUIRE_NON_UTF8` makes the refusal a failure.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_non_utf8_av_name_is_left_in_place_with_a_warning() {
        let dir = TempDir::new("girpr_persistent_exec", "non_utf8_av");
        let state = state_with_expected(&[]);
        #[cfg(unix)]
        let name = {
            use std::os::unix::ffi::OsStrExt;
            std::ffi::OsStr::from_bytes(b"bad\xff.pck").to_os_string()
        };
        #[cfg(windows)]
        let name = {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0x62, 0x61, 0x64, 0xD800, 0x2E, 0x70, 0x63, 0x6B])
        };
        let parent = dir.join("GenshinImpact_Data/Persistent/AudioAssets");
        std::fs::create_dir_all(&parent).unwrap();
        let src = parent.join(&name);
        if let Err(e) = std::fs::write(&src, b"stranded-bytes") {
            crate::test_support::skip_fixture_refusal(
                crate::test_support::FixtureRefusal::Host,
                "a non-UTF-8 name",
                "GIRPR_TEST_REQUIRE_NON_UTF8",
                e,
                std::env::var_os("GIRPR_TEST_REQUIRE_NON_UTF8").is_some(),
            );
            return;
        }
        let ctx = crate::test_support::ctx_default(dir.as_ref().to_path_buf());
        let logs = crate::repair::test_support::logs_of(|| {
            move_non_patch_av(
                &ctx,
                dir.as_ref(),
                None,
                "GenshinImpact_Data/Persistent",
                "GenshinImpact_Data/StreamingAssets",
                &state,
            );
        });
        assert!(
            logs.contains("leaving a non-patch persistent AV file in place")
                && logs.contains("not valid UTF-8"),
            "the refusal is warned about: {logs}"
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"stranded-bytes",
            "source stays byte-exact: {logs}"
        );
        let lossy_dest = dir.join("GenshinImpact_Data/StreamingAssets/AudioAssets/bad\u{fffd}.pck");
        assert!(
            !lossy_dest.exists(),
            "no U+FFFD destination was created: {logs}"
        );
    }

    /// A forced permission-write failure only warns here: the cleanup caller
    /// does not escalate a failed clear into a prerequisite failure.
    #[test]
    fn a_failed_read_only_clear_only_warns_for_a_stale_prerequisite() {
        let dir = TempDir::new("girpr_persistent_exec", "prereq_set_failed");
        let stale = dir.join("ctable.dat");
        std::fs::write(&stale, b"launcher artifact").unwrap();
        let mut permissions = std::fs::metadata(&stale).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&stale, permissions).unwrap();

        let logs = {
            let guard = girpr_util_path::readonly::inject_set_permissions_failure();
            let logs =
                crate::repair::test_support::logs_of(|| clear_readonly_before_delete(&stale));
            drop(guard);
            logs
        };

        assert!(
            logs.contains(
                "could not clear read-only before deleting a stale persistent prerequisite"
            ),
            "the caller's warning wording is unchanged: {logs}"
        );
        assert!(
            logs.contains("injected set_permissions failure"),
            "the injected I/O error is what the warning reports: {logs}"
        );
        assert!(
            std::fs::metadata(&stale).unwrap().permissions().readonly(),
            "a failed clear leaves the permission alone; the caller only warns"
        );
    }

    /// A patterned payload with a tail past any one-piece buffer, so the
    /// streamed paths are exercised across pieces, not just at the ends.
    fn patterned(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    /// A stranded AV copy larger than one piece moves by streaming: a
    /// destination differing only in its last byte is replaced whole, byte
    /// for byte, and the source is gone.
    #[test]
    fn a_stranded_av_file_streams_to_a_differing_destination() {
        let dir = TempDir::new("girpr_persistent_exec", "av_stream_move");
        let src = dir.join("src.pck");
        let dest = dir.join("sub/dest.pck");
        let data = patterned(300_000);
        std::fs::write(&src, &data).unwrap();
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        let mut differing = data.clone();
        *differing.last_mut().unwrap() ^= 0xff;
        std::fs::write(&dest, &differing).unwrap();

        assert!(
            move_file(&src, &dest).unwrap(),
            "a differing dest is replaced"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert!(!src.exists(), "the stranded source was moved");
    }

    /// An AV destination already carrying the same bytes is kept as it is:
    /// only the stranded source is removed.
    #[test]
    fn an_equal_av_destination_is_kept_and_only_the_source_removed() {
        let dir = TempDir::new("girpr_persistent_exec", "av_stream_equal");
        let src = dir.join("src.pck");
        let dest = dir.join("dest.pck");
        let data = patterned(300_000);
        std::fs::write(&src, &data).unwrap();
        std::fs::write(&dest, &data).unwrap();

        assert!(!move_file(&src, &dest).unwrap(), "nothing was copied");
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert!(!src.exists(), "the stranded source was removed");
    }

    /// With no destination at all, the streamed copy creates it (and its
    /// parent) whole.
    #[test]
    fn a_missing_av_destination_receives_the_streamed_copy() {
        let dir = TempDir::new("girpr_persistent_exec", "av_stream_missing");
        let src = dir.join("src.usm");
        let dest = dir.join("deep/nested/dest.usm");
        let data = patterned(70_000);
        std::fs::write(&src, &data).unwrap();

        assert!(
            move_file(&src, &dest).unwrap(),
            "a fresh copy counts as moved"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert!(!src.exists());
    }

    /// The `ctable.dat` copy-back streams a source of any size: a differing
    /// target receives the whole patterned source, and an equal target,
    /// recognisable by its aged mtime, is never rewritten.
    #[test]
    fn prerequisites_stream_the_ctable_copy_and_keep_an_equal_target() {
        let dir = TempDir::new("girpr_persistent_exec", "ctable_stream");
        let streaming = dir.join("GenshinImpact_Data/StreamingAssets");
        std::fs::create_dir_all(&streaming).unwrap();
        let data = patterned(200_000);
        std::fs::write(streaming.join("ctable.dat"), &data).unwrap();
        std::fs::write(streaming.join("ctable_streaming.dat"), b"stale").unwrap();

        // One cached root serves both passes, and the tree creation in
        // between: the `Persistent` tree does not exist when the root (and
        // its first parent resolutions) is built, and the second pass reuses
        // the same root after the first pass created it.
        let root = crate::util::PathRoot::new(dir.as_ref()).unwrap();
        prerequisites(dir.as_ref(), Some(&root), "GenshinImpact.exe").unwrap();
        assert_eq!(
            std::fs::read(streaming.join("ctable_streaming.dat")).unwrap(),
            data,
            "the differing target received the streamed source"
        );

        // Age the now-equal target: a second pass must leave it untouched.
        let Some(old) =
            crate::test_support::stamp_ago(std::time::Duration::from_secs(24 * 60 * 60))
        else {
            crate::clock_support::skip_pre_epoch("the fixture's age, a day before the clock");
            return;
        };
        let target = streaming.join("ctable_streaming.dat");
        girpr_tempdir::test_support::set_mtime(&target, old);
        let recorded = std::fs::metadata(&target).unwrap().modified().unwrap();
        prerequisites(dir.as_ref(), Some(&root), "GenshinImpact.exe").unwrap();
        assert_eq!(
            std::fs::metadata(&target).unwrap().modified().unwrap(),
            recorded,
            "an equal target is never rewritten"
        );
    }
}
