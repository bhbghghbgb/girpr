# 21 — Named types for fetched manifests and endpoint pairs

- **Report:** F5 bullets 1–2, lines 304–315 (tuple-soup `String` is a URL
  prefix, not a manifest id; `api_bases` tuple order implicit;
  `parse_audio_selection` bool admits it only feeds logging). Guardrails:
  F5 re-validation note, lines 360–366.
- **Classification:** API/type refactor; behavior preserved.
- **Goal:** `(String, Vec<SophonChunkFile>)` per-manifest pairs become a
  named `FetchedManifest { url_prefix, files }` at every destructure site;
  `api_bases()` returns a named `ApiBases`; `parse_audio_selection`'s
  bool is dropped or named.

## Validate first

Re-grep every site of the tuple pair (report lists `repair/mod.rs` ×3,
`phases/manifest.rs`, `session.rs`, plus `persistent.rs`'s
`Vec<(String,String)>` — locations may have moved in task 15's split;
re-derive). Confirm the `String` is the chunk URL prefix at each site
(the `session.rs` warning the report quotes). For `parse_audio_selection`,
confirm the sole production caller still discards the bool and nothing
else reads it. For endpoints, confirm the hyp/sophon destructure order at
`metadata.rs`.

## Plan (commits)

1. **`FetchedManifest`:** introduce the struct at the owning module,
   migrate producers then consumers site by site. Field name must say
   URL prefix (the footgun is the whole point); delete the warning
   comment it replaces, keep any invariant it carried that the type does
   not now express.
2. **`ApiBases` + audio bool:** named return type for `api_bases()`,
   destructure sites updated; drop (preferred, per the function's own
   doc) or name the `parse_audio_selection` bool — if dropped, the
   logging it fed is either removed with it or recomputed at the log
   site, decided by what the caller actually logs today.
3. Opportunistic only: name `persistent.rs`'s `Vec<(String,String)>` if
   it is the same pair shape; otherwise leave it for task 25.

## Validation

- Root-package suite (`cargo nextest`), clippy on touched crates.
  Endpoint re-validation in `RunCtx::api_bases` still present and still
  exercised (task 07 guardrail) — typing deduplicates, never deletes.

## Out of scope

- Audio-code newtype (task 22), status enums (task 23) — same file
  `config.rs`/`cli.rs` tempt bundling; keep separate.
- God-struct substruct split (task 25).
