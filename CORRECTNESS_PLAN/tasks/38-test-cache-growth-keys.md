# 38 — Shared test caches: reclamation and key completeness

- **Report:** T-06, lines 743–751; T-12, lines 793–803. Guardrails:
  negatives, lines 1209–1216. Coordinate with task 35 (`TempDir::at`
  leaf semantics — this task owns the callers/caches, 35 owns the leaf).
- **Goal:** shared/cached test fixtures stop growing without bound on the
  HDD temp/target volumes, their keys cover every input that flows into the
  cached bytes, and same-size-same-mtime replacements can't serve stale
  fixture bytes.

## Validate first

Re-read capture bundle sharing (`tools/capture/test-support`:
`bundle_source_key` inputs, the two-files-exist completeness check,
per-revision accumulation under `<temp>/girpr-test/`), artifact-manifest
cache (`app/test-fixtures/src/artifact_server.rs`: path+size+mtime key,
length-only published-copy check, never-evicted manifests under target),
and `TempDir::at`'s delete-whatever's-there contract at its capture caller.
Inventory which source trees actually flow into bundles (`tools/capture/src`,
`http`, `hash`, shared leaves like log/report-core) vs which the key hashes.

## Plan (commits)

1. **Complete keys (T-12):** extend `bundle_source_key` to hash every input
   tree that reaches bundle bytes (capture http/hash crates, shared leaves
   in the dependency closure that validation identifies); completeness =
   key covers the declared input set, not file existence. Artifact manifest
   key: add a cheap content signal (hash of the source bytes, or size+mtime
   +a short digest read) so same-size/same-mtime replacement invalidates;
   published-copy check becomes digest comparison, not length-only.
2. **Reclamation (T-06):** bound the caches — e.g. keep only the current
   key revision (delete sibling revisions on publish), and/or an age/count
   sweep on suite start in the owning test-support. Choose the scheme that
   cannot delete a directory another parallel test process is using
   (nextest runs processes concurrently): delete-by-owner or
   keep-N-revisions, never delete-others'-active. State the scheme in the
   commit message with its concurrency argument.
3. **`TempDir::at` caller safety:** at the capture call site, ensure the
   chosen path is provably the cache's own (key-derived) before deletion;
   if task 35 changed the leaf contract, adopt it here.
4. **Tests:** key changes when an http/hash/leaf input changes (touch a
   fixture input in a temp copy of the tree — don't mutate the real tree
   in-test); stale-revision reclamation leaves exactly the kept set;
   same-size-same-mtime manifest replacement is detected.

## Validation

- `cargo nextest run` for capture test-support consumers + test-fixtures
  consumers (bridge suites); a cold-run then warm-run of a capture suite
  proving reuse still works; clippy.

## Out of scope

- Changing bundle/manifest formats, production caching (none of this is
  product code — keep it that way), TempDir leaf redesign (task 35).
