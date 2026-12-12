//! Sophon chunk manifest protobuf (Starward `Sophon.proto` parity).
//! NOTE(starward-parity): the repeated field is misspelled `chuncks` upstream;
//! kept verbatim so diffs against the reference stay obvious. Do not "fix" the
//! spelling.
//! Starward parity (pinned checkout): `reference-projects/Starward/src/Starward.RPC/GameInstall/Sophon.proto`
//! (`rg -n 'message SophonChunkManifest' reference-projects/Starward/src/Starward.RPC/GameInstall`).
//! `docs/girpr/repair-findings-and-verdict.md` owns the pinned-checkout/head-tree caveat.
//! message SophonChunkManifest { repeated SophonChunkFile chuncks = 1; }
//!
//! The three wire types now live in `girpr-proto` so this binary and `gircap`
//! decode one byte layout. The leaf owns the protobuf tags and field names
//! (`chuncks`, the opaque tag 6) and the pre-decode entry-count walk; this
//! module keeps the repair binary's own wrapper. Nothing about how a manifest
//! is fetched or used moved out.

use crate::hyp::ChunkManifestMeta;

pub use girpr_proto::{SophonChunk, SophonChunkFile, SophonChunkManifest};

#[derive(Debug, Clone)]
pub struct WantedManifest {
    // Carried with the fetched files; no consumer reads it back.
    #[allow(dead_code)]
    pub meta: ChunkManifestMeta,
    pub files: Vec<SophonChunkFile>,
}

/// One fetched chunk manifest: its decoded files together with the chunk
/// URL prefix every file's chunks are downloaded from.
///
/// The prefix is the manifest's `chunk_download.url_prefix` — **not** a
/// manifest id. Which subsystem a manifest belongs to (`game`, `en-us`, …)
/// comes from the manifest's own metadata, never from this value.
#[derive(Debug, Clone)]
pub struct FetchedManifest {
    /// The shared chunk URL prefix of this manifest's files.
    pub url_prefix: String,
    /// The manifest's decoded entries, in manifest order.
    pub files: Vec<SophonChunkFile>,
}
