# T01 — Bound the girpr-proto build-script rerun

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Make a source-only edit inside `crates/proto` leave code generation untouched:
the vendored protoc + prost step should rerun only when its `.proto` input
changes, not when any Rust file in the package is touched. Downstream rebuilds
then stay local to the package actually edited.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:113-124` — F1, the observed rerun
  on a source-only touch and the proposed directive.
- `docs/07-test-run-optimization-research.md:56-61` — A3, Cargo's rebuild unit
  and default build-script watch behaviour.
- `docs/07-test-run-optimization-research.md:89-92` — A7, settled toolchain and
  linker choices; do not revisit them.

## Boundary / approach

In `crates/proto/build.rs`, emit an explicit `cargo:rerun-if-changed` for the
single `.proto` input (the path is relative to the package root, so check the
exact spelling against the file actually compiled). Add an env directive only if
the build script genuinely reads an env var; `protoc_bin_vendored` is a
build-dependency, not a watched source file, so do not add a broad watch over
the package. Keep the doc comment and the `serde::Serialize` type attribute
exactly as they are — the generated key names are part of an on-disk byte
layout.

This is a build-hygiene change: no generated type, field, tag or published byte
may change. If the current tree already emits a correct directive, stop and
report the task as already done rather than adding a duplicate.

## Guardrails

- Do not change the generated surface: tags, field names, scalar/message
  shapes, the `serde::Serialize` derive, or the vendored protoc requirement.
- Do not emit a directive that watches the whole crate or the workspace.
- Do not modify `rust-toolchain.toml`, `.cargo/config.toml` or any profile (A7),
  and do not change the no-fsync hooks.
- Do not add references to this package or the report in comments or docs.

## Proposed commit breakdown

1. Add the rerun-if-changed directive (with a short comment saying why it is
   scoped to the `.proto` input) in `crates/proto/build.rs`.
2. Only if the script reads an env var, add the matching rerun-if-env-changed
   directive in the same commit.

The breakdown is a hypothesis; a single commit is fine.

## Validation

- Touch `crates/proto/src/lib.rs` (mtime-only) and confirm the build script is
  `Fresh` and no protoc/prost generation is re-run.
- Touch `crates/proto/proto/Sophon.proto` and confirm the script re-runs and
  regenerates the types.
- `cargo check --workspace --all-targets --all-features` is clean, and the
  generated output is byte-identical before and after.
- No generated file or `Cargo.lock` change is required.

## Done when

A source-only edit in `crates/proto` no longer reruns code generation, a `.proto`
edit still does, and nothing in the generated surface or the published bytes
changed.
