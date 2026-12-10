//! The shared Sophon protobuf wire types: chunk and patch manifests.
//!
//! These are *wire types*, not a contract between the two programs that decode
//! them. The interface between `girpr` and `gircap` is the artifact on disk; the
//! only thing shared here is the byte layout of the Starward `Sophon.proto`
//! messages. Each program keeps its own behaviour around these types: its own
//! decode boundary, validation, digest policy and dump format.
//!
//! ## Mechanics, not program logic
//!
//! This crate re-exports the message types generated at build time by
//! `prost-build` from the vendored, pinned `proto/Sophon.proto`. prost owns the
//! tags, field names and `alloc` Vec/String shapes; `serde::Serialize` is
//! derived on every generated type. Alongside the types, the [`walk`] module
//! owns the one pre-decode pass both programs run over a chunk manifest's
//! encoded bytes — counting its file and chunk entries against the caps, so
//! neither allocates a struct per entry past them — and returns its refusal
//! as a typed [`EntryCountError`] each caller words in its own idiom. `gircap`
//! keeps its measurement, validation and normalisation helpers as extension
//! impls in its own crate; `girpr` keeps its `WantedManifest` wrapper locally.
//! Nothing here decides when a manifest is fetched, validated, dumped or
//! assembled.
//!
//! ## Field names are byte-critical
//!
//! `chuncks` is upstream's misspelling (Starward parity), kept verbatim so
//! diffs against the reference stay obvious. Tag 6 is an opaque upstream
//! `int64` preserved for decode compatibility. Both Rust field names and the
//! `serde` key names are observable: renaming `chuncks` or `unknown_field6`
//! silently changes the bytes of a full-decode dump without changing any type
//! on the wire. Neither may be "fixed". The vendored `.proto` pins field 6 as
//! `unknown_field6` (upstream calls it `unknown`) precisely for this reason;
//! its tag and type are unchanged.
//!
//! Starward parity (pinned checkout): `reference-projects/Starward/src/Starward.RPC/GameInstall/Sophon.proto`
//! (marked with `rg -n 'message SophonChunkManifest' reference-projects/Starward/src/Starward.RPC/GameInstall`).
//! The checkout is pinned at the .gitmodules gitlink; `docs/01` owns the
//! pinned-checkout/head-tree caveat.

mod generated {
    include!(concat!(env!("OUT_DIR"), "/starward.rpc.game_install.rs"));
}

pub use generated::*;

mod walk;

pub use walk::{
    EntryCountError, MAX_MANIFEST_CHUNKS, MAX_MANIFEST_FILES, WireField,
    ensure_chunk_manifest_decoded_counts, ensure_chunk_manifest_entry_counts,
    ensure_chunk_manifest_entry_counts_with_caps, next_wire_field,
};

// The wire-surface regressions live in `tests/generated_surface.rs`, not in
// this lib target: editing test code must not invalidate the generated types
// for every dependent crate.
