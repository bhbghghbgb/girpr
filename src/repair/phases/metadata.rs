//! Local state + server metadata (docs/girpr/repair-chunk-spec.md steps 1–2).
//!
//! Four HYP calls: `getGameConfigs` and `getGameBranches` run as one
//! wave, then `getBuild(latest)` and `getBuild(local, best-effort)` as another,
//! while the local files are read in parallel. The deprecated-file list is *not*
//! fetched here: `repair::plan::plan_phase` fetches it (for a run that reaches the
//! post-phase or a dry run) and passes it to the post-phase.
//!
//! The audio selection is resolved here rather than in step 1 because it needs
//! `audio_pkg_scan_dir` from `getGameConfigs`; the work is split between this
//! module (which calls it) and `audio` (which owns the file format).

use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;

use anyhow::{Context, Result};
use futures_util::future::{Either, select};
use girpr_audio_language::AudioCode;
use girpr_dispatch::DispatchInfo;
use tokio::task::JoinError;

#[cfg(test)]
use crate::config::RunExit;
use crate::config::{ApiBases, RunCtx, RunFailure, StageTarget};
use crate::hyp::{ChunkBuild, GameBranchPackage, GameConfig, HypClient, production_bases};
use crate::util;

use crate::repair::{audio, spawn_blocking_traced};

/// Everything steps 3+ need from steps 1–2.
pub struct Meta {
    /// Client, kept for the plan-phase manifest fetches and the
    /// `deprecated_files` call.
    pub hyp: HypClient,
    pub config: GameConfig,
    /// `getGameBranches` `main` package (branch/package_id/password/tag).
    pub branch: GameBranchPackage,
    /// `getGameBranches` `pre_download` package, when the branch publishes
    /// one. Retained for the `--predownload` stage target; resolving that
    /// target is this phase's last step, and the plan phase's `REPORT`
    /// provenance names it when the target was selected. Every
    /// non-predownload run simply carries it unread.
    pub pre_download: Option<GameBranchPackage>,
    /// `getBuild(pre_download)` when this run selected the predownload
    /// stage target (`--stage-only --predownload`); `None` on every other
    /// run, where the main builds above are the target.
    pub target_build: Option<ChunkBuild>,
    /// `getBuild(pre_download, local)` under the predownload package when
    /// the target was selected and a local version is known and still
    /// served there; settled exactly like [`Meta::local_build`].
    pub target_local_build: Option<ChunkBuild>,
    /// The predownload package's tag when the target was selected; the
    /// accessors in `crate::repair::plan` fall back to `latest`/`main`
    /// for every field when it is `None`.
    pub target_tag: Option<String>,
    pub latest: String,
    pub latest_build: ChunkBuild,
    /// `getBuild(local)` when the local version is known and still served;
    /// only ever an optimization for chunk reuse.
    pub local_build: Option<ChunkBuild>,
    /// On-disk `config.ini` version; `None` = fresh install.
    pub local_version: Option<String>,
    /// `res_category_dir` ignore set (manifests to drop).
    pub ignore: HashSet<String>,
    /// `blacklist_dir` set (files to drop from the work list).
    pub blacklist: HashSet<String>,
    /// Effective audio selection, canonical codes; empty = game-only.
    pub audio: HashSet<AudioCode>,
    /// The dispatcher result, present whenever `--with-persistent` was passed,
    /// `--purge-only` included (where it widens the purge keep set only).
    /// Read-only: no file or mirror has been written when this is set.
    pub dispatch: Option<DispatchInfo>,
}

/// Build the API client, honoring the offline/test endpoint overrides
/// (explicit > `GIRPR_*_BASE` env > production). Production runs use
/// [`HypClient::new`].
///
/// An invalid override (flag or env) is a usage failure from
/// [`RunCtx::api_bases`]: it was refused at config time, so it keeps that
/// exit class here instead of becoming a metadata failure. The production
/// defaults and the client construction are internal failures — metadata.
fn hyp_client_for(ctx: &RunCtx) -> Result<HypClient, RunFailure> {
    let ApiBases { hyp, sophon } = ctx.api_bases()?;
    let (default_hyp, default_sophon) =
        production_bases(ctx.biz.endpoints().0).map_err(RunFailure::metadata)?;
    let backoff = ctx.backoff.clone();
    // One client serves the API routes and every file's chunk fetches. Keep
    // enough idle sockets for the peak window without changing that window.
    let idle = super::super::file::chunk_host_idle_cap(ctx.jobs, ctx.chunk_window);
    let built = match (hyp, sophon) {
        (Some(h), Some(s)) => {
            HypClient::new_with_bases_and_idle(ctx.biz, h, s, backoff.clone(), idle)
        }
        (Some(h), None) => {
            HypClient::new_with_bases_and_idle(ctx.biz, h, default_sophon, backoff.clone(), idle)
        }
        (None, Some(s)) => {
            HypClient::new_with_bases_and_idle(ctx.biz, default_hyp, s, backoff.clone(), idle)
        }
        (None, None) => {
            HypClient::new_with_bases_and_idle(ctx.biz, default_hyp, default_sophon, backoff, idle)
        }
    };
    built.map_err(RunFailure::metadata)
}

/// Define the variants and the exhaustive list together, so `LocalRead::ALL`
/// cannot drift from the enum: adding a name here adds it to both.
macro_rules! local_reads {
    ($($variant:ident),+ $(,)?) => {
        /// The blocking local reads, and the exit class each one's **join**
        /// failure takes.
        ///
        /// The class here is the one for a task-level failure (a panic or a
        /// cancelled task on the blocking pool), not necessarily the class of
        /// the error the read itself returns. `Ignore` and `Blacklist` map an
        /// unreadable file to [`ReadClass::Usage`] inside the task, while their
        /// join failure is [`ReadClass::Metadata`]; `Version` and `Audio` use
        /// `Usage` for both. The join classes live in one table because
        /// [`Self::join_failure`] is their only reader.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum LocalRead {
            $($variant),+
        }

        impl LocalRead {
            /// Every read, in the order the normal path reports a failure.
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$variant),+];
        }
    };
}

local_reads!(Version, Ignore, Blacklist, Audio);

impl LocalRead {
    /// The label the join failure and the task's own context share.
    const fn label(self) -> &'static str {
        match self {
            Self::Version => "read local game version",
            Self::Ignore => "read res_category ignore list",
            Self::Blacklist => "read blacklist",
            Self::Audio => "resolve audio selection",
        }
    }

    /// The documented exit class for this read's **join** failure.
    ///
    /// An `Ignore` or `Blacklist` read that cannot read its file reports
    /// [`ReadClass::Usage`]; its join failure is metadata. Failing to resolve
    /// the configured directory is metadata inside the task as well.
    const fn class(self) -> ReadClass {
        match self {
            Self::Version | Self::Audio => ReadClass::Usage,
            Self::Ignore | Self::Blacklist => ReadClass::Metadata,
        }
    }

    /// The join failure for this read, with the read's label as context.
    ///
    /// The rendering goes through the shared leaf so a panicking read keeps
    /// its own message under this read's label: `JoinError`'s `Display` uses
    /// the runtime's generic task label (and drops a non-string payload),
    /// which is not the text that says why the read failed.
    fn join_failure(self, error: JoinError) -> RunFailure {
        let wording =
            girpr_async_join::Wording::new(self.label(), girpr_async_join::DEFAULT_FALLBACK);
        let rendered = girpr_async_join::join_failure(error, &wording);
        self.class().failure(anyhow::anyhow!("{rendered}"))
    }
}

/// The two exit classes a local read can carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadClass {
    Usage,
    Metadata,
}

impl ReadClass {
    /// The `RunFailure` constructor for this class.
    fn failure(self, source: anyhow::Error) -> RunFailure {
        match self {
            Self::Usage => RunFailure::usage(source),
            Self::Metadata => RunFailure::metadata(source),
        }
    }

    /// The exit code this class resolves to, for the classification test.
    #[cfg(test)]
    const fn exit(self) -> RunExit {
        match self {
            Self::Usage => RunExit::Usage,
            Self::Metadata => RunExit::Metadata,
        }
    }
}

/// Await a blocking read whose value is no longer needed, so an early return
/// does not detach it from the run.
async fn drain<T>(read: tokio::task::JoinHandle<T>) {
    let _ = read.await;
}

/// A sibling future that may have settled while the primary was awaited.
enum Settled<F: Future> {
    /// The sibling finished first; its answer is kept.
    Ready(F::Output),
    /// The sibling is still running and can be awaited or dropped.
    Running(Pin<Box<F>>),
}

impl<F: Future> Settled<F> {
    /// Take the sibling's answer, waiting for it if it is still running.
    async fn wait(self) -> F::Output {
        match self {
            Self::Ready(value) => value,
            Self::Running(future) => future.await,
        }
    }
}

/// Await `primary` while keeping `sibling` alive; return as soon as `primary`
/// settles.
///
/// A sibling that settles first is retained rather than polled again, so the
/// caller can still use its answer when the primary succeeds. When the primary
/// settles first the returned [`Settled::Running`] is dropped by an early
/// return, which cancels the sibling's remaining retry schedule instead of
/// waiting it out. The primary is never cancelled — when the sibling settles
/// first we still await it to completion — so an authoritative result
/// (including this phase's exit-code precedence) is not lost.
async fn settle_primary<P, S>(primary: P, sibling: S) -> (P::Output, Settled<S>)
where
    P: Future,
    S: Future,
{
    match select(Box::pin(primary), Box::pin(sibling)).await {
        Either::Left((result, sibling)) => (result, Settled::Running(sibling)),
        Either::Right((value, primary)) => (primary.await, Settled::Ready(value)),
    }
}

/// Normalise one server/config directory spelling to the `/` form every gate
/// and sink shares, and validate its containment at the boundary.
///
/// The path scope matches the cleaned form (`./Audio/scan.txt` and
/// `Audio/scan.txt` are the same file), so the scope decision must not be made
/// on the raw spelling while the filesystem sink cleans it. Empty stays empty:
/// every caller treats an empty config value as "not configured".
fn clean_config_dir(game_dir: &Path, name: &str, dir: &str) -> Result<String, RunFailure> {
    if dir.is_empty() {
        return Ok(String::new());
    }
    let rel = util::clean_rel(dir)
        .with_context(|| name.to_string())
        .map_err(RunFailure::metadata)?;
    // The lexical cleaning above is what the gate uses; this also resolves the
    // nearest existing ancestor, so a symlink escape is refused here too.
    util::contained_join(game_dir, &rel)
        .with_context(|| name.to_string())
        .map_err(RunFailure::metadata)?;
    Ok(rel)
}

/// The local-read tasks started alongside the build fetches; they are still
/// running when the build results arrive.
struct LocalReads {
    ignore: tokio::task::JoinHandle<Result<HashSet<String>, RunFailure>>,
    blacklist: tokio::task::JoinHandle<Result<HashSet<String>, RunFailure>>,
    audio: tokio::task::JoinHandle<Result<HashSet<AudioCode>, RunFailure>>,
}

/// Read local state, then fetch the server metadata that defines the target.
///
/// The calls are overlapped where the data dependencies allow it: the two
/// config/branch lookups form one wave, the latest and local builds form a
/// second, and the local files are read on the blocking pool while the
/// network work runs.
pub async fn fetch(ctx: &RunCtx, game_dir: &Path) -> Result<Meta, RunFailure> {
    let hyp = hyp_client_for(ctx)?;

    // 1. Local state. An absent `config.ini` is a fresh install; an unreadable
    // one is an error, not a fresh install that the post-phase would then
    // overwrite the version of. The read needs only `game_dir`, so it starts
    // together with the first network wave rather than before it.
    let version_read = {
        let game_dir = game_dir.to_path_buf();
        spawn_blocking_traced(move || {
            util::read_game_version(&game_dir)
                .context(LocalRead::Version.label())
                .map_err(RunFailure::usage)
        })
    };

    // 2. First server wave: the two calls are independent. The config call is
    // the primary result: its mode decides the documented exit class, so it is
    // never cancelled. The branch answer is retained when it settles first, and
    // cancelled when the config call fails or refuses the mode.
    let (config_result, branch_pending) =
        settle_primary(hyp.game_config(), hyp.game_branch()).await;
    let mut config = match config_result
        .context("getGameConfigs")
        .map_err(RunFailure::metadata)
    {
        Ok(config) => config,
        Err(failure) => {
            drain(version_read).await;
            return Err(failure);
        }
    };
    // The response names the game it describes; a run for another biz must not
    // trust any of its paths or mode. An absent or empty `game.biz` has no
    // identity to check and is accepted.
    //
    // This check deliberately precedes the download-mode refusal below: every
    // field of a response for another game belongs to that game, so its mode is
    // not evidence about this run. A wrong-biz answer is therefore metadata
    // even when its mode would also be unsupported.
    if let Some(declared) = config.biz_mismatch(ctx.biz.as_str()) {
        drain(version_read).await;
        return Err(RunFailure::metadata(anyhow::anyhow!(
            "getGameConfigs answered biz {declared:?}, but this run requested {:?}",
            ctx.biz.as_str()
        )));
    }
    let local_version = match version_read.await {
        Ok(inner) => inner?,
        Err(e) => return Err(LocalRead::Version.join_failure(e)),
    };
    tracing::info!("local game_version: {local_version:?}");

    // Chunk repair is the only mode this tool implements; FILE and LDIFF modes
    // have no per-file chunk manifests to patch from, so refuse rather than
    // guess (a wrong mode would otherwise surface later as a -202 from getBuild,
    // i.e. exit 2 instead of the documented usage error). The mode check stays
    // authoritative even though the branch call has already gone out; the
    // branch future is dropped here, so its retry schedule is not awaited.
    // No local read is detached by this refusal: the version read was awaited
    // above, before the check, so there is nothing left here to drain — the
    // only pending work this path discards is the branch future itself.
    // See `DownloadMode` in
    // `reference-projects/Starward-next/src/Starward.Core/HoYoPlay/GameConfig.cs`
    // @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc` (lines 213-220; the path and
    // values are unchanged from the previous pin).
    if config.default_download_mode != crate::hyp::DOWNLOAD_MODE_CHUNK {
        return Err(RunFailure::usage(anyhow::anyhow!(
            "game download mode {:?} is not chunk mode; chunk repair not supported (unexpected for GI)",
            config.default_download_mode
        )));
    }
    let game_branch = branch_pending
        .wait()
        .await
        .context("getGameBranches")
        .map_err(RunFailure::metadata)?;
    let pre_download = game_branch.pre_download;
    let branch = game_branch.main;
    let latest = branch.tag.clone();
    tracing::info!("latest version: {latest}");

    // These three dirs feed both a path-scope gate and a filesystem sink. Clean
    // each spelling once, here, so the gate and the sink compare the same
    // string; cleaning only inside `contained_join` would let a `./`-spelled
    // path pass a scope that hides its plain spelling.
    config.audio_pkg_scan_dir =
        clean_config_dir(game_dir, "audio_pkg_scan_dir", &config.audio_pkg_scan_dir)?;
    config.audio_pkg_cache_dir =
        clean_config_dir(game_dir, "audio_pkg_cache_dir", &config.audio_pkg_cache_dir)?;
    config.audio_pkg_res_dir =
        clean_config_dir(game_dir, "audio_pkg_res_dir", &config.audio_pkg_res_dir)?;
    tracing::info!(
        "game config: exe={} audio_scan={} audio_res={} audio_cache={} mode={}",
        config.exe_file_name,
        config.audio_pkg_scan_dir,
        config.audio_pkg_res_dir,
        config.audio_pkg_cache_dir,
        config.default_download_mode
    );

    let reads = spawn_local_reads(ctx, game_dir, &config);

    let (latest_build, local_build, reads) =
        fetch_builds(&hyp, &branch, &latest, &local_version, reads).await?;

    // Await every read before classifying, so one failing read does not leave
    // its siblings detached. The order below keeps the existing precedence.
    let ignore_result = reads.ignore.await;
    let blacklist_result = reads.blacklist.await;
    let audio_result = reads.audio.await;
    let ignore = match ignore_result {
        Ok(inner) => inner?,
        Err(e) => return Err(LocalRead::Ignore.join_failure(e)),
    };
    let blacklist = match blacklist_result {
        Ok(inner) => inner?,
        Err(e) => return Err(LocalRead::Blacklist.join_failure(e)),
    };
    let audio = match audio_result {
        Ok(inner) => inner?,
        Err(e) => return Err(LocalRead::Audio.join_failure(e)),
    };
    // The write itself is deferred to the execution phase: the repair reads
    // the in-memory `audio` above, never the file.
    //
    // An explicit `--audio` under an active path scope is a contradiction, not
    // a merge — the flag would mutate a path the scope may not have admitted.
    // The escape hatch is to include the scan file's own rel path; it is never
    // hardcoded, it comes from `getGameConfigs`, and it is in scope like
    // anything else. This stays here because it is validation, and a refusal
    // must happen before the execution phase.
    if ctx.audio_explicit
        && !ctx.readonly()
        && !ctx.print_plan
        && !config.audio_pkg_scan_dir.is_empty()
    {
        let scan_rel = &config.audio_pkg_scan_dir;
        if ctx.path_scope.is_active() && !ctx.path_scope.is_visible(scan_rel) {
            return Err(RunFailure::usage(anyhow::anyhow!(
                "--audio writes the scan file at '{scan_rel}', which is outside the active \
                 path scope (--include '{}' / --exclude '{}'); include it or drop one of the two flags",
                ctx.path_scope.describe_includes(),
                ctx.path_scope.describe_excludes(),
            )));
        }
    }

    // Stage-target resolution, after the branch wave and the main
    // `fetch_builds` above (whose fetches are unchanged for every run: they
    // feed `REPORT`, reuse and the wait-free paths). Selected only by a
    // `--stage-only --predownload` run; every other run carries `None`s and
    // resolves to `main` through the plan accessors. The local reads have
    // all been awaited above, so an early return here detaches nothing.
    let (target_build, target_local_build, target_tag) = if ctx.stage_only
        && ctx.stage_target == StageTarget::Predownload
    {
        match &pre_download {
            None => {
                return Err(RunFailure::metadata(anyhow::anyhow!(
                    "--predownload: the branch publishes no pre_download package \
                         (pre_download is null); stage live with --stage-only"
                )));
            }
            Some(pre_pkg) => {
                let build = hyp
                    .chunk_build(pre_pkg, None)
                    .await
                    .context("getBuild(predownload latest)")
                    .map_err(RunFailure::metadata)?;
                if let Some(declared) = build.tag_mismatch(&pre_pkg.tag) {
                    return Err(RunFailure::metadata(anyhow::anyhow!(
                        "getBuild(predownload) answered tag {declared:?}, but the branch requested {:?}",
                        pre_pkg.tag
                    )));
                }
                // The local leg is chosen under the target package,
                // exactly as the main local leg is chosen under `main`:
                // one serving package per target, no cross-package
                // mixing. Like the main leg it is only a reuse
                // optimization — a mismatch or a failure degrades to
                // no local manifests, never to a failed run.
                let target_local = match local_version.as_deref() {
                    Some(lv) => match hyp.chunk_build(pre_pkg, Some(lv)).await {
                        Ok(b) => {
                            if let Some(declared) = b.tag_mismatch(lv) {
                                tracing::warn!(
                                    "predownload local build answered tag {declared:?}, not the local version {lv:?}; full-fetch fallback"
                                );
                                None
                            } else {
                                tracing::info!(
                                    "predownload local build manifest loaded for dedup (tag={lv})"
                                );
                                Some(b)
                            }
                        }
                        Err(e) => {
                            tracing::warn!(
                                "predownload local build unavailable ({e:#}); full-fetch fallback"
                            );
                            None
                        }
                    },
                    None => None,
                };
                // Behind-live is allowed with a warning (the launcher
                // gates its button on `local == main`; girpr stages any
                // version, because the store is content-addressed and
                // patch eligibility stays `diff_tags`-gated).
                if local_version.as_deref() != Some(branch.tag.as_str()) {
                    tracing::warn!(
                        "--predownload: local version {} is behind live {}; staging {} directly (chunk staging is any-version; patch eligibility stays diff_tags-gated)",
                        local_version.as_deref().unwrap_or("none"),
                        branch.tag,
                        pre_pkg.tag
                    );
                }
                (Some(build), target_local, Some(pre_pkg.tag.clone()))
            }
        }
    } else {
        (None, None, None)
    };

    Ok(Meta {
        hyp,
        config,
        branch,
        pre_download,
        target_build,
        target_local_build,
        target_tag,
        latest,
        latest_build,
        local_build,
        local_version,
        ignore,
        blacklist,
        audio,
        dispatch: None,
    })
}

/// Start the local reads on the blocking pool; they finish while the
/// build manifests are fetched.
fn spawn_local_reads(ctx: &RunCtx, game_dir: &Path, config: &GameConfig) -> LocalReads {
    // 3. Local reads: they need only `game_dir` and the cleaned config, so they
    // run on the blocking pool while the build manifests are fetched. The
    // audio dirs were normalised above; they feed a **move** sink and the
    // `--audio` pre-flight below, so the gate there and the sink use the
    // cleaned string rather than the raw server spelling.
    let ignore_read = {
        let game_dir = game_dir.to_path_buf();
        let dir = config.res_category_dir.clone();
        spawn_blocking_traced(move || -> Result<HashSet<String>, RunFailure> {
            if dir.is_empty() {
                return Ok(HashSet::new());
            }
            let p = util::contained_join(&game_dir, &dir)
                .context("res_category_dir")
                .map_err(RunFailure::metadata)?;
            Ok(util::read_ignore_categories(&p)
                .context(LocalRead::Ignore.label())
                .map_err(RunFailure::usage)?
                .unwrap_or_default())
        })
    };
    let blacklist_read = {
        let game_dir = game_dir.to_path_buf();
        let enabled = config.enable_resource_blacklist && !config.blacklist_dir.is_empty();
        let dir = config.blacklist_dir.clone();
        spawn_blocking_traced(move || -> Result<HashSet<String>, RunFailure> {
            if !enabled {
                return Ok(HashSet::new());
            }
            let p = util::contained_join(&game_dir, &dir)
                .context("blacklist_dir")
                .map_err(RunFailure::metadata)?;
            Ok(util::read_blacklist(&p)
                .context(LocalRead::Blacklist.label())
                .map_err(RunFailure::usage)?
                .unwrap_or_default())
        })
    };
    // Effective audio langs: explicit `--audio` (incl. `none` = game-only) wins
    // and overwrites the scan file; omitted flag keeps the detected set. An
    // absent scan file falls back to `en-us`; an unreadable one fails the run
    // rather than silently replacing the selection (R-2).
    let audio_read = {
        let game_dir = game_dir.to_path_buf();
        let scan_dir = config.audio_pkg_scan_dir.clone();
        let explicit = ctx.audio_explicit.then(|| ctx.audio.clone());
        spawn_blocking_traced(move || {
            audio::resolve_effective_audio(&game_dir, &scan_dir, explicit.as_ref())
                .context(LocalRead::Audio.label())
                .map_err(RunFailure::usage)
        })
    };
    LocalReads {
        ignore: ignore_read,
        blacklist: blacklist_read,
        audio: audio_read,
    }
}

/// Fetch the latest build (fatal) and the local build (best-effort) as
/// one wave. On failure the pending local reads are drained here, so no
/// read is left detached; on success they are handed back still running.
async fn fetch_builds(
    hyp: &HypClient,
    branch: &GameBranchPackage,
    latest: &str,
    local_version: &Option<String>,
    reads: LocalReads,
) -> Result<(ChunkBuild, Option<ChunkBuild>, LocalReads), RunFailure> {
    // 4. Second server wave: the latest build is fatal; the local one only
    // feeds chunk reuse (S2). A missing local version, or a server that no
    // longer serves that tag (retcode -202), just means more downloads — never
    // a wrong result. The latest call is primary, so a local-build retry
    // schedule is cancelled when the latest call fails.
    let local_build_fut = async {
        match local_version.as_deref() {
            Some(lv) => Some(hyp.chunk_build(branch, Some(lv)).await),
            None => None,
        }
    };
    let (latest_result, local_pending) =
        settle_primary(hyp.chunk_build(branch, None), local_build_fut).await;
    let latest_build = match latest_result
        .context("getBuild(latest)")
        .map_err(RunFailure::metadata)
    {
        Ok(build) => match build.tag_mismatch(latest) {
            Some(declared) => {
                drain(reads.ignore).await;
                drain(reads.blacklist).await;
                drain(reads.audio).await;
                return Err(RunFailure::metadata(anyhow::anyhow!(
                    "getBuild(latest) answered tag {declared:?}, but the branch requested {latest:?}"
                )));
            }
            None => build,
        },
        Err(failure) => {
            drain(reads.ignore).await;
            drain(reads.blacklist).await;
            drain(reads.audio).await;
            return Err(failure);
        }
    };
    let local_build = match (local_version.as_deref(), local_pending.wait().await) {
        (Some(lv), Some(Ok(b))) => {
            // A local build is only a reuse optimization. A response whose own
            // tag names a different build is not the local one, so treat it
            // like an unavailable lookup rather than failing the run.
            if let Some(declared) = b.tag_mismatch(lv) {
                tracing::warn!(
                    "local build answered tag {declared:?}, not the local version {lv:?}; full-fetch fallback"
                );
                None
            } else {
                tracing::info!("local build manifest loaded for dedup (tag={lv})");
                Some(b)
            }
        }
        (_, Some(Err(e))) => {
            tracing::warn!("local build unavailable ({e}); full-fetch fallback");
            None
        }
        _ => None,
    };
    Ok((latest_build, local_build, reads))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_origin::{Reply, TestServer};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// A `RunCtx` pointed at one loopback base, with every flag at its
    /// default so only the metadata phase is exercised.
    fn ctx(game_dir: std::path::PathBuf, base: String) -> RunCtx {
        let mut ctx = crate::test_support::ctx_default(game_dir);
        ctx.endpoints.hyp_base_override = Some(base.clone());
        ctx.endpoints.sophon_base_override = Some(base);
        ctx
    }

    /// Run `f` with a debug-level subscriber whose lines are captured.
    ///
    /// **Precondition: the caller must run on a current-thread runtime**, which
    /// is what a plain `#[tokio::test]` provides. `set_default` installs the
    /// subscriber on the calling thread only, so `f` is polled on the thread
    /// that installed it. A multi-thread runtime does not move `f` itself:
    /// `block_on` keeps polling the awaited future on the calling thread, so
    /// the lines `f` emits are captured there too. What a multi-thread runtime
    /// does move is the work `f` spawns: a task started with `tokio::spawn`
    /// runs on a worker thread that carries no subscriber, and that task's
    /// lines are silently missing from the returned text. The helper asserts
    /// the runtime flavor on every build so that misuse fails instead of
    /// returning partial logs.
    ///
    /// The blocking tasks whose lines a test asserts use `spawn_blocking_traced`,
    /// which installs the same dispatcher on the pool thread, so their lines
    /// are captured too — provided the spawn site already carries the
    /// subscriber. The helper takes the dispatcher at **spawn time**, so a
    /// `spawn_blocking_traced` call made from a spawned task captures the
    /// worker's dispatcher instead, and its blocking lines are lost the same
    /// way.
    // Thin shim over the one public implementation in `girpr_log::test_support`;
    // the precondition documented above and the buffer semantics hold there.
    async fn logs_of<F: std::future::Future>(f: F) -> (F::Output, String) {
        girpr_log::test_support::logs_of_async(f).await
    }

    const NOT_FOUND: Reply = Reply::Status("404 Not Found");

    /// Serve `getGameConfigs` and `getGameBranches` on an ephemeral loopback
    /// port; any other target is a `404`. The returned origin must be kept
    /// alive for the test: its Drop aborts the driver and the listener.
    async fn serve(config: Reply, branch: Reply) -> (TestServer, String) {
        serve_metadata(config, branch, NOT_FOUND, None).await
    }

    /// Serve the metadata targets. A `getBuild` carrying a `tag` is answered by
    /// `local` when one is given, and by `latest` otherwise.
    async fn serve_metadata(
        config: Reply,
        branch: Reply,
        latest: Reply,
        local: Option<Reply>,
    ) -> (TestServer, String) {
        let server = crate::test_origin::serve(move |target| {
            Some(if target.contains("getGameBranches") {
                branch.clone()
            } else if target.contains("getGameConfigs") {
                config.clone()
            } else if target.contains("getBuild") {
                match (&local, target.contains("tag=")) {
                    (Some(local), true) => local.clone(),
                    _ => latest.clone(),
                }
            } else {
                NOT_FOUND.clone()
            })
        })
        .await;
        let base = server.base().to_owned();
        (server, base)
    }
    /// Each local read's class table names the class its join failure takes,
    /// and `join_failure` goes through that class rather than choosing one
    /// itself.
    ///
    /// The wildcard-free `match` below is also the exhaustiveness check: a new
    /// variant makes this test stop compiling, so it cannot silently be left
    /// out of the coverage.
    #[tokio::test]
    async fn every_local_read_join_failure_keeps_its_documented_exit_class() {
        for &read in LocalRead::ALL {
            let (label, class, exit) = match read {
                LocalRead::Version => ("read local game version", ReadClass::Usage, RunExit::Usage),
                LocalRead::Ignore => (
                    "read res_category ignore list",
                    ReadClass::Metadata,
                    RunExit::Metadata,
                ),
                LocalRead::Blacklist => ("read blacklist", ReadClass::Metadata, RunExit::Metadata),
                LocalRead::Audio => ("resolve audio selection", ReadClass::Usage, RunExit::Usage),
            };
            assert_eq!(read.label(), label, "{read:?}");
            assert_eq!(read.class(), class, "{read:?}");
            assert_eq!(read.class().exit(), exit, "{read:?}");
            let failure = read.class().failure(anyhow::anyhow!("boom"));
            assert_eq!(failure.exit_code, exit, "{read:?}");
            assert!(format!("{failure:#}").contains("boom"), "{read:?}");

            // An aborted task yields a real `JoinError`, so this exercises the
            // same constructor `fetch` uses rather than only the table.
            let join = {
                let task = tokio::task::spawn(std::future::pending::<()>());
                task.abort();
                task.await.expect_err("an aborted task fails to join")
            };
            let failure = read.join_failure(join);
            assert_eq!(failure.exit_code, exit, "{read:?}: join_failure");
            let text = format!("{failure:#}");
            assert!(text.contains(label), "{read:?}: {text}");
        }
    }

    /// A panicking read keeps the payload that says why it failed: `JoinError`'s
    /// `Display` would spell it with the runtime's generic task label instead.
    #[tokio::test]
    async fn a_panicking_local_read_keeps_its_payload() {
        let task = tokio::spawn(async { panic!("local read exploded") });
        let error = task.await.expect_err("the task panicked");
        let failure = LocalRead::Version.join_failure(error);
        let text = format!("{failure:#}");
        assert!(text.contains("local read exploded"), "{text}");
        assert!(text.contains("read local game version"), "{text}");
    }

    /// A primary that settles first leaves the sibling unawaited: the caller
    /// can drop it, which is the cancellation an early return performs.
    #[tokio::test]
    async fn a_settled_primary_cancels_the_sibling_retry_schedule() {
        let dropped = Arc::new(AtomicBool::new(false));
        let attempts = Arc::new(AtomicUsize::new(0));

        struct Mark(Arc<AtomicBool>);
        impl Drop for Mark {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let mark = Mark(dropped.clone());
        let sibling = {
            let attempts = attempts.clone();
            async move {
                // Held by the future from construction, so dropping it before
                // the first poll still marks the cancellation.
                let _mark = mark;
                // The first retry's wait is instant, but the attempt after it
                // never settles. Awaiting this sibling would hang the phase.
                tokio::task::yield_now().await;
                attempts.fetch_add(1, Ordering::SeqCst);
                std::future::pending::<()>().await;
            }
        };

        let (primary, pending) = settle_primary(std::future::ready("config failed"), sibling).await;
        assert_eq!(primary, "config failed");
        drop(pending);
        assert!(
            dropped.load(Ordering::SeqCst),
            "the sibling future was dropped, not awaited"
        );
        assert!(
            attempts.load(Ordering::SeqCst) <= 1,
            "the retry schedule was not followed"
        );
    }

    /// A sibling that settles first keeps its answer, including an error, for
    /// the primary's success path.
    #[tokio::test]
    async fn a_sibling_error_is_kept_when_the_primary_succeeds() {
        let sibling = async {
            tokio::task::yield_now().await;
            Err::<(), _>("branch failed")
        };
        let primary = async {
            tokio::task::yield_now().await;
            Ok::<_, &str>("config")
        };

        let (config, pending) = settle_primary(primary, sibling).await;
        assert_eq!(config, Ok("config"));
        assert_eq!(pending.wait().await, Err("branch failed"));
    }

    /// Draining a read waits for it rather than detaching it.
    #[tokio::test]
    async fn drain_waits_for_the_read_to_finish() {
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        let read = tokio::task::spawn(async move {
            flag.store(true, Ordering::SeqCst);
        });

        drain(read).await;
        assert!(
            done.load(Ordering::SeqCst),
            "drain returns only after the read has completed"
        );
    }

    /// The config call's terminal failure is the phase's error even while the
    /// branch call is still retrying; the branch answer is never substituted.
    #[tokio::test]
    async fn a_config_failure_is_authoritative_over_a_retrying_branch() {
        let (_origin, base) = serve(
            Reply::text(r#"{"retcode":-1001,"message":"invalid params","data":null}"#),
            Reply::Status("500 Internal Server Error"),
        )
        .await;
        let dir = girpr_tempdir::TempDir::new("girpr_test_metadata", "config_failure");
        let ctx = ctx(dir.to_path_buf(), base);

        let failure = match fetch(&ctx, &dir).await {
            Ok(_) => panic!("a terminal config failure must stop the phase"),
            Err(failure) => failure,
        };
        assert_eq!(failure.exit_code, RunExit::Metadata);
        let text = format!("{:#}", failure);
        assert!(text.contains("getGameConfigs"), "{text}");
        assert!(text.contains("-1001"), "{text}");
        assert!(
            !text.contains("getGameBranches"),
            "the branch error must not replace the config one: {text}"
        );
    }

    /// The branch call's terminal error is what the phase reports when the
    /// config call succeeds.
    ///
    /// Both first-wave answers are immediate and neither is retried, so the
    /// result does not depend on which one the selector sees first: a branch
    /// error that settles early is retained, and one still running is awaited
    /// after the config answer.
    #[tokio::test]
    async fn a_branch_error_is_reported_when_the_config_call_succeeds() {
        let (_origin, base) = serve(
            Reply::text(
                r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"default_download_mode":"DOWNLOAD_MODE_CHUNK"}]}}"#,
            ),
            Reply::text(r#"{"retcode":-1001,"message":"invalid params","data":null}"#),
        )
        .await;
        let dir = girpr_tempdir::TempDir::new("girpr_test_metadata", "branch_failure");
        let ctx = ctx(dir.to_path_buf(), base);

        let failure = match fetch(&ctx, &dir).await {
            Ok(_) => panic!("a terminal branch failure must stop the phase"),
            Err(failure) => failure,
        };
        assert_eq!(failure.exit_code, RunExit::Metadata);
        let text = format!("{:#}", failure);
        assert!(text.contains("getGameBranches"), "{text}");
        assert!(text.contains("-1001"), "{text}");
        assert!(
            !text.contains("getGameConfigs"),
            "the config call succeeded, so it must not be blamed: {text}"
        );
    }

    const CHUNK_CONFIG: &str = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"game":{"id":"gopR6Cufr3","biz":"hk4e_global"},"default_download_mode":"DOWNLOAD_MODE_CHUNK"}]}}"#;
    const BRANCH: &str = r#"{"retcode":0,"message":"OK","data":{"game_branches":[{"main":{"package_id":"pkg","branch":"main","password":"","tag":"5.1.0"}}]}}"#;
    const LATEST_BUILD: &str =
        r#"{"retcode":0,"message":"OK","data":{"build_id":"b","tag":"5.1.0","manifests":[]}}"#;

    /// A response that names the biz and tag the run asked for is accepted, and
    /// its identity reaches the caller unchanged.
    #[tokio::test]
    async fn matching_biz_and_tag_are_accepted() {
        let (_origin, base) = serve_metadata(
            Reply::text(CHUNK_CONFIG),
            Reply::text(BRANCH),
            Reply::text(LATEST_BUILD),
            None,
        )
        .await;
        let dir = girpr_tempdir::TempDir::new("girpr_test_metadata", "identity_match");
        let ctx = ctx(dir.to_path_buf(), base);

        let meta = fetch(&ctx, &dir)
            .await
            .expect("a matching identity is accepted");
        assert_eq!(meta.latest, "5.1.0");
        assert_eq!(meta.latest_build.tag, "5.1.0");
    }

    /// A config response for another business is metadata, not a run to
    /// continue with: its paths and download mode belong to a different game.
    #[tokio::test]
    async fn a_config_response_for_another_biz_is_refused_as_metadata() {
        const WRONG_BIZ: &str = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"game":{"id":"1Z8W5NHUQb","biz":"hk4e_cn"},"default_download_mode":"DOWNLOAD_MODE_CHUNK"}]}}"#;
        let (_origin, base) = serve_metadata(
            Reply::text(WRONG_BIZ),
            Reply::text(BRANCH),
            Reply::text(LATEST_BUILD),
            None,
        )
        .await;
        let dir = girpr_tempdir::TempDir::new("girpr_test_metadata", "wrong_biz");
        let ctx = ctx(dir.to_path_buf(), base);

        let failure = fetch(&ctx, &dir)
            .await
            .err()
            .expect("a response for another biz must be refused");
        assert_eq!(failure.exit_code, RunExit::Metadata);
        let text = format!("{:#}", failure);
        for needle in ["getGameConfigs", "hk4e_cn", "hk4e_global"] {
            assert!(
                text.contains(needle),
                "the refusal must name {needle}: {text}"
            );
        }
    }

    /// A response for another game is refused as metadata even when the
    /// download mode it names is one this tool would refuse: identity is
    /// checked first, because none of the other game's fields — including its
    /// mode — can be trusted.
    #[tokio::test]
    async fn a_wrong_biz_response_is_refused_before_its_download_mode() {
        const WRONG_BIZ_FILE_MODE: &str = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"game":{"id":"1Z8W5NHUQb","biz":"hk4e_cn"},"default_download_mode":"DOWNLOAD_MODE_FILE"}]}}"#;
        let (_origin, base) = serve_metadata(
            Reply::text(WRONG_BIZ_FILE_MODE),
            Reply::text(BRANCH),
            Reply::text(LATEST_BUILD),
            None,
        )
        .await;
        let dir = girpr_tempdir::TempDir::new("girpr_test_metadata", "wrong_biz_file_mode");
        let ctx = ctx(dir.to_path_buf(), base);

        let failure = fetch(&ctx, &dir)
            .await
            .err()
            .expect("a response for another biz must be refused");
        assert_eq!(failure.exit_code, RunExit::Metadata);
        let text = format!("{:#}", failure);
        assert!(text.contains("hk4e_cn"), "{text}");
        assert!(text.contains("hk4e_global"), "{text}");
        assert!(
            !text.contains("not chunk mode"),
            "the identity refusal must not be replaced by the mode one: {text}"
        );
    }

    /// The latest build's own tag is a second identity check: a build served
    /// for a different version than the branch resolved is metadata.
    #[tokio::test]
    async fn a_latest_build_for_another_tag_is_refused_as_metadata() {
        const WRONG_BUILD: &str =
            r#"{"retcode":0,"message":"OK","data":{"build_id":"b","tag":"5.0.0","manifests":[]}}"#;
        let (_origin, base) = serve_metadata(
            Reply::text(CHUNK_CONFIG),
            Reply::text(BRANCH),
            Reply::text(WRONG_BUILD),
            None,
        )
        .await;
        let dir = girpr_tempdir::TempDir::new("girpr_test_metadata", "wrong_latest_tag");
        let ctx = ctx(dir.to_path_buf(), base);

        let failure = fetch(&ctx, &dir)
            .await
            .err()
            .expect("a build for another tag must be refused");
        assert_eq!(failure.exit_code, RunExit::Metadata);
        let text = format!("{:#}", failure);
        for needle in ["getBuild(latest)", "5.0.0", "5.1.0"] {
            assert!(
                text.contains(needle),
                "the refusal must name {needle}: {text}"
            );
        }
    }

    /// Absent identity fields are not disagreements: a config with no `game`,
    /// a config whose `game.biz` is empty, and a build with no `tag` are
    /// accepted.
    #[tokio::test]
    async fn absent_biz_and_tag_are_tolerated() {
        const CONFIG_WITHOUT_GAME: &str = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"default_download_mode":"DOWNLOAD_MODE_CHUNK"}]}}"#;
        const BUILD_WITHOUT_TAG: &str =
            r#"{"retcode":0,"message":"OK","data":{"build_id":"b","manifests":[]}}"#;
        let (_origin, base) = serve_metadata(
            Reply::text(CONFIG_WITHOUT_GAME),
            Reply::text(BRANCH),
            Reply::text(BUILD_WITHOUT_TAG),
            None,
        )
        .await;
        let dir = girpr_tempdir::TempDir::new("girpr_test_metadata", "identity_absent");
        let absent_ctx = ctx(dir.to_path_buf(), base);

        let meta = fetch(&absent_ctx, &dir)
            .await
            .expect("an absent identity has nothing to check");
        assert_eq!(meta.latest_build.tag, "");

        // A present but empty `game.biz` is the same absence wearing a
        // field: it declares no identity, so it is accepted like a missing
        // `game`, where a present different biz (above) is refused.
        const CONFIG_WITH_EMPTY_BIZ: &str = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"game":{"id":"gopR6Cufr3","biz":""},"default_download_mode":"DOWNLOAD_MODE_CHUNK"}]}}"#;
        let (_origin, base) = serve_metadata(
            Reply::text(CONFIG_WITH_EMPTY_BIZ),
            Reply::text(BRANCH),
            Reply::text(LATEST_BUILD),
            None,
        )
        .await;
        let empty_biz_ctx = ctx(dir.to_path_buf(), base);
        let meta = fetch(&empty_biz_ctx, &dir)
            .await
            .expect("an empty biz declares no identity to disagree with");
        assert_eq!(meta.latest, "5.1.0");
        assert_eq!(meta.latest_build.tag, "5.1.0");
    }

    /// The local build is only a reuse optimization, so a tag mismatch degrades
    /// to the full-fetch fallback instead of failing the run; a matching tag is
    /// still kept.
    #[tokio::test]
    async fn a_local_build_tag_mismatch_degrades_to_the_fallback() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_metadata", "local_tag_mismatch");
        std::fs::write(dir.join("config.ini"), "[General]\ngame_version=5.0.0\n")
            .expect("write config.ini");

        const LOCAL_FOR_ANOTHER_TAG: &str = r#"{"retcode":0,"message":"OK","data":{"build_id":"old","tag":"4.9.0","manifests":[]}}"#;
        let (_origin, base) = serve_metadata(
            Reply::text(CHUNK_CONFIG),
            Reply::text(BRANCH),
            Reply::text(LATEST_BUILD),
            Some(Reply::text(LOCAL_FOR_ANOTHER_TAG)),
        )
        .await;
        let ref_ctx = ctx(dir.to_path_buf(), base);

        let (fetched, logs) = logs_of(fetch(&ref_ctx, &dir)).await;
        let meta = fetched.expect("a local build mismatch is not fatal");
        assert!(
            meta.local_build.is_none(),
            "a build for another tag must not be used as the local one"
        );
        assert!(
            logs.contains(
                r#"local build answered tag "4.9.0", not the local version "5.0.0"; full-fetch fallback"#
            ),
            "the fallback warning names both tags: {logs}"
        );
        assert!(
            logs.contains("no audio scan file; defaulting to"),
            "a line emitted by the blocking audio read is captured: {logs}"
        );

        const LOCAL_BUILD: &str = r#"{"retcode":0,"message":"OK","data":{"build_id":"old","tag":"5.0.0","manifests":[]}}"#;
        let (_origin, base) = serve_metadata(
            Reply::text(CHUNK_CONFIG),
            Reply::text(BRANCH),
            Reply::text(LATEST_BUILD),
            Some(Reply::text(LOCAL_BUILD)),
        )
        .await;
        let second_ctx = ctx(dir.to_path_buf(), base);

        let meta = fetch(&second_ctx, &dir)
            .await
            .expect("a matching local build is kept");
        assert_eq!(meta.local_build.expect("local build").tag, "5.0.0");
    }
}
