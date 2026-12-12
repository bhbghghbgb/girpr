# Implementation — `gircap`

The shape of the crate: where its module map lives, its dependencies, its
style constraints, how its tests are layered, and the risks worth knowing.
Companions: [`spec.md`](spec.md) (what),
[`01-artifact-schema.md`](../../tools/capture/docs/01-artifact-schema.md) (the bytes),
[`03-design-notes.md`](../../tools/capture/docs/03-design-notes.md) (why the awkward parts are the way
they are).

The build order this crate was written in is in `git log`, not here. The commit
series that built it reads as its own record, and a document that repeats it
goes stale the moment a module is added.

---

## 0. Decisions

| decision | value |
|---|---|
| workspace membership | **workspace member** — the root `Cargo.toml` lists the product, the shared `crates/*` leaves, the dev tools and gircap's own mechanics/test-support crates; `default-members` keeps a plain root build to the product |
| artifact root | **`artifacts/` in the repo, gitignored** — bundles are large and fully regenerable |
| `--audio` default | **`en-us`** — a launchable-install default, and it widens the selection pool (§0.1) |
| per-class variants | **no individual flags**; `--per-class N` only, default 1 |
| commit discipline | **one commit per change, each with its own gate result in the message** |

### 0.1 `--audio` and the selection pool (why the default matters)

`--audio` sets the scan file written into `game/` **and** the set of
`matching_field` manifests captured and scored. Each added language contributes a
manifest with its own file entries; how many there are and what they cost are
measurements of the captured pair, recorded in `MANIFEST.json → selection_pool`
and `diff/paths.diff.json → by_field` (spec §4.1). Widening the audio selection
therefore widens the candidate corpus for the matrix — the backstop when the
`game` pool has no candidate for a required class in a given version pair. Cost
ranking keeps this safe: audio files are comparatively large, so smallest-first
naturally avoids them unless a class has no cheaper candidate.

---

## 1. The `girpr` side: path scope

`girpr` ships `--include` / `--exclude`, plus `--max-files`,
`--max-download-bytes`, `--print-plan` and `--purge-only`. A path outside the
scope is treated as nonexistent — invisible to the repair *and* to the
files-cleanup — and a scoped run does not bump `config.ini`. Without that, a run
against `game/` would build its plan from the whole live manifest and fetch the
entire game instead of the one captured file.

The end-to-end check lives on `girpr`'s side, as
`girpr`'s `tests/artifact_repair_bridge.rs`. It is `#[ignore]`d because it needs a
bundle and is expensive, and it is run by hand. That is
also the only arrangement that keeps §2 of the spec honest: `gircap` does not
invoke `girpr`, read its flags or share its exit codes, so the grep over
`tools/capture/src/` returns doc comments only.

The procedure and the figures it must produce are in
[`spec.md` §8.1.1](spec.md#811-the-procedure-and-the-numbers-it-must-produce).

---

## 2. Shape of the crate

The package lives at `tools/capture/`: `src/main.rs` is the shim (parse ->
tracing -> run -> records -> exit), and the library holds everything else.
The orchestrator (`src/run/mod.rs`) only dispatches; each phase of a capture
lives in the module that owns the work it does.

**The module map is single-owned by
[`tools/capture/src/lib.rs`](../../tools/capture/src/lib.rs).** That header
names what every module declared there owns; this plan does not restate the
tree or the map, because a second copy drifts from the first. To find a
concern, search for its symbol rather than judging by module size. Two facts
the map's rows assume, stated here once:

- `src/http/mod.rs` is a thin re-export facade over the logic-free
  `gircap-http` crate plus the two modules that carry gircap's own policy,
  `probe` and `negative`. The http crate's own module list — including
  `bounded_store` — is stated in its crate documentation
  ([`tools/capture/http/src/lib.rs`](../../tools/capture/http/src/lib.rs));
  this plan does not restate it either.
- `hash` in the map is the alias `pub use gircap_hash as hash` in `lib.rs`:
  the digest and zstd mechanics live in `tools/capture/hash/`, and the alias
  keeps every `crate::hash::*` path unchanged.

Typed errors live beside the work that raises them: `BlobError` in
`src/blobs/error.rs`, `ManifestError` in `src/manifest/error.rs`, and
`BundleError` in `src/verify/error.rs`.

The offline mock and fixture builders are the gircap-only dev library
`tools/capture/test-support/`, reached by the tests through the thin
`tests/common/mod.rs` shim so they compile once. Beside `tests/` sits
`manual-tests/`, a standalone package (not a workspace member) holding the
`#[ignore]`d whole-capture shape checks; it reaches the same library through
its own `tests/common/mod.rs` shim, and the workspace's `--all-features`
gate cannot compile or link that test target.

### Dependencies

The direct dependency set is declared in
[`tools/capture/Cargo.toml`](../../tools/capture/Cargo.toml), and that
manifest owns the list — including the rationale comment beside each entry —
so this plan does not restate it. Two consequences are worth recording here
because they shape the paragraphs below: `reqwest` is not a direct dependency
(the transport is owned by the logic-free `gircap-http` crate, which gircap
depends on directly), and zstd is a dev-dependency here only for tests that
build frames (production zstd lives in `gircap-hash`).

`tokio` is requested with only `rt-multi-thread`, `macros` and `time`, which
also brings `rt`. `reqwest` (via `gircap-http`) resolves tokio with `net`,
`io-util` and `sync` whatever this crate asks for, so those and their support features (`bytes`,
`libc`, `mio`, `socket2`, `windows-sys`) arrive transitively. The direct
request therefore omits `fs`, `io-std`, `process`, `signal` and
`parking_lot`, which nothing in this crate uses: those are the features the
shorter list actually saves.
`spawn`, `spawn_blocking` and `JoinSet` come with `rt`.

Deliberately **not** `twox-hash`: the manifest-id prefix is not a hash of
anything observable (spec §3.7), so an xxh64 implementation would be unused code
asserting something false.

Deliberately **not** `anyhow`, and not reqwest's `json` or `stream` features:
failures are typed (`Failure`, `UsageError`, `ApiError`, derived with
`thiserror`) and re-wrapped through `Failure`, all decoding is
`serde_json::from_slice`, and nothing reads a streaming body. A dependency that
is declared and never used is a dependency a reader has to check the crate for.

`tracing-appender` is here only for its non-blocking writer guard, which is what
flushes the tail of a log-file run. No rolling: a capture writes one log, it
is not a daemon.

The log *policy* — where the file goes, which level each sink gets, which env
var answers for which flag — is the workspace's and lives in `crates/log/`
(`girpr-log`), shared with the repair binary and `girsync`. It is a leaf crate:
no logic of any program, no dependency between programs (docs/gircap/spec.md §2).

### Style constraints (inherited from this repo)

- One writer per channel: the `report` module owns stdout, `logging` owns stderr. The
  only `println!` is the record emitter.
- Structured events only — a value belongs in a field, not in prose.
- `mod.rs` is a facade re-exporting its children; leaf files each own one concern.
- Inline `#[cfg(test)]` tests travel with the code they cover; `tests/` drives
  the public API.
- Comments explain *why*, and cite the reference project or the measurement that
  justifies the decision — never restate the code, and never narrate a change
  that is no longer in the tree.

### Output channels

**stdout** is the answer: a stream of `report::Record`s, one per line, the
terminal one last, or the same records as NDJSON objects under `--output json`.
**stderr** is the narration, via `tracing`. Neither writes to the other's
channel, which is what lets `--output json` hand a caller a clean stream with no
log chatter mixed in.

---

## 3. Test strategy

`tools/capture/Cargo.toml` sets `autotests = false` and declares its
integration roots explicitly; that manifest is the owner of the root list.
The `capture` and `bundles` roots pull their case files in as modules under
one crate-root `common` shim, so the library tree links once per group; the
`case_coverage` root declares the same shim, and `differ_smoke` imports
`gircap-test-support` directly. The python-gated roots (`case_coverage`,
`differ_smoke`) probe for an interpreter through the test-support `python`
helper (`tools/capture/test-support/src/python.rs`) and skip with a note
when none runs cleanly.

| layer | what it pins | network |
|---|---|---|
| unit, inline | URL building, protobuf decode, range algebra, class predicates, greedy admission, budget trim, the gzip rule, hash helpers, `config.ini` + audio-scan writers, one-pass digests vs whole-buffer digests | never |
| `tests/common` shim | a local HTTP/1.1 server on `127.0.0.1:0` (the `gircap-test-support` mock, reached through the shim) serving synthetic `hk4e_global`-shaped manifests and chunk blobs | never |
| `capture` root (`tests/capture.rs`) | its modules: `capture_layout` (the emitted tree matches the schema doc's paths and key names; `MANIFEST.json` complete; per-document field pins for the volatile documents), `cli_contract` (argv -> exit code at process level, including `--help` and a missing subcommand), and the recorded-JSON fixture/golden pair (the `api/` JSON byte-for-byte, volatile fields scrubbed) | never |
| `bundles` root (`tests/bundles.rs`) | its modules: `bundle_consistency` (matrix, patchmaps and bundle discovery describe the same bundle), `bundle_diff` (captures of one fixture agree once never-deterministic fields are normalised), `matrix` (each class admits the expected path; `covered_by` / `over_budget` / `unavailable` reachable), `measured_fixture` (measured costs and cheapest-candidate-per-class against a synthetic corpus), `offline_bundle` (a bundle built by the crate's own writers, read back through its readers), `published_checksums_symlink` (a file link sorting before its target must not drop the real path from `checksums.json`), and `schema` (`schema_version` present everywhere, the gzip decision recorded, `checksums.json` covering the tree, patchmap arithmetic) | never |
| `case_coverage` root (`tests/case_coverage.rs`) | gates `tools/case_coverage.py` against the bundle it measures | never |
| `differ_smoke` root (`tests/differ_smoke.rs`) | the cross-commit bundle differ's core contract on synthetic bundles (scrubbing volatile fields; a real content change caught and named) | never |
| `manual-tests/tests/bundle_shapes` | expensive whole-capture shapes (metadata-only, lying manifest, mis-served chunk); ignored and kept in a standalone package outside the workspace, run with `--run-ignored only` from that package | never |
| live (manual) | a capture against the real API, and `girpr`'s `artifact_repair_bridge` against the result | yes, deliberately |

**There is no stored decoded-manifest fixture, and that is a decision, not an
oversight.** A checked-in fixture can only ever test what it happened to contain,
and it silently becomes wrong the moment HYV ships a new version — with the
failure looking like a code bug. The measured numbers are still asserted, as
literals, against a corpus constructed to reproduce them, and the corpus is
regenerated by the test every run.

Further properties the suite holds deliberately, worth preserving through
any change to it:

- **no network** — every capture points at `127.0.0.1:0` via
  `--hyp-base`/`--sophon-base`, and tests read `api/requests.ndjson` back out
  of a captured bundle to check that *every* recorded URL, manifest and chunk CDN
  included, is a loopback address the mock owns. "Touches no network" is proven,
  not asserted.
- **no silently skipped checks** — the expensive whole-capture cases in
  `manual-tests/tests/bundle_shapes.rs` are `#[ignore]`d and run by hand from
  that standalone package with `cargo nextest run --manifest-path
  tools/capture/manual-tests/Cargo.toml --run-ignored only`; an ignored case is
  named, not hidden in the default run. Keeping the target outside the workspace
  guarantees a normal build, test run or `--all-features` gate does not compile
  or link that binary.
- **no fixture files under `tests/`** — the directory holds only Rust sources,
  and every fixture is generated at test time.

**Cheap enough to gate every commit.** The default run has no sleeps and no
retry loops — which is the property that makes the suite usable as a gate rather
than something run occasionally. The runner is `cargo nextest run`, which runs
**each test in its own process**; plain `cargo test` runs the cases of a binary
as concurrent threads in one. The suite is safe under both: isolation comes
from random scratch names, a file-locked shared fixture, thread-local counters
and explicit child environments, not from the process boundary. Nextest builds
the mock's world once per test process; `cargo test` shares it within a binary.
Neither changes what a case asserts.

### The gate that compares captures, and what it cannot see

The `bundle_diff` module of the `bundles` root captures the same fixture and
compares the trees byte-for-byte after normalising the never-deterministic
fields. It is the gate for a change that must not move a bundle byte; the
per-document pins in the `capture_layout` module of the `capture` root are
the written expectations that catch uniform drift.

Which gate sees what, and each one's blind spot, is owned by
[§3 of the design notes](../../tools/capture/docs/03-design-notes.md#3-the-gates-and-what-each-one-cannot-see).
[The bundle differ](../../tools/capture/docs/04-bundle-differ.md#1-what-is-compared) is the cross-binary
instrument for the same question; this plan does not restate either comparison.

---

## 4. Risks

| risk | impact | handling |
|---|---|---|
| HYV retires a tag mid-run | manifest 404s partway | exit `2`, `MANIFEST.json` `complete:false`, selfcheck names the missing tag; partial artifacts are never presented as good |
| A future version violates the structural invariants of spec §3.6 (non-gapless chunks, unsorted offsets, folders) | assembly or diff logic silently wrong | they are **assertions** (A11) and recorded per manifest in `decoded.structure`; a violation exits `3`, it does not pass quietly |
| A matrix class has no candidate | incomplete test matrix | `status:"unavailable"` + reason, run still exits `0`; `--require-class` turns it into exit `4` |
| a two-sided reuse class can be the most expensive | a default capture is large | `--max-download-bytes`, smallest-first admission, and the exact cost is printed *before* fetching so a run is never a surprise |
| gzip hurts agent readability | an agent tries to `cat` a `.gz` | the threshold is a flag, every gzipped doc ships a plain `.tsv` sidecar, and `MANIFEST.json → files[].encoding` is authoritative |
| `flate2` output is not byte-stable across zlib versions | re-running produces a different `manifest.json.gz` | `checksums.json` records the *decompressed* digest for gzipped files, so artifact identity does not depend on the compressor |
| The tool drifts toward "also do repair" | loses its purpose | assembly exists purely to *prove* the artifact, never to ship a patched game; there is no output path outside `game/` and `expected/` |
| An audio manifest supplies a capture | `game/` then holds a VO asset the fixture was not designed around | captures record `matching_field`; `game` wins every cost tie, so audio is only reached when the `game` pool has no candidate |
| A document or field is added and an existing bundle stops verifying | a bundle you already paid for becomes unreadable | a new *field* is additive within a version — a reader must tolerate an unknown field and reject only an unknown `schema_version`. Version 3 deliberately made the evidence fields and documents **required**, because a bundle that omitted them could not distinguish "nothing was there" from "nobody looked": the cost is one re-capture, and it is paid rather than teaching every reader two shapes. What is never acceptable is a **required field that defaults**, because the default is indistinguishable from the real value. |

---

## 5. Explicitly deferred

- `hk4e_cn` / `hk4e_bilibili` captures — the code paths exist, but only
  `hk4e_global` is exercised against the live API.
- audio **bulk** — audio manifests are captured for the selection pool and a
  selected audio file is materialised like any other, but no audio data is ever
  fetched speculatively.
- capture diffing or deduplicating across two capture runs
- any variant that needs a *third* version as input

## 6. What is not on the table

These are the changes that look like cleanup and are not. They are listed so
nobody mistakes them for tidying.

| | why |
|---|---|
| Renaming, renumbering or removing **A1–A23** | the vocabulary is spec'd at [the spec's invariants section](spec.md#6-invariants-asserted-in-verifyselfcheckjson). The ids are a published contract: `girpr`'s `artifact_repair_bridge` and any recorded bundle refer to them. |
| Changing `SCHEMA_VERSION` or any document's required fields | [`01-artifact-schema.md`](../../tools/capture/docs/01-artifact-schema.md); a reader must reject an unknown value rather than guess. |
| Any dependency on `girpr`, or a `Command` against its binary | the independence invariant, spec §2. A grep over `tools/capture/src/` must keep returning doc comments only. |
| Turning on `clippy::pedantic` crate-wide | clippy is clean today on the default lints, which is worth preserving. Enabling pedantic in one commit rewrites the whole crate. If wanted, adopt lint groups one at a time. |
| Release-profile tuning (LTO, `codegen-units`, `panic=abort`) | untested for a tool whose output *is* a fixture, and the perf headroom is in the algorithms, not in codegen. |
| `rustfmt` / `clippy --fix` sweeps over untouched files | a reformat makes every other change unreviewable. |
