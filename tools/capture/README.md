# gircap — live-artifact capture for `girpr` testing

**Dev-only. Not a patcher, not part of the `girpr` binary, shares no program code
with it — only logic-free leaf crates: the log policy, the named UTC timestamp
formats (the compact sortable stamp, the RFC 3339 spellings and chrono's default,
each with its own pinned spelling), the ordered-JSON/line-writing
mechanics (each tool keeps its own key order, event placement, value types,
escaping and boolean spelling), the digest hex mechanics,
the Sophon protobuf wire types (tags and field names only; every measurement,
validation and normalisation helper stays here),
the shared region values (ids, channel tuples and API bases only; every resolve
policy, override seam and URL builder stays here),
the Windows path-name and canonical-path mechanics (device names, trailing
dot/space, ASCII case fold, forward slash and verbatim-free canonicalization;
each tool passes its own rule flags), the retry schedule/sleep driver
(each tool passes its own rule, jitter and cap), the exit-table generation
mechanism (each tool supplies its own codes and meanings), the clap-error to
usage-code mapping (each tool passes its own usage code) and the audio-language
mechanics (each tool keeps its own alias map, sentinel and validation), plus the
test scratch-directory policy.** It talks to the real HYP + Sophon
APIs and writes a self-contained artifact bundle: a real `game_dir` fixture holding real files for the test-matrix
variants, every API response and manifest behind it, every chunk blob needed to
materialize the old file, the current file, and the patch between them, and
ground truth for the result.

The point: an agent or test can later run the main tool against `game/` and
assert, offline and by hash, that it produced `expected/` and fetched exactly
the chunks the artifact says it must fetch.

```powershell
# Capture a version pair
.\target\release\gircap.exe capture --biz hk4e_global --out artifacts

# Re-check the bundle from stored bytes, no network
.\target\release\gircap.exe verify --artifact artifacts\hk4e_global\<old>__<new>\<id>

# Rebuild old + new files from the retained chunks, no network
.\target\release\gircap.exe materialize --artifact <same dir>
```

Every flag and its default, and what each exit code means, are in
[the spec's CLI section](../../docs/gircap/spec.md#7-cli); this page is orientation only.

## Docs

| | |
|---|---|
| [`docs/gircap/spec.md`](../../docs/gircap/spec.md) | what it captures, from where, and the invariants it asserts |
| [`docs/01-artifact-schema.md`](docs/01-artifact-schema.md) | the bundle's byte layout and every field of every document |
| [`docs/gircap/implementation.md`](../../docs/gircap/implementation.md) | the crate's shape, its test strategy and its risks |
| [`docs/03-design-notes.md`](docs/03-design-notes.md) | why the awkward parts are the way they are |
| [`docs/04-bundle-differ.md`](docs/04-bundle-differ.md) | the cross-commit bundle comparison, and what it can and cannot see |

Start with the spec.

## Tests

The runner is **`cargo nextest`** — `cargo install cargo-nextest --locked`, or
the prebuilt release for the platform. The shared defaults are in
[`../../.config/nextest.toml`](../../.config/nextest.toml).

```powershell
cargo nextest run -p gircap   # no network
```

The HTTP mechanics tests live with the mechanics in the `gircap-http` package
(`cargo nextest run -p gircap-http`); the probe and negative cases, which depend
on gircap's own contracts, remain in this package.

The whole-capture shape checks are `#[ignore]`d and hand-run. They live in the
standalone package `tools/capture/manual-tests/`, which is not a workspace
member, so the workspace's `--all-features` gate cannot compile or link that
test target. Run them from the repository root with:

```powershell
cargo build -p gircap --bin gircap
cargo nextest run --manifest-path tools/capture/manual-tests/Cargo.toml --run-ignored only
```

Nextest runs **each test in its own process**; plain `cargo test` runs a
binary's tests as concurrent threads in one process. The suite is deliberately
safe under both: scratch trees get random names, the shared bundle is published
under a file lock, walk counters are thread-local, and child processes get their
test environment explicitly rather than by mutating the parent's. No test relies
on process exit to clean up its state. The difference is only in how often the
mock's world is built — once per test process under nextest, shared under
`cargo test` — not in what any case asserts.

**Doctests are not run**: nextest has no doctest support at all. This crate has
none, so nothing is lost.

## Artifact bundles

`capture` is the only command here that touches the network. Everything else —
`verify`, `materialize`, `list` — runs entirely from stored bytes, which is what
makes a bundle a **cache of the live world** rather than a build output.

**Where they live.** `--out` defaults to `./artifacts`, laid out as
`artifacts/<biz>/<old_tag>__<new_tag>/<capture_id>/`. The directory is gitignored:
bundles are large and regenerable, so they belong on disk, not in history.
The full tree and the role of each file are in
[the artifact schema](docs/01-artifact-schema.md); the served `*.manifest.zst`
archives are the only manifests fetched, alongside their decoded copies and
`.meta.json` / `.paths.tsv` sidecars. **This is the project location**: anything a
test or another tool is expected to rely on lives here.

**When to re-capture.** A bundle is out of date when the world moved or when
this tool moved:

- you need a version pair the existing bundles do not cover;
- `gircap`'s own output changed — a new document, a changed field, a bumped
  `schema_version` — and an existing bundle no longer represents what the tool
  writes today;
- a test wants a pair that only exists upstream now.

Do **not** re-capture merely to refresh a bundle you are not otherwise changing.
A capture downloads a large volume of blobs; doing that on a whim is the
difference between a quick loop and a slow one.

**Being efficient about it.**

- **Scratch first.** `--out <some temp dir>` writes exactly the same tree
  somewhere disposable. Iterate there: the repo stays clean and there is nothing
  to clean up afterwards. Use `--hyp-base` / `--sophon-base` against a local
  server when you only need to exercise the writer.
- **Promote when it settles.** Capture into `artifacts/` only once the bundle is
  good and you expect to re-use it — in practice, while `gircap` itself is not
  changing shape. A bundle in `artifacts/` is meant to be a stable fixture that
  other work depends on, not a scratch directory with a permanent name.
- **Check before you promote.** `gircap verify --artifact <dir>` must exit `0`.
  It is the cheapest possible answer to "is this usable", and it is what stops a
  later commit from discovering the problem.
- **Keep the pair in mind.** The default tags follow the branch head, so an
  unpinned capture tracks whatever upstream has moved to. Pin both when you want
  a specific pair, especially when the result is going to be kept; the
  resolution rule is in [the spec's "Version pair" section](../../docs/gircap/spec.md#34-version-pair-measured).

**Compatibility.** Every document carries a `schema_version`; the current value,
the fields it makes required and the pointer to the code constant that owns the
value are in [the artifact schema](docs/01-artifact-schema.md). A reader should
reject an unknown value rather than guess, and an older bundle is re-captured
rather than read with a default substituted for what nobody recorded. `verify`
reports what it cannot re-derive instead of refusing, so a bundle whose
`selfcheck` disagrees is a finding rather than an unreadable tree; a bundle
*missing a required document* is refused, because a fixture that half-answers a
question is worse than one that does not answer it. An older bundle is refused
outright — `gircap verify` names the command that produces a current one — and a
bundle whose selfcheck does not pass is not a fixture: re-capture it.

## Status

Complete. A live `capture` fetches and verifies the `game` manifests for the
pair, diffs them, writes the API responses and generated measurements, and
assembles a complete artifact. What each directory holds, and every field in it,
are in [the artifact schema](docs/01-artifact-schema.md); what the capture
asserts and why are in [the spec](../../docs/gircap/spec.md). The commands are `capture`,
`verify`, `materialize` and `list`.

A bundle you keep under `artifacts/<biz>/<old>__<new>/` should verify green
(exit `0`, selfcheck `pass`); `gircap list --root artifacts` reports each bundle's
own `selfcheck`, and `gircap verify --artifact <dir>` is the check. The class set
is a partition on the content, so
a file answers exactly one patch shape — the shapes and the assertions that
cover them are in
[the spec's invariants section](../../docs/gircap/spec.md#6-invariants-asserted-in-verifyselfcheckjson).
A class the budget refused is recorded as `over_budget` rather than dropped;
`--require-class` is the lever that makes an unmet class fatal.

The end-to-end check — replaying a bundle over loopback and running the real
`girpr` against a copy of `game/` — is automated but `#[ignore]`d for cost and
run by hand. It needs exactly one bundle. The procedure, its preconditions and
the per-capture assertions are in
[the spec's bridge section](../../docs/gircap/spec.md#8-consuming-the-bundle-with-girpr);
the harness is `girpr`'s `tests/artifact_repair_bridge.rs`, specified in
`girpr`'s `docs/05-artifact-bridge-spec.md`. From the repository root:

```powershell
# in the girpr package. Needs exactly one bundle and FAILS without one.
# optional: GIRPR_ARTIFACT_BUNDLE names one bundle explicitly
cargo build -p gircap   # so `gircap verify` runs instead of printing a skip
cargo nextest run -p girpr --run-ignored only -E 'binary(artifact_repair_bridge)'
```

The harness lives on the `girpr` side and **must**: `gircap` does not depend on
`girpr` and does not invoke it, so the check that `girpr` works does not couple
the two tools. The consumer never regenerates or repairs a bundle — it reads
`patchmaps/`, `expected/` and `game/`, and runs `gircap verify` as its
precondition.

The crate's shape, its test strategy and its risks are in
[`docs/gircap/implementation.md`](../../docs/gircap/implementation.md);
[`docs/03-design-notes.md`](docs/03-design-notes.md) holds the reasoning behind
the parts that look surprising, and
[`docs/04-bundle-differ.md`](docs/04-bundle-differ.md) is the instrument for
comparing two commits' bundles.

```powershell
# artifacts/hk4e_global/<old>__<new>/<id>/{api,manifests,diff,chunks,game,expected,patchmaps,verify}/
.\target\release\gircap.exe capture --out artifacts

# Metadata-only, against a local server (the testing seam)
.\target\release\gircap.exe capture --hyp-base http://127.0.0.1:8080 --sophon-base http://127.0.0.1:8080

# What is on disk. One `bundle` record per bundle, then one `summary`.
.\target\release\gircap.exe list --root artifacts
.\target\release\gircap.exe list --root artifacts --output json
```