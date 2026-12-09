# 39 — Sync cache wire pin, migration, pinned-surprise semantics

- **Report:** T-07, lines 752–760; T-08, lines 761–769; T-09, lines 770–779;
  T-15, lines 835–841. Guardrails: negatives, lines 1201–1204, 1217–1224.
- **Goal:** the girsync cache wire format is pinned by literal bytes like
  fast-resume's is, the `Meta` row gains a format marker (or an explicit
  documented decision why not), version handling stops refusing readable
  rows blindly, `cache-json` import rejects impossible paths, and the
  pinned-surprise sync behaviours are either fixed or documented as the
  contract they are.

## Validate first

Re-read `tools/sync/cache/src/wire.rs` (self-referential expected bytes,
`Meta` without marker), `schema.rs` (`CACHE_VERSION`, gates), `ndjson.rs`/
`convert.rs` import validation, and git-blame-free in-tree docs for why
each gate exists. For T-09/T-15 (`--max-depth` silent truncation, backup
retention deleting newest, wrong-length digests as foreign `CHANGED`,
check-then-rename publish race) determine for each: deliberate documented
contract (tools/sync README) vs surprise — the fix differs (pin+document
vs change). For the publish race, identify which real filesystems hit the
no-link-no-lock path; the injected-fault tests may be all that's
exercisable.

## Decision points

- **Meta marker / version bump:** adding a marker (or bumping
  `CACHE_VERSION`) invalidates existing caches — acceptable for a dev tool
  if the rebuild cost is the documented norm (report says every upgrade
  already costs a full rehash). If validation shows a marker can be added
  compatibly (e.g. entries already carry `FMT_V2`; meta is the only bare
  row), prefer the compatible route and pin both.
- **Readable-old-version rows (T-08):** if V3 rows decode under V4, the
  gate can migrate instead of refuse — decide from the actual schema diff;
  a wrong migration silently corrupts sync state, so when in doubt keep
  the refusal and document it precisely.

## Plan (commits, one per sub-item)

1. **Literal wire pins (T-07):** replace codec-built expectations with
   literal-byte fixtures (modelled on fast-resume's `wire.rs` pins) for
   entries and meta; add meta format marker per the decision above.
2. **Import validation (T-08):** `cache-json` rejects empty/`../`/absolute/
   backslash paths and duplicate algorithm names (error, not silent
   shadowing); roundtrip tests cover the rejected shapes.
3. **Version gates (T-08):** migrate-or-document per the decision point;
   tests for both old-readable and unknown-version caches.
4. **Pinned surprises (T-09/T-15):** per-item outcome — `--max-depth`
   truncation gets a stdout/stderr-visible note or exit-signal if that
   doesn't break the contract (check tools/sync README's stated output
   contract first); retention/digest behaviours: pin with tests naming
   them deliberate; publish race: narrow the empty-claim window where the
   platform allows (link-first already), and ensure a failed claim-drop
   doesn't leave a counted-as-published empty file.

## Validation

- `cargo nextest run -p girsync-cache` and tools/sync suites
  (`cargo nextest run --manifest-path tools/sync/Cargo.toml` as applicable);
  clippy. A pre-change cache fixture (written bytes) must be tested against
  the new reader to prove compat-or-refusal is as decided.

## Out of scope

- girpr product caches, changing sync's exit-code contract (2/3/4,
  negative), backup naming scheme (negative, correct).
