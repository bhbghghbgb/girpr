//! Fetch the patch-build delete lists a repair plan can sweep.
//!
//! NOTE(starward-parity): Starward reads `delete_tags` only for the version it
//! is upgrading *from* (`DeleteTags.FirstOrDefault(x => x.Tag == localVersion)`),
//! but girpr's repair path is version-agnostic: it has no reliable local version
//! to key on, and the live patch build carries several tags. The settled repair
//! policy is therefore to **union all tags across all selected manifests** and
//! let the plan's live-manifest cross-check decide what is safe to delete.
//! `--update` is the one version-keyed caller: its run knows the local tag
//! under trust, so it asks for that tag's first entry per manifest
//! ([`fetch_patch_deletes_for_tag_with_identity`]) instead of the union. The
//! settled policy and its user-visible contract are documented in
//! `docs/girpr/machine-contracts.md`, under the `SUMMARY` /
//! `deleted_extra_bytes` contract (record stream).
//!
//! Nothing here deletes anything: this module only turns a live `getPatchBuild`
//! answer into a deduplicated list of clean relative paths. The product session
//! wraps the call as best-effort, so failures are returned as `Err` rather than
//! swallowed or turned into an empty success.
//!
//! Starward parity at `reference-projects/Starward`
//! @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`: the
//! `DeleteTags.FirstOrDefault(x => x.Tag == version)` branch of
//! `GameResourceService.GetSophonPatchItemsAsync` (lines 245-272 of
//! `src/Starward.GameInstall/GameResourceService.cs`; the delete-tag pick is
//! line 264, the per-file diff pick line 258).
//! `docs/girpr/repair-findings-and-verdict.md` §1 owns that filtering claim.

use std::collections::HashSet;

use anyhow::{Context, Result};
use futures_util::StreamExt;
use futures_util::stream::FuturesOrdered;
use girpr_audio_language::AudioCode;
use girpr_proto::{SophonPatchDeleteTag, SophonPatchManifest};
use prost::Message;

use crate::budget::{Budgeted, ManifestBudget, ManifestPriority};
use crate::hyp::{
    GameBranchCategory, GameBranchPackage, HypClient, ManifestUrl, PatchBuild, PatchBuildIdentity,
};
use crate::retry::BackoffPolicy;
use crate::sophon::filter::select_patch_manifests;
use crate::sophon::stream::{
    ensure_patch_manifest_decoded_counts, ensure_patch_manifest_entry_counts, fetch_verified_blob,
};

/// The union of every path under `delete_tags -> delete_collection ->
/// delete_files` in the patch build's selected manifests.
///
/// Selection is the same rule repair uses for chunk manifests: the
/// package's categories (heuristic fallback when it carries none), minus
/// the `res_category_dir` ignores. Selected audio is fetched even
/// though today's live audio manifests carry no delete tags — the union must
/// keep working when they start carrying some.
///
/// Paths are normalised once, here, with [`girpr_util_path::clean_rel`], so the
/// caller can compare and delete the exact spelling it was given. A path that
/// is not a plain relative path is warned about and dropped: this is a delete
/// sink, so no spelling that could escape the install root is ever handed on.
/// Duplicate paths (within a tag, across tags, or across manifests) are dropped
/// after the first sighting, preserving first-seen order.
pub async fn fetch_patch_deletes(
    hyp: &HypClient,
    backoff: &BackoffPolicy,
    pkg: &GameBranchPackage,
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
    budget: &ManifestBudget,
) -> Result<Vec<String>> {
    let (entries, _identity) =
        manifests_from_build_call(hyp, backoff, pkg, audio_langs, ignore, budget).await?;
    Ok(deletes_from_manifests(&entries, all_delete_tags))
}

/// The same fetch, but also returns the identity carried by the *same*
/// `getPatchBuild` response — `build_id`, `patch_id` and `tag`.
///
/// This is the variant the fast-resume target check needs. It deliberately
/// makes **one** request: the identity is read off the response [`fetch_patch_deletes`]
/// already fetches, never from a second round-trip. The existing wrapper stays
/// intact for callers that only want the delete list.
pub async fn fetch_patch_deletes_with_identity(
    hyp: &HypClient,
    backoff: &BackoffPolicy,
    pkg: &GameBranchPackage,
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
    budget: &ManifestBudget,
) -> Result<(Vec<String>, PatchBuildIdentity)> {
    let (entries, identity) =
        manifests_from_build_call(hyp, backoff, pkg, audio_langs, ignore, budget).await?;
    Ok((deletes_from_manifests(&entries, all_delete_tags), identity))
}

/// The decoded patch manifests themselves, in selection order, with the
/// identity carried by the same `getPatchBuild` response.
///
/// This is the fetch the plan phase derives patch candidates from: one
/// `getPatchBuild` request and one blob per selected manifest, exactly
/// the round-trips the deletes fetch already makes — never a second one.
/// Each entry carries its manifest's `diff_download` descriptor (the
/// bundle address and its compression/encryption declarations) beside
/// the decoded manifest, so the caller can address patch bundles and
/// fill per-candidate gates without re-reading the build. The descriptor
/// names where bundle objects live; it is **not** a manifest-blob source
/// and is never fetched here — manifests still come from
/// `manifest_download` only.
pub async fn fetch_patch_manifests(
    hyp: &HypClient,
    backoff: &BackoffPolicy,
    pkg: &GameBranchPackage,
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
    budget: &ManifestBudget,
) -> Result<(Vec<FetchedPatchManifest>, PatchBuildIdentity)> {
    manifests_from_build_call(hyp, backoff, pkg, audio_langs, ignore, budget).await
}

/// One decoded patch manifest with the descriptor that addresses its
/// diff bundles.
#[derive(Debug, Clone)]
pub struct FetchedPatchManifest {
    /// The manifest blob's id, carried for diagnostics (the delete-sink
    /// warning names the manifest a path came from).
    pub manifest_id: String,
    /// The manifest's `diff_download` descriptor: bundle objects are
    /// addressed as `url_prefix` + a diff file's id under it, and the
    /// descriptor's compression/encryption declarations gate the patch
    /// build at the plan boundary.
    pub diff_download: ManifestUrl,
    /// The decoded patch manifest.
    pub manifest: SophonPatchManifest,
}

/// One `getPatchBuild` request, decoded: the selected manifests in
/// selection order plus the response's identity. Every public fetch in
/// this module is this call plus a derivation, so no caller ever pays a
/// second round-trip for the same build.
async fn manifests_from_build_call(
    hyp: &HypClient,
    backoff: &BackoffPolicy,
    pkg: &GameBranchPackage,
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
    budget: &ManifestBudget,
) -> Result<(Vec<FetchedPatchManifest>, PatchBuildIdentity)> {
    let build = hyp.get_patch_build(pkg).await?;
    let identity = PatchBuildIdentity::from(&build);
    let entries = manifests_from_build(
        hyp.http(),
        build,
        &pkg.categories,
        &pkg.tag,
        backoff,
        audio_langs,
        ignore,
        budget,
    )
    .await?;
    Ok((entries, identity))
}

/// The tag-keyed variant `--update` uses: only the **first** `delete_tags`
/// entry whose `tag` equals the local version, per selected manifest
/// (Starward's `FirstOrDefault` shape), instead of repair's union over
/// every tag. Same one `getPatchBuild` request, same selection, budget,
/// clean-rel and first-seen dedup as [`fetch_patch_deletes_with_identity`];
/// the identity return is the same response's, unchanged.
pub async fn fetch_patch_deletes_for_tag_with_identity(
    hyp: &HypClient,
    backoff: &BackoffPolicy,
    pkg: &GameBranchPackage,
    tag: &str,
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
    budget: &ManifestBudget,
) -> Result<(Vec<String>, PatchBuildIdentity)> {
    let (entries, identity) =
        manifests_from_build_call(hyp, backoff, pkg, audio_langs, ignore, budget).await?;
    let deletes = deletes_from_manifests(&entries, |tags| first_delete_tag(tags, tag));
    Ok((deletes, identity))
}

/// Repair's selector: every delete-tag entry in the manifest, in order.
fn all_delete_tags(tags: &[SophonPatchDeleteTag]) -> Vec<&SophonPatchDeleteTag> {
    tags.iter().collect()
}

/// `--update`'s selector: the first delete-tag entry *tagged `wanted`*,
/// or none — a later entry repeating the same tag never contributes,
/// exactly as the from-version lookup it mirrors behaves.
fn first_delete_tag<'a>(
    tags: &'a [SophonPatchDeleteTag],
    wanted: &str,
) -> Vec<&'a SophonPatchDeleteTag> {
    tags.iter()
        .find(|tag| tag.tag == wanted)
        .into_iter()
        .collect()
}

/// The delete-list half of the fetch, over already-decoded manifests.
/// `select` decides which of a manifest's delete-tag entries contribute:
/// repair's union-all selector, or `--update`'s first-entry-for-a-tag one.
/// Clean-rel, dedup and first-seen order are shared by both.
fn deletes_from_manifests(
    entries: &[FetchedPatchManifest],
    select: impl Fn(&[SophonPatchDeleteTag]) -> Vec<&SophonPatchDeleteTag>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for entry in entries {
        for tag in select(&entry.manifest.delete_tags) {
            let Some(collection) = &tag.delete_collection else {
                continue;
            };
            for file in &collection.delete_files {
                let path = match girpr_util_path::clean_rel(&file.file) {
                    Ok(path) => path,
                    Err(e) => {
                        // A delete sink must never follow an escape. Keep the
                        // rest of the list rather than failing the whole sweep.
                        tracing::warn!(
                            manifest = %entry.manifest_id,
                            tag = %tag.tag,
                            path = %file.file,
                            error = %e,
                            "skip a patch delete path that is not a plain relative path"
                        );
                        continue;
                    }
                };
                if seen.insert(path.clone()) {
                    out.push(path);
                }
            }
        }
    }
    out
}

/// The delete list over already-fetched manifests, for callers that
/// fetched the manifests themselves ([`fetch_patch_manifests`]) and so
/// already hold the entries: `only_tag` selects `--update`'s
/// first-entry-for-a-tag rule, `None` repair's union-all — the same
/// derivations the `fetch_patch_deletes*` wrappers apply, over the same
/// manifests, so a caller deriving both deletes and patch candidates
/// from one fetch gets byte-identical deletes to the deletes fetch.
pub fn patch_deletes_from_manifests(
    entries: &[FetchedPatchManifest],
    only_tag: Option<&str>,
) -> Vec<String> {
    match only_tag {
        Some(tag) => deletes_from_manifests(entries, |tags| first_delete_tag(tags, tag)),
        None => deletes_from_manifests(entries, all_delete_tags),
    }
}

/// The fetch half, working on an already-fetched build: select the
/// manifests and decode each selected blob, in selection order, carrying
/// its `diff_download` descriptor beside the decoded body. Selection,
/// budget charging and failure short-circuit are exactly the deletes
/// fetch's — the delete lists are a pure derivation over the result.
#[allow(clippy::too_many_arguments)] // the fetch inputs plus categories and the branch tag
async fn manifests_from_build(
    client: reqwest::Client,
    build: PatchBuild,
    categories: &[GameBranchCategory],
    pkg_tag: &str,
    backoff: &BackoffPolicy,
    audio_langs: &HashSet<AudioCode>,
    ignore: &HashSet<String>,
    budget: &ManifestBudget,
) -> Result<Vec<FetchedPatchManifest>> {
    // A present-but-faulty category payload is an error here; the
    // plan-phase caller keeps its best-effort swallow (warn + no deletes),
    // so this never becomes a hard run failure from the patch side.
    let selected = select_patch_manifests(&build, categories, audio_langs, ignore)
        .with_context(|| format!("patch manifest selection for branch tag {pkg_tag:?}"))?;
    // Each blob charges a best-effort slot in the run-wide budget. The pool is
    // reserved away from the required branches, so a large patch build can
    // never hold up the latest or persistent manifests.
    let mut results = selected
        .iter()
        .map(|meta| {
            let budget = budget.clone();
            let client = client.clone();
            let bytes = meta.manifest.uncompressed_size.clamp(0, 64 << 20) as usize;
            Box::pin(async move {
                let slot = budget.acquire(ManifestPriority::BestEffort, bytes).await;
                // Only `manifest_download` is a source of blobs. `diff_download`
                // names the patch bundle, which is empty of chunk/manifest URLs
                // in live patch builds — joining the id there would 404 every
                // time.
                let parsed = fetch_verified_blob(
                    &client,
                    backoff,
                    meta.manifest_download.url_prefix.as_str(),
                    meta.manifest.id.as_str(),
                    meta.manifest.checksum.as_str(),
                    meta.manifest.uncompressed_size,
                    |bytes, _attempt| {
                        // The same entry-count bound as the chunk manifest,
                        // counted on the wire before decoding allocates a
                        // struct per entry (see the stream module).
                        ensure_patch_manifest_entry_counts(bytes)?;
                        let parsed = SophonPatchManifest::decode(bytes)
                            .context("protobuf decode patch manifest")?;
                        ensure_patch_manifest_decoded_counts(&parsed)?;
                        Ok(parsed)
                    },
                )
                .await?;
                // The permit travels with the decoded body until the consumer
                // takes it in selection order below, so a body completed
                // behind a slow earlier manifest stays charged to the budget
                // instead of freeing its slot for a further fetch.
                Ok::<_, anyhow::Error>(Budgeted::new(parsed, slot))
            })
        })
        .collect::<FuturesOrdered<_>>();

    let mut out: Vec<FetchedPatchManifest> = Vec::new();
    let mut next = 0;
    // `FuturesOrdered` restores selection order even though the GETs overlap,
    // so the entries (and the delete derivations over them) follow exactly
    // the order the sequential loop emitted them. A taken result keeps the
    // permit it carried until this loop consumes it here, so a sibling
    // buffered behind a slow earlier manifest holds its budget slot until
    // this loop reaches it. Returning on the first failure cancels the
    // fetches that have not settled yet.
    while let Some(parsed) = results.next().await {
        let meta = selected[next];
        next += 1;
        let parsed = parsed?;
        out.push(FetchedPatchManifest {
            manifest_id: meta.manifest.id.clone(),
            diff_download: meta.diff_download.clone(),
            manifest: parsed.into_inner(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)] // test fixtures panic on broken setup

    use super::*;
    use crate::hyp::GameBranchPackage;
    use crate::sophon::stream::join_url;
    use axum::Router;
    use axum::extract::{Request, State};
    use axum::http::StatusCode;
    use axum::response::{IntoResponse, Response};
    use girpr_loopback_mock::{Reply, ScriptedServer};
    use girpr_model::region::Region as Biz;
    use girpr_test_http::InFlight;
    use std::future::Future;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::{Duration, Instant};

    /// A zstd patch-manifest blob, its descriptor checksum (MD5 of the
    /// **decompressed** bytes) and the decompressed length for the size hint.
    fn blob(tags: Vec<girpr_proto::SophonPatchDeleteTag>) -> (Vec<u8>, String, usize) {
        let manifest = SophonPatchManifest {
            patch_files: Vec::new(),
            delete_tags: tags,
            patch_mode: 0,
        };
        let mut raw = Vec::new();
        manifest.encode(&mut raw).expect("encode patch manifest");
        (
            zstd::encode_all(raw.as_slice(), 1).expect("zstd"),
            girpr_util_hash::md5::md5_digest(&raw).to_hex(),
            raw.len(),
        )
    }

    fn tag(name: &str, files: &[&str]) -> girpr_proto::SophonPatchDeleteTag {
        girpr_proto::SophonPatchDeleteTag {
            tag: name.to_string(),
            delete_collection: Some(girpr_proto::SophonPatchDeleteFileCollection {
                delete_files: files
                    .iter()
                    .map(|file| girpr_proto::SophonPatchDeleteFile {
                        file: (*file).to_string(),
                        size: 0,
                        md5: String::new(),
                    })
                    .collect(),
            }),
        }
    }

    /// A descriptor with string sizes, as the live `getPatchBuild` body has.
    /// `diff_prefix` is a trap: the fetch must use `manifest_download` instead.
    fn descriptor(
        field: &str,
        id: &str,
        checksum: &str,
        raw_len: usize,
        prefix: &str,
        diff_prefix: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "category_id": field,
            "category_name": field,
            "matching_field": field,
            "manifest": {
                "id": id,
                "checksum": checksum,
                "compressed_size": "123",
                "uncompressed_size": raw_len.to_string(),
            },
            "diff_download": { "url_prefix": diff_prefix, "url_suffix": "" },
            "manifest_download": { "url_prefix": prefix, "url_suffix": "" },
        })
    }

    fn json_reply(manifests: serde_json::Value) -> String {
        serde_json::json!({
            "retcode": 0,
            "message": "OK",
            "data": {
                "build_id": "b",
                "patch_id": "p",
                "tag": "7.2.0",
                "manifests": manifests,
            },
        })
        .to_string()
    }

    fn server(replies: Vec<Reply>) -> ScriptedServer {
        ScriptedServer::start(replies)
    }

    fn build_server(manifests: serde_json::Value) -> ScriptedServer {
        server(vec![Reply::new(200, json_reply(manifests))])
    }

    fn client_for(base: &str) -> HypClient {
        HypClient::new_with_bases(
            Biz::Hk4eGlobal,
            base.to_string(),
            base.to_string(),
            BackoffPolicy::none(),
        )
        .expect("loopback client")
    }

    fn pkg() -> GameBranchPackage {
        GameBranchPackage {
            package_id: "pkg".into(),
            branch: "main".into(),
            password: "pw".into(),
            tag: "7.2.0".into(),
            diff_tags: vec!["7.1.0".into(), "7.0.0".into()],
            // Empty: these fixtures exercise the fallback selection rule.
            categories: vec![],
        }
    }

    /// A WARN-only subscriber. Capturing logs needs no new dependency: the
    /// delete-sink warning is the only line this test cares about.
    #[derive(Clone, Default)]
    struct WarnCapture(Arc<Mutex<Vec<String>>>);

    impl tracing::Subscriber for WarnCapture {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.level() <= &tracing::Level::WARN
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::Id {
            tracing::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut fields = Fields(Vec::new());
            event.record(&mut fields);
            if event.metadata().level() == &tracing::Level::WARN {
                self.0.lock().expect("lock").push(fields.0.join(" "));
            }
        }
        fn enter(&self, _: &tracing::Id) {}
        fn exit(&self, _: &tracing::Id) {}
    }

    struct Fields(Vec<String>);
    impl tracing::field::Visit for Fields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.push(format!("{}={value:?}", field.name()));
        }
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            self.0.push(format!("{}={value}", field.name()));
        }
    }

    /// Install `warnings` as the thread default with the two defenses against
    /// `tracing`'s process-global interest cache. `tracing` caches a callsite's
    /// interest the first time it is reached; a sibling test that reaches the
    /// delete-sink `warn!` with no subscriber active caches it as `never()` and
    /// this scoped subscriber then never sees the line. Keeping two registered
    /// (but never installed) level-enabling dispatchers makes registration
    /// consult the registry instead of the emitting thread's default, and a
    /// rebuild heals callsites registered before this subscriber was installed.
    /// This mirrors `girpr_log::test_support::keep_callsites_interested`, the
    /// canonical entry for the mechanism, issue links and locked-version status.
    /// It can go away once a fixed `tracing-core` is upgraded here.
    fn install_warn_capture(warnings: &WarnCapture) -> tracing::subscriber::DefaultGuard {
        static KEEPERS: std::sync::OnceLock<(
            tracing::dispatcher::Dispatch,
            tracing::dispatcher::Dispatch,
        )> = std::sync::OnceLock::new();
        KEEPERS.get_or_init(|| {
            (
                tracing::dispatcher::Dispatch::new(WarnCapture::default()),
                tracing::dispatcher::Dispatch::new(WarnCapture::default()),
            )
        });
        let guard = tracing::subscriber::set_default(warnings.clone());
        // Recompute cached interest while this subscriber is the thread
        // default, healing callsites a sibling registered under `NoSubscriber`.
        tracing::callsite::rebuild_interest_cache();
        guard
    }

    /// Two selected manifests, two tags in the first, one in the second:
    /// union-all wins over version keying, duplicates are dropped in first-seen
    /// order, `./a//b` normalises to `a/b`, and an escaping path is warned and
    /// dropped. The journals also pin that only `manifest_download` is used:
    /// the `diff_download` trap server sees no request at all.
    #[tokio::test]
    async fn patch_deletes_union_all_tags_and_manifests_in_first_seen_order() {
        let (game, game_md5, game_len) = blob(vec![
            tag("7.1.0", &["./a//b", "old/a.dat", "shared.dat"]),
            tag("7.0.0", &["shared.dat", "old/b.dat"]),
        ]);
        let (audio, audio_md5, audio_len) = blob(vec![tag(
            "7.1.0",
            &["en-us/old.dat", "../escape.dat", "a//b"],
        )]);
        // The blob server is started first so its URI can go into the build
        // reply. Routes, not reply order, select the bodies: the fetches now
        // overlap, so arrival order is the network's business.
        let blobs = ScriptedServer::start_routed(vec![
            ("/manifests/m_game", Reply::new(200, game)),
            ("/manifests/m_en", Reply::new(200, audio)),
        ]);
        let diffs = server(vec![Reply::new(500, "diff bundle trap")]);
        let prefix = format!("{}/manifests", blobs.uri());
        let diff_prefix = format!("{}/diffs", diffs.uri());
        // The uppercase checksum pins the case-insensitive MD5 match.
        let build = build_server(serde_json::json!([
            descriptor(
                "game",
                "m_game",
                &game_md5.to_uppercase(),
                game_len,
                &prefix,
                &diff_prefix
            ),
            descriptor(
                "en-us",
                "m_en",
                &audio_md5,
                audio_len,
                &prefix,
                &diff_prefix
            ),
            // Unselected audio, the ignored res field and the audio heuristic
            // field must never be fetched.
            descriptor("ja-jp", "m_ja", "0", 0, &prefix, &diff_prefix),
            descriptor("mini-zh-cn", "m_mini", "0", 0, &prefix, &diff_prefix),
            descriptor("10302", "m_res", "0", 0, &prefix, &diff_prefix),
        ]));

        let warnings = WarnCapture::default();
        let guard = install_warn_capture(&warnings);
        let got = fetch_patch_deletes(
            &client_for(&build.uri()),
            &BackoffPolicy::none(),
            &pkg(),
            &[AudioCode::EN_US].into_iter().collect(),
            &["10302".to_string()].into_iter().collect(),
            &ManifestBudget::new(),
        )
        .await
        .expect("the build and both manifests are served");
        drop(guard);

        assert_eq!(
            got,
            vec![
                "a/b",
                "old/a.dat",
                "shared.dat",
                "old/b.dat",
                "en-us/old.dat"
            ],
            "all tags and selected manifests, deduplicated and cleaned"
        );
        let lines = warnings.0.lock().expect("lock");
        assert!(
            lines
                .iter()
                .any(|line| line.contains("not a plain relative path")
                    && line.contains("../escape.dat")),
            "an escaping delete path must be warned about: {lines:?}"
        );
        drop(lines);

        assert_eq!(build.requests().len(), 1, "one getPatchBuild POST");
        assert_eq!(build.requests()[0].method, "POST");
        assert!(build.requests()[0].target.starts_with("/getPatchBuild?"));
        let requests = blobs.requests();
        assert_eq!(requests.len(), 2, "only the two selected blobs are fetched");
        let mut targets = requests
            .iter()
            .map(|r| r.target.as_str())
            .collect::<Vec<_>>();
        targets.sort_unstable();
        assert_eq!(
            targets,
            ["/manifests/m_en", "/manifests/m_game"],
            "both selected manifests are fetched, whichever arrives first"
        );
        assert_eq!(
            diffs.requests().len(),
            0,
            "diff_download is not a blob source"
        );
    }

    /// A fresh `warn!` at its own source location, so no other test in this
    /// binary can have registered the callsite before the regression runs.
    #[inline(never)]
    fn emit_sibling_registered_marker(marker: &str) {
        tracing::warn!("{marker}");
    }

    /// Deterministic regression for the log-capture flake. A scoped subscriber
    /// installed with a bare `set_default` drops a WARN whose callsite a
    /// subscriber-less sibling thread registered *after* the Dispatch existed:
    /// `tracing` caches that fresh callsite as `Interest::never()` while the
    /// scoped subscriber is the only registered dispatcher, so emitting it on
    /// this thread is silently lost. The fix must keep such callsites
    /// interested (kept dispatchers + a rebuild) and make the line observable.
    #[tokio::test]
    async fn scoped_warn_capture_sees_a_callsite_registered_by_a_sibling_thread() {
        const MARKER: &str = "sibling-registered-patch-deletes-warn-marker";

        let warnings = WarnCapture::default();
        let guard = install_warn_capture(&warnings);
        // Register the callsite from a thread with no subscriber, after the
        // capture dispatcher exists. No new Dispatch is built after this, so
        // nothing heals the cached interest.
        std::thread::scope(|scope| {
            scope.spawn(|| emit_sibling_registered_marker(MARKER));
        });
        emit_sibling_registered_marker(MARKER);
        drop(guard);

        let lines = warnings.0.lock().expect("lock");
        assert!(
            lines.iter().any(|line| line.contains(MARKER)),
            "the scoped subscriber must capture a callsite a sibling thread registered without one: {lines:?}"
        );
    }

    /// A wrong descriptor checksum is retried like any other manifest blob and
    /// finally reported, rather than yielding a partial delete list.
    #[tokio::test]
    async fn wrong_patch_checksum_is_retried_and_refused() {
        let (body, _good, len) = blob(vec![tag("7.1.0", &["old.dat"])]);
        let blobs = server(vec![Reply::new(200, body)]);
        let build = build_server(serde_json::json!([descriptor(
            "game",
            "m_game",
            "00000000000000000000000000000000",
            len,
            &format!("{}/m", blobs.uri()),
            ""
        ),]));
        let err = fetch_patch_deletes(
            &client_for(&build.uri()),
            &BackoffPolicy::none(),
            &pkg(),
            &HashSet::new(),
            &HashSet::new(),
            &ManifestBudget::new(),
        )
        .await
        .expect_err("a wrong checksum must never yield deletes");
        assert_eq!(build.requests().len(), 1, "the build is fetched once");
        assert_eq!(blobs.requests().len(), 5, "the bad blob gets five tries");
        let chain = format!("{err:#}");
        assert!(chain.contains("checksum mismatch"), "{chain}");
        assert!(chain.contains("after 5 attempts"), "{chain}");
    }

    /// Bad zstd and bad protobuf are errors, not panics. Each descriptor's
    /// checksum is of the bytes actually served, so the failure is in the
    /// decode rather than in the digest gate.
    #[tokio::test]
    async fn bad_zstd_and_bad_protobuf_are_errors_not_panics() {
        let bad_frame = b"not a zstd frame".to_vec();
        let bad_message = b"\x0f".to_vec(); // invalid wire type 7
        let framed_message = zstd::encode_all(bad_message.as_slice(), 1).expect("zstd");
        // The served body, the bytes the descriptor checksums, the cause each
        // case must report, the requests it takes, and whether the retry loop
        // adds its exhaustion tail. Bad zstd is a failure of an unverified
        // body and may be transient; a checksum-correct body with a bad
        // protobuf is deterministic and stops at the first request.
        for (body, raw, cause, hits, exhausted) in [
            (bad_frame.clone(), bad_frame, "zstd", 5, true),
            (
                framed_message,
                bad_message,
                "protobuf decode patch manifest",
                1,
                false,
            ),
        ] {
            let checksum = girpr_util_hash::md5::md5_digest(&raw).to_hex();
            let blobs = server(vec![Reply::new(200, body.clone())]);
            let build = build_server(serde_json::json!([descriptor(
                "game",
                "m_game",
                &checksum,
                raw.len(),
                &format!("{}/m", blobs.uri()),
                ""
            ),]));
            let err = fetch_patch_deletes(
                &client_for(&build.uri()),
                &BackoffPolicy::none(),
                &pkg(),
                &HashSet::new(),
                &HashSet::new(),
                &ManifestBudget::new(),
            )
            .await
            .expect_err("a bad blob cannot be decoded");
            let chain = format!("{err:#}");
            assert!(
                chain.contains(cause),
                "the decode is the reported cause: {chain}"
            );
            if exhausted {
                assert!(chain.contains("after 5 attempts"), "{chain}");
            } else {
                assert!(
                    !chain.contains("after 5 attempts"),
                    "a fatal answer must not be dressed up as exhaustion: {chain}"
                );
            }
            assert_eq!(blobs.requests().len(), hits);
        }
    }

    /// No manifests, or no delete tags, is an empty success: the caller need
    /// not special-case a build that has nothing to sweep.
    #[tokio::test]
    async fn empty_build_and_empty_delete_tags_are_empty_successes() {
        let build = build_server(serde_json::json!([]));
        let empty = fetch_patch_deletes(
            &client_for(&build.uri()),
            &BackoffPolicy::none(),
            &pkg(),
            &HashSet::new(),
            &HashSet::new(),
            &ManifestBudget::new(),
        )
        .await
        .expect("an empty build is a success");
        assert!(empty.is_empty());
        assert_eq!(build.requests().len(), 1, "no blob was requested");

        let (body, checksum, len) = blob(Vec::new());
        let blobs = server(vec![Reply::new(200, body)]);
        let build = build_server(serde_json::json!([descriptor(
            "game",
            "m_game",
            &checksum,
            len,
            &format!("{}/m", blobs.uri()),
            ""
        ),]));
        let empty = fetch_patch_deletes(
            &client_for(&build.uri()),
            &BackoffPolicy::none(),
            &pkg(),
            &HashSet::new(),
            &HashSet::new(),
            &ManifestBudget::new(),
        )
        .await
        .expect("no delete tags is a success");
        assert!(empty.is_empty());
        assert_eq!(blobs.requests().len(), 1);
    }

    /// Two patch manifests are in flight at the origin at the same time,
    /// and the union still follows selection order even though the replies
    /// race. Both replies wait on one gate, so the overlap is read from the
    /// gate's counters while the replies are held, not from how long the
    /// fetch took: a client that fetched serially would leave the second
    /// request unsent while the first sits at the gate, and the wait for two
    /// arrivals would time out. The timeouts only guard against hanging;
    /// the wall bound is a loose backstop — the gated bodies are already in
    /// hand once released, so a multi-second total means the fetch itself
    /// serialized or stalled somewhere after arrival.
    #[tokio::test]
    async fn patch_manifests_overlap_and_keep_first_seen_order() {
        let (game, game_md5, game_len) = blob(vec![tag("7.1.0", &["game/old.dat", "shared.dat"])]);
        let (audio, audio_md5, audio_len) =
            blob(vec![tag("7.1.0", &["en-us/old.dat", "shared.dat"])]);
        let gate = Arc::new(InFlight::new());
        let hits = Arc::new(AtomicUsize::new(0));
        let blobs = girpr_test_http::serve({
            let gate = Arc::clone(&gate);
            let hits = Arc::clone(&hits);
            move |_stopping| {
                let policy = Arc::new(BlobPolicy {
                    route: Arc::new(move |target: &str| {
                        hits.fetch_add(1, Ordering::SeqCst);
                        match target.rsplit('/').next().unwrap_or("") {
                            "m_game" => Some(BlobReply::GatedBody {
                                body: game.clone(),
                                gate: Arc::clone(&gate),
                            }),
                            "m_en" => Some(BlobReply::GatedBody {
                                body: audio.clone(),
                                gate: Arc::clone(&gate),
                            }),
                            _ => None,
                        }
                    }),
                });
                Router::new().fallback(blob_handle).with_state(policy)
            }
        })
        .await;
        let prefix = format!("{}/manifests", blobs.base());
        let build = build_server(serde_json::json!([
            descriptor("game", "m_game", &game_md5, game_len, &prefix, ""),
            descriptor("en-us", "m_en", &audio_md5, audio_len, &prefix, ""),
        ]));
        let budget = ManifestBudget::new();
        let hyp = client_for(&build.uri());
        let backoff = BackoffPolicy::none();
        let package = pkg();
        let audio_langs: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        let ignore = HashSet::new();
        let start = Instant::now();
        let mut fetched = Box::pin(fetch_patch_deletes(
            &hyp,
            &backoff,
            &package,
            &audio_langs,
            &ignore,
            &budget,
        ));
        // Race the wait for two arrivals against the fetch itself, so the
        // fetch is driven while waiting (awaiting the gate alone would
        // never poll it) and an early finish is reported, not hidden.
        let mut early_finish = None;
        let both_arrived = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                () = gate.wait_for(2) => true,
                result = &mut fetched => {
                    early_finish = Some(result);
                    false
                }
            }
        })
        .await
        .unwrap_or(false);
        let at_gate = gate.current.load(Ordering::SeqCst);
        let peak_at_gate = gate.peak.load(Ordering::SeqCst);
        // Release before asserting, so a failed wait cannot strand the fetch
        // (and the handlers behind it) on a gate nobody opens.
        let _ = gate.release.send(true);
        assert!(
            both_arrived && early_finish.is_none(),
            "both manifests reach the origin gate together (arrived: {at_gate}, early finish: {early_finish:?})"
        );
        assert_eq!(at_gate, 2, "both replies were held at the gate at once");
        assert_eq!(peak_at_gate, 2);
        let got = tokio::time::timeout(Duration::from_secs(5), fetched.as_mut())
            .await
            .expect("the released fetch finishes")
            .expect("both gated manifests verify");
        let wall = start.elapsed();
        assert_eq!(
            got,
            ["game/old.dat", "shared.dat", "en-us/old.dat"],
            "the first sighting of a duplicate still wins"
        );
        assert!(
            wall < Duration::from_secs(5),
            "loose backstop only: the released fetch should settle promptly: {wall:?}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(budget.in_flight_bytes(), 0);
        assert!(
            budget.peak_bytes() <= game_len + audio_len,
            "at most two bodies in flight: {}",
            budget.peak_bytes()
        );
    }

    /// One reply the gated blob origin can give. The gated form holds the
    /// request open until the test releases its gate, so a test observes how
    /// many requests the client started rather than timing them.
    enum BlobReply {
        Body(Vec<u8>),
        GatedBody { body: Vec<u8>, gate: Arc<InFlight> },
    }

    /// The caller-owned routing policy the gated blob origin drives.
    type BlobRoute = Arc<dyn Fn(&str) -> Option<BlobReply> + Send + Sync + 'static>;

    struct BlobPolicy {
        route: BlobRoute,
    }

    /// Answer one blob request by running the test's routing policy.
    async fn blob_handle(State(policy): State<Arc<BlobPolicy>>, request: Request) -> Response {
        let target = request
            .uri()
            .path_and_query()
            .map(|value| value.as_str())
            .unwrap_or("/")
            .to_owned();
        match (policy.route)(&target) {
            Some(BlobReply::GatedBody { body, gate }) => {
                let _held = gate.enter().await;
                (StatusCode::OK, body).into_response()
            }
            Some(BlobReply::Body(body)) => (StatusCode::OK, body).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }

    /// Counts how often the runtime wakes one manually polled future, so a
    /// test can tell a poll that consumed new progress from one that was
    /// already parked.
    struct WakeCount(AtomicUsize);

    impl Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// While the first selected patch manifest is still held at the origin, a
    /// sibling that answers at once stays charged against the budget instead of
    /// freeing its slot for the next sibling: the later manifests must not
    /// even be requested until the consumer has taken the buffered sibling.
    /// The first reply waits on a gate the observer opens only after the
    /// fetch future itself reports no progress (see the drive loop below), so
    /// the journal and the budget's byte total are read at a settled state —
    /// with the gate still closed, an early release would already show there.
    /// The timeout only guards against hanging.
    #[tokio::test]
    async fn a_buffered_patch_sibling_keeps_its_budget_charge_until_consumed() {
        let mut paths: Vec<String> = Vec::new();
        let mut bodies: Vec<(Vec<u8>, String, usize)> = Vec::new();
        for i in 0..5 {
            let path = format!("old{i}/{}.dat", "x".repeat(100 << i));
            let (body, md5, len) = blob(vec![tag("7.1.0", &[path.as_str()])]);
            paths.push(path);
            bodies.push((body, md5, len));
        }
        let slow_gate = Arc::new(InFlight::new());
        let sibling_gate = Arc::new(InFlight::new());
        let sibling_hits = Arc::new(AtomicUsize::new(0));
        let later_hits = Arc::new(AtomicUsize::new(0));
        let blob_bodies: Vec<Vec<u8>> = bodies.iter().map(|(body, _, _)| body.clone()).collect();
        let blobs = girpr_test_http::serve({
            let slow_gate = Arc::clone(&slow_gate);
            let sibling_gate = Arc::clone(&sibling_gate);
            let sibling_hits = Arc::clone(&sibling_hits);
            let later_hits = Arc::clone(&later_hits);
            move |_stopping| {
                let policy = Arc::new(BlobPolicy {
                    route: Arc::new(move |target: &str| {
                        let id = target.rsplit('/').next().unwrap_or("");
                        match id {
                            "m0" => Some(BlobReply::GatedBody {
                                body: blob_bodies[0].clone(),
                                gate: Arc::clone(&slow_gate),
                            }),
                            "m1" => {
                                sibling_hits.fetch_add(1, Ordering::SeqCst);
                                Some(BlobReply::GatedBody {
                                    body: blob_bodies[1].clone(),
                                    gate: Arc::clone(&sibling_gate),
                                })
                            }
                            "m2" | "m3" | "m4" => {
                                later_hits.fetch_add(1, Ordering::SeqCst);
                                let index = id[1..].parse::<usize>().expect("m2, m3 or m4");
                                Some(BlobReply::Body(blob_bodies[index].clone()))
                            }
                            _ => None,
                        }
                    }),
                });
                Router::new().fallback(blob_handle).with_state(policy)
            }
        })
        .await;
        let prefix = format!("{}/manifests", blobs.base());
        let fields = ["game", "extra1", "extra2", "extra3", "extra4"];
        let build = build_server(serde_json::json!(
            fields
                .iter()
                .enumerate()
                .map(|(i, field)| descriptor(
                    field,
                    &format!("m{i}"),
                    &bodies[i].1,
                    bodies[i].2,
                    &prefix,
                    "",
                ))
                .collect::<Vec<_>>()
        ));
        let hyp = client_for(&build.uri());
        let budget = ManifestBudget::new();
        let buffered_charge = bodies[0].2 + bodies[1].2;
        let backoff = BackoffPolicy::none();
        let pkg = pkg();
        let audio_langs = HashSet::new();
        let ignore = HashSet::new();
        let mut fetched = Box::pin(fetch_patch_deletes(
            &hyp,
            &backoff,
            &pkg,
            &audio_langs,
            &ignore,
            &budget,
        ));
        // Drive the fetch by hand until it has nowhere to progress. Each
        // round polls the fetch once, then parks briefly so every ready task
        // (the origin handlers, the client connections) runs. Once both held
        // requests have arrived — both gates entered, both charges paid —
        // the sibling's gate opens so its reply can settle buffered behind
        // the held first. The loop ends only when a whole round passes
        // without the runtime waking the fetch after a wake that followed
        // that release: the wake proves the sibling reply landed, the poll
        // at the top of the quiet round is the one that consumed it and
        // parked the driver on the budget, and the first reply is still
        // gated. A round that merely finds the sibling handler gone is not
        // enough — the reply could still be in transit, and breaking there
        // would skip the very poll that reveals an early release. The park
        // only lets ready tasks run; the wake-plus-quiet-round is the
        // proof, and the timeout only guards against hanging.
        let wakes = Arc::new(WakeCount(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&wakes));
        let mut cx = Context::from_waker(&waker);
        let mut wakes_at_sibling_release: Option<usize> = None;
        let settled = async {
            loop {
                let at_poll = wakes.0.load(Ordering::SeqCst);
                match fetched.as_mut().poll(&mut cx) {
                    Poll::Ready(_) => {
                        panic!("the fetch finished while the first reply was still held")
                    }
                    Poll::Pending => {}
                }
                assert_eq!(
                    later_hits.load(Ordering::SeqCst),
                    0,
                    "no later sibling is requested while the first is held"
                );
                if slow_gate.current.load(Ordering::SeqCst) == 1
                    && sibling_gate.current.load(Ordering::SeqCst) == 1
                    && budget.in_flight_bytes() == buffered_charge
                {
                    if wakes_at_sibling_release.is_none() {
                        wakes_at_sibling_release = Some(wakes.0.load(Ordering::SeqCst));
                    }
                    let _ = sibling_gate.release.send(true);
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
                if wakes_at_sibling_release
                    .is_some_and(|released_at| wakes.0.load(Ordering::SeqCst) > released_at)
                    && wakes.0.load(Ordering::SeqCst) == at_poll
                    && slow_gate.current.load(Ordering::SeqCst) == 1
                    && sibling_gate.current.load(Ordering::SeqCst) == 0
                    && sibling_hits.load(Ordering::SeqCst) == 1
                    && budget.in_flight_bytes() == buffered_charge
                {
                    break;
                }
            }
        };
        let settled = tokio::time::timeout(Duration::from_secs(5), settled).await;
        let charge_at_settle = budget.in_flight_bytes();
        let peak_at_settle = budget.peak_bytes();
        let later_at_settle = later_hits.load(Ordering::SeqCst);
        // Release before asserting, so a failed settle cannot strand the
        // fetch on a gate nobody opens; the snapshots above are the state
        // read while the first reply was still held.
        let _ = slow_gate.release.send(true);
        settled.expect("the sibling settles buffered while the first is held");
        assert_eq!(
            charge_at_settle, buffered_charge,
            "the held first and the buffered sibling stay charged"
        );
        assert_eq!(peak_at_settle, buffered_charge);
        assert_eq!(
            later_at_settle, 0,
            "no later sibling is requested while the first is held"
        );
        let got = tokio::time::timeout(Duration::from_secs(5), fetched.as_mut())
            .await
            .expect("the released fetch finishes");

        assert_eq!(
            got.expect("every patch manifest answers"),
            paths,
            "the union still follows selection order"
        );
        assert_eq!(
            slow_gate.peak.load(Ordering::SeqCst),
            1,
            "the held first was requested once"
        );
        assert_eq!(sibling_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            later_hits.load(Ordering::SeqCst),
            3,
            "the later siblings are fetched only after the held first settles"
        );
        assert_eq!(
            budget.in_flight_bytes(),
            0,
            "consuming every result returns every byte charge"
        );
    }

    /// The identity variant reads `build_id` / `patch_id` / `tag` off the same
    /// `getPatchBuild` body and does not issue a second request for them.
    #[tokio::test]
    async fn identity_variant_returns_the_build_identity_with_one_request() {
        use crate::hyp::PatchBuildIdentity;

        let (body, checksum, len) = blob(vec![tag("7.1.0", &["old.dat"])]);
        let blobs = server(vec![Reply::new(200, body)]);
        let build = build_server(serde_json::json!([descriptor(
            "game",
            "m_game",
            &checksum,
            len,
            &format!("{}/m", blobs.uri()),
            ""
        ),]));
        let (deletes, identity) = fetch_patch_deletes_with_identity(
            &client_for(&build.uri()),
            &BackoffPolicy::none(),
            &pkg(),
            &HashSet::new(),
            &HashSet::new(),
            &ManifestBudget::new(),
        )
        .await
        .expect("the build and its manifest are served");
        assert_eq!(deletes, vec!["old.dat"]);
        assert_eq!(
            identity,
            PatchBuildIdentity {
                build_id: "b".into(),
                patch_id: "p".into(),
                tag: "7.2.0".into(),
            },
            "the identity comes from the getPatchBuild body"
        );
        assert_eq!(
            build.requests().len(),
            1,
            "one getPatchBuild request, not two"
        );
    }

    /// The manifests fetch makes the same one `getPatchBuild` request the
    /// deletes fetch makes, returns the decoded manifests in selection
    /// order with each manifest's `diff_download` descriptor carried
    /// beside it (compression/encryption normalised), and never fetches
    /// the descriptor itself: the diff trap server sees no request.
    #[tokio::test]
    async fn manifests_variant_carries_descriptors_and_patch_files_in_one_request() {
        use girpr_proto::{SophonDiffFile, SophonDiffInfo, SophonPatchFile};

        let manifest = SophonPatchManifest {
            patch_files: vec![SophonPatchFile {
                file: "game/new.dat".into(),
                size: 999,
                md5: "new-md5".into(),
                diffs: vec![SophonDiffInfo {
                    tag: "7.1.0".into(),
                    diff_file: Some(SophonDiffFile {
                        id: "bundle_a".into(),
                        tag: "7.5999.0".into(),
                        build_id: "b".into(),
                        diff_file_size: 4096,
                        diff_file_md5: "bundle-md5".into(),
                        diff_offset: 128,
                        diff_length: 512,
                        original_file_name: "game/old.dat".into(),
                        original_file_size: 640,
                        original_file_md5: "old-md5".into(),
                    }),
                }],
            }],
            delete_tags: vec![tag("7.1.0", &["old.dat"])],
            patch_mode: 2,
        };
        let mut raw = Vec::new();
        manifest.encode(&mut raw).expect("encode patch manifest");
        let game = zstd::encode_all(raw.as_slice(), 1).expect("zstd");
        let game_md5 = girpr_util_hash::md5::md5_digest(&raw).to_hex();
        let game_len = raw.len();
        let (audio, audio_md5, audio_len) = blob(vec![tag("7.1.0", &["en-us/old.dat"])]);

        let blobs = ScriptedServer::start_routed(vec![
            ("/manifests/m_game", Reply::new(200, game)),
            ("/manifests/m_en", Reply::new(200, audio)),
        ]);
        let diffs = server(vec![Reply::new(500, "diff bundle trap")]);
        let prefix = format!("{}/manifests", blobs.uri());
        let game_desc = serde_json::json!({
            "category_id": "game",
            "category_name": "game",
            "matching_field": "game",
            "manifest": {
                "id": "m_game",
                "checksum": game_md5,
                "compressed_size": "123",
                "uncompressed_size": game_len.to_string(),
            },
            "diff_download": {
                "url_prefix": format!("{}/diffs", diffs.uri()),
                "url_suffix": "",
                "compression": 1,
                "encryption": "none",
            },
            "manifest_download": { "url_prefix": prefix, "url_suffix": "" },
        });
        let build = build_server(serde_json::json!([
            game_desc,
            descriptor(
                "en-us",
                "m_en",
                &audio_md5,
                audio_len,
                &prefix,
                &format!("{}/diffs", diffs.uri()),
            ),
        ]));

        let (entries, identity) = fetch_patch_manifests(
            &client_for(&build.uri()),
            &BackoffPolicy::none(),
            &pkg(),
            &[AudioCode::EN_US].into_iter().collect(),
            &HashSet::new(),
            &ManifestBudget::new(),
        )
        .await
        .expect("the build and both manifests are served");

        assert_eq!(entries.len(), 2, "both selected manifests, in order");
        assert_eq!(entries[0].manifest_id, "m_game");
        assert_eq!(entries[0].diff_download.compression, "1");
        assert_eq!(entries[0].diff_download.encryption, "none");
        assert!(entries[0].diff_download.url_prefix.ends_with("/diffs"));
        assert_eq!(entries[0].manifest.patch_mode, 2);
        let file = &entries[0].manifest.patch_files[0];
        assert_eq!(file.file, "game/new.dat");
        let diff = file.diffs[0].diff_file.as_ref().expect("a diff file");
        assert_eq!(diff.id, "bundle_a");
        assert_eq!(diff.diff_offset, 128);
        assert_eq!(diff.diff_length, 512);
        assert_eq!(entries[1].manifest_id, "m_en");
        assert_eq!(entries[1].diff_download.compression, "");
        assert_eq!(
            identity,
            PatchBuildIdentity {
                build_id: "b".into(),
                patch_id: "p".into(),
                tag: "7.2.0".into(),
            }
        );
        assert_eq!(build.requests().len(), 1, "one getPatchBuild request");
        assert_eq!(blobs.requests().len(), 2, "only the manifest blobs");
        assert_eq!(
            diffs.requests().len(),
            0,
            "diff_download is carried, never fetched as a manifest blob"
        );
    }

    /// A patch manifest carrying more repeated entries than the cap — one
    /// delete tag whose collection repeats an empty delete file — is refused
    /// with the count error on the first request, before the decoder
    /// allocates a struct per entry. The bytes are crafted on the wire by
    /// hand: building them as structs would allocate the very heap the cap
    /// exists to refuse.
    #[tokio::test]
    async fn a_patch_entry_count_bomb_is_refused_before_decode() {
        fn varint(mut value: u64, out: &mut Vec<u8>) {
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    break;
                }
                out.push(byte | 0x80);
            }
        }
        fn len_field(number: u64, payload: &[u8], out: &mut Vec<u8>) {
            varint((number << 3) | 2, out);
            varint(payload.len() as u64, out);
            out.extend_from_slice(payload);
        }

        let cap = crate::sophon::stream::MAX_PATCH_ENTRIES;
        let mut collection = Vec::with_capacity(cap * 2);
        for _ in 0..cap {
            len_field(1, &[], &mut collection);
        }
        let mut tag = Vec::new();
        len_field(2, &collection, &mut tag);
        let mut raw = Vec::new();
        len_field(2, &tag, &mut raw);

        let body = zstd::encode_all(raw.as_slice(), 1).expect("zstd");
        let checksum = girpr_util_hash::md5::md5_digest(&raw).to_hex();
        let blobs = server(vec![Reply::new(200, body)]);
        let build = build_server(serde_json::json!([descriptor(
            "game",
            "m_game",
            &checksum,
            raw.len(),
            &format!("{}/m", blobs.uri()),
            ""
        ),]));
        let err = fetch_patch_deletes(
            &client_for(&build.uri()),
            &BackoffPolicy::none(),
            &pkg(),
            &HashSet::new(),
            &HashSet::new(),
            &ManifestBudget::new(),
        )
        .await
        .expect_err("an entry-count bomb must never yield deletes");
        let chain = format!("{err:#}");
        assert!(chain.contains("entry count"), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
        assert_eq!(
            blobs.requests().len(),
            1,
            "the verified body is not retried"
        );
    }

    /// The tag selectors are pure per-manifest decisions: union-all keeps
    /// every entry in order; the tag-keyed selector keeps only the first
    /// entry carrying the wanted tag (a repeated tag entry contributes
    /// nothing), and nothing when no entry carries it.
    #[test]
    fn tag_selectors_pick_all_or_only_the_first_matching_entry() {
        let tags = vec![
            tag("7.0.0", &["old/a.dat"]),
            tag("7.1.0", &["old/b.dat"]),
            tag("7.1.0", &["old/c.dat"]),
        ];
        fn tag_names<'a>(selected: &[&'a girpr_proto::SophonPatchDeleteTag]) -> Vec<&'a str> {
            selected.iter().map(|t| t.tag.as_str()).collect()
        }
        assert_eq!(
            tag_names(&all_delete_tags(&tags)),
            ["7.0.0", "7.1.0", "7.1.0"],
            "union-all keeps every entry in order"
        );
        let first = first_delete_tag(&tags, "7.1.0");
        assert_eq!(tag_names(&first), ["7.1.0"]);
        let files: Vec<&str> = first[0]
            .delete_collection
            .as_ref()
            .expect("the entry carries a collection")
            .delete_files
            .iter()
            .map(|f| f.file.as_str())
            .collect();
        assert_eq!(
            files,
            ["old/b.dat"],
            "the first 7.1.0 entry, not its repeat"
        );
        assert!(
            first_delete_tag(&tags, "9.9.9").is_empty(),
            "an unlisted tag contributes nothing"
        );
    }

    /// The tag-keyed variant honours only the wanted tag across manifests,
    /// still in selection order with first-seen dedup, returns the same
    /// one-request identity, and never touches `diff_download`.
    #[tokio::test]
    async fn tag_keyed_deletes_return_only_the_first_matching_tag_per_manifest() {
        use crate::hyp::PatchBuildIdentity;

        let (game, game_md5, game_len) = blob(vec![
            tag("7.1.0", &["game/old.dat", "shared.dat"]),
            tag("7.0.0", &["game/older.dat"]),
            tag("7.1.0", &["game/repeated.dat"]),
        ]);
        let (audio, audio_md5, audio_len) =
            blob(vec![tag("7.1.0", &["en-us/old.dat", "shared.dat"])]);
        let blobs = ScriptedServer::start_routed(vec![
            ("/manifests/m_game", Reply::new(200, game)),
            ("/manifests/m_en", Reply::new(200, audio)),
        ]);
        let diffs = server(vec![Reply::new(500, "diff bundle trap")]);
        let prefix = format!("{}/manifests", blobs.uri());
        let diff_prefix = format!("{}/diffs", diffs.uri());
        let build = build_server(serde_json::json!([
            descriptor("game", "m_game", &game_md5, game_len, &prefix, &diff_prefix),
            descriptor(
                "en-us",
                "m_en",
                &audio_md5,
                audio_len,
                &prefix,
                &diff_prefix
            ),
        ]));
        let (deletes, identity) = fetch_patch_deletes_for_tag_with_identity(
            &client_for(&build.uri()),
            &BackoffPolicy::none(),
            &pkg(),
            "7.1.0",
            &[AudioCode::EN_US].into_iter().collect(),
            &HashSet::new(),
            &ManifestBudget::new(),
        )
        .await
        .expect("the build and both manifests are served");
        assert_eq!(
            deletes,
            ["game/old.dat", "shared.dat", "en-us/old.dat"],
            "only the first 7.1.0 entry per manifest, deduplicated in selection order"
        );
        assert_eq!(
            identity,
            PatchBuildIdentity {
                build_id: "b".into(),
                patch_id: "p".into(),
                tag: "7.2.0".into(),
            }
        );
        assert_eq!(build.requests().len(), 1, "one getPatchBuild POST");
        assert_eq!(blobs.requests().len(), 2);
        assert_eq!(
            diffs.requests().len(),
            0,
            "diff_download is not a blob source"
        );
    }

    /// The pure URL policy: a production-shaped prefix keeps its build segment
    /// and the patch manifest id is appended below it — verified against the
    /// same join the fetch uses.
    #[test]
    fn patch_manifest_url_uses_prefix_and_id() {
        let prefix =
            "https://autopatchhk.yuanshen.com/client_app/sophon/patch/cxhpq4g4rgg0/sMXGW2ll3Fuu";
        let id = "manifest_671e1a92a6cf53ff_8d4dfb34d2ee2cf64aae45a9b1ecf58d";
        assert_eq!(
            join_url(prefix, id).expect("the prefix resolves").as_str(),
            format!("{prefix}/{id}")
        );
    }
}
