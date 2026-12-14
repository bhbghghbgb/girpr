//! Sophon chunk manifest protobuf (Starward `Sophon.proto` parity).
//! The vendored schema is upstream's verbatim at
//! `reference-projects/Starward-next/src/Starward.GameInstall/Sophon.proto`
//! (commit `ae5fcf9759289d86950ec486cf0daeb9a73616cc`):
//! `message SophonChunkManifest { repeated SophonChunkFile chunk_files = 1; }`,
//! with `int32 type = 3` (`0` file, `0x40` folder) on each file and the opaque
//! `uint64 unknown = 6` on each chunk.
//!
//! The three wire types now live in `girpr-proto` so this binary and `gircap`
//! decode one byte layout. The leaf owns the protobuf tags and field names
//! (`chunk_files`, the opaque tag 6) and the pre-decode entry-count walk; this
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
