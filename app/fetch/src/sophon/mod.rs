//! Sophon manifest handling: the protobuf shapes, the manifest filters,
//! the streaming fetch, the patch-build delete union, and the local
//! chunk-reuse map.
//!
//! - [`proto`] — the `SophonChunkManifest` protobuf messages.
//! - [`filter`] — `select_manifests` / `select_patch_manifests`: category
//!   selection (with the pre-category heuristic as fallback when a branch
//!   package carries no categories), one shared predicate.
//! - [`stream`] — fetching and streaming blobs: `fetch_manifest`,
//!   `stream_chunk_to`, the digesting sink, and the retry policy.
//! - [`patch`] — `fetch_patch_deletes`, `fetch_patch_deletes_with_identity`
//!   and `fetch_patch_deletes_for_tag_with_identity`: the patch-build
//!   delete-list union (all tags, or one from-tag), with or without the
//!   build identity; and `fetch_patch_manifests`, the decoded manifests
//!   with their `diff_download` descriptors that the deletes derive from.
//! - [`map`] — `build_local_chunk_map` / `reuse_map_from_files` and
//!   `file_identities_from_files`: the local chunk-reuse map and the
//!   old build's whole-file identities.
//!
//! Every public name that lived in `crate::sophon` before this split still
//! resolves here; this module only moves code into focused files.

pub mod filter;
pub mod map;
pub mod patch;
pub mod proto;
pub mod stream;

pub use self::filter::{select_manifests, select_patch_manifests};
// The facade's unit tests construct reuse entries by hand, but a dependency's
// `cfg(test)` is not on for its consumers. The `test-support` feature supplies
// that seam instead, so the shipped crate does not expose this extra alias.
#[cfg(feature = "test-support")]
pub use self::map::ReuseEntry;
pub use self::map::{
    FileReuse, OldFile, OldFileMap, build_local_chunk_map, file_identities_from_files,
    local_maps_from_files, reuse_map_from_files,
};
pub use self::patch::{
    FetchedPatchManifest, fetch_patch_deletes, fetch_patch_deletes_for_tag_with_identity,
    fetch_patch_deletes_with_identity, fetch_patch_manifests, patch_deletes_from_manifests,
};
pub use self::proto::{
    FetchedManifest, SophonChunk, SophonChunkFile, SophonChunkManifest, WantedManifest,
};
pub use self::stream::{
    ChunkDigest, ChunkFetch, ChunkSink, DecodePool, DiscardSink, HashingWriter,
    MAX_CHUNK_COMPRESSED, MAX_CHUNK_UNCOMPRESSED, RawFileFetch, decode_staged_chunk,
    fetch_manifest, stream_chunk_to, stream_raw_file,
};
