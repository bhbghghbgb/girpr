# The bundle differ — comparing bundles across commits

`gircap`'s own gate (`tests/bundle_diff.rs`) compares **captures of one
binary against each other**. That catches a change that is *non-uniform* — a row
that flips depending on which worker woke first — and it is blind by
construction to a change applied **uniformly to every capture**. This is the
instrument for the cross-binary version of that question: it captures the same
fixture at two different commits and compares the results.

The tool is `tools/capture/tools/bundle_differ.py`. It has no dependencies beyond
the Python standard library, and it reads bundles; it never runs `gircap` itself
(the probe driver builds a commit and runs the binary). Read
[the bundle differ manual](../../tools/capture/tools/README.md) for how to run it.

Which gate to reach for is in
[§3 of the design notes](../../tools/capture/docs/03-design-notes.md#3-the-gates-and-what-each-one-cannot-see).
This document owns the instrument's mechanism — what is compared, what is
scrubbed or exempted, how it is proven, and how the search is driven; the design
notes own the side-by-side comparison of the gates and their blind spots.

---

## 1. What is compared

A bundle is captured twice from one commit, against the crate's own loopback
mock (the gircap-only `test-support/` library, reached through the thin
`tests/common/mod.rs` shim as `common::World::all_shapes()`). Each capture is walked,
every file read, and:

| step | what |
|---|---|
| gunzip | `.gz` payloads are decompressed before comparison |
| scrub | the run-local tokens (§2) are replaced, **in place on the raw bytes** |
| exempt | the cascade digests (§3) are blanked, per named document |
| compare | two fingerprints are compared file-set first, then byte-for-byte |

Scrubbing rewrites bytes, never JSON. It does not round-trip through
`serde_json`, so key order, indentation and every other byte are still compared:
a reformatted `MANIFEST.json` still fails.

## 2. The run-local tokens, and how the list was arrived at

Not assumed — **discovered**, by capturing twice from one binary and diffing
*without* normalisation first. The raw diff of captures of one binary is a
fixed set of documents:

```
  api/requests.ndjson            ts, elapsed_ms
  MANIFEST.json                  argv's --out; its own digest row; bytes_on_disk
  README.md                      "N B on disk"
  verify/checksums.json          digests of those above; total_bytes
```

which is the cascade, exactly as `tests/bundle_diff.rs` documents it. After
scrubbing those documents, captures of one binary are identical — which is the
check that the normalisation is not vacuous, and it is re-run for **every** commit
probed (see §5).

`verify/selfcheck.json` does not appear in that raw diff: A16 states a file
count, not a byte total, so nothing in the document moves between two captures
of one binary. The gate's behaviour is the reference behaviour stated here:
`selfcheck.json` is **not** one of the derived paths (`DERIVED_PATHS` in
`tests/bundle_diff.rs` names only `api/requests.ndjson`, `MANIFEST.json` and
`README.md`), and after scrubbing it is compared byte-for-byte.

The Python differ's status is wider, and is stated so it is not mistaken for
the gate: its `DERIVED` set also names `verify/selfcheck.json`, so the digest
rows that name it are blanked in `MANIFEST.json` and `verify/checksums.json`
along with the other volatile paths. Its prose blank for the document — the
byte total preceding `B, every digest re-hashed` — matches nothing a current
emitter writes (the A16 forms in `src/emit/index.rs` state the file count
only), so on a current bundle that blank is inert and the document itself is
compared byte-for-byte after scrubbing, as in the gate. The blank is left in
place because the search probes historical commits whose emitters did write
that byte total; it is dead for current captures, not deleted here.

| token | where it appears |
|---|---|
| the capture id | the bundle directory's own name |
| the `--out` root | `MANIFEST.json → capture.tool_argv` |
| RFC 3339 instants, both precisions | `ts` (ms) in the log, `captured_at` / README (s) |
| `elapsed_ms` | every request row |
| `127.0.0.1:<port>` | **see below** |

### The one that bit, and why it is worth writing down

The mock binds `127.0.0.1:0` and takes an ephemeral port. That port is
**recorded throughout the bundle**: `MANIFEST.json → biz.hyp_base`, every
`getBuild` body's `url_prefix`, every `manifests/*/*.meta.json`, every
`patchmaps/*.json` chunk URL, every `api/error_shapes.json` URL, and every row
of `api/requests.ndjson`.

Captures of **one** binary share a mock, so the port matched and the
self-check passed — the trap only opens when you compare **different commits**,
which is the only thing this differ is for. A volatile field shared by both ends
can then make unrelated commits look like they changed many documents.

Fixing the token in the bodies removes that false signal, leaving the residue
below: the *digests* of those bodies, recorded in `MANIFEST.json` and
`verify/checksums.json` — content that compares equal after scrubbing has a
digest that does not.

The residue is handled by **detecting** which files carry a run-local value,
rather than by listing them:

```python
volatile = {rel for rel, b in raws.items() if b"127.0.0.1:" in b or rel in DERIVED}
```

A set of files qualifies under the mock, and the digest rows for exactly those
are blanked. This detection is the Python differ's own: the gate captures twice
through one mock instance, so the port is the same in both captures and needs
no scrubbing there, and its derived rows are the fixed `DERIVED_PATHS` list
(§3). All the others — every chunk blob, every assembled `game/`
and `expected/` file, every `diff/` and `manifests/` document — keep their
digests compared, which is most of the signal a change would show up in.

**The general lesson, and the reason this paragraph exists:** a self-check that
only ever compares one binary to itself cannot find a volatile field that one
binary happens to share with itself. Every exemption here was proved by the
mutation control in §4, and every *other* volatile field by a diff that was
taken raw first.

## 3. The cascade exemptions

`api/requests.ndjson` is not byte-reproducible, and several documents record its
digest. So does every file that embeds the port. For those, the digest row is
blanked rather than compared:

The gate's exemptions, which are the reference behaviour, are:

| document | what is blanked |
|---|---|
| `MANIFEST.json` | the `files[]` digest triple of the `api/requests.ndjson` row; `bytes_on_disk`; the `tool_argv_raw` argument carrying the `--out` root |
| `README.md` | the `N` in "… B on disk" |
| `verify/checksums.json` | the digest triples of the derived rows (`api/requests.ndjson`, `MANIFEST.json`, `README.md`); `total_bytes` |

Every other byte in those three documents is still compared, and every byte of
every other document — `verify/selfcheck.json` included (§2). The Python
differ blanks a wider set in the two digest-carrying documents: the rows for
its whole volatile set (its `DERIVED` paths, `verify/selfcheck.json`
included, plus every file whose bytes carry the mock's port), not only the
gate's rows. That wider blanking is the one disagreement between the two
normalisers; the documents themselves are scrubbed and compared the same way.

The crate's per-document pins catch drift *within* one
binary and this catches drift *across* commits; the two mechanisms are
complementary — neither replaces the other.

The exemption list **must match something**, or the comparison fails rather than
quietly comparing nothing: the gate asserts its derived-row, number and prose
blanks matched (its `tool_argv_raw` blank is not asserted — a missing field is
left unchanged for `schema.rs` to pin), and the Python differ's `--strict`
asserts at least one row was blanked in each of `MANIFEST.json` and
`verify/checksums.json`.

### A note on `encoding: gzip`

For a gzipped document, `files[].bytes` and its digests are the
**decompressed** size and digest, not the `.gz` bytes on disk. That rule — and
the compression decision itself — is owned by
[`artifact-schema.md`](artifact-schema.md#15-verifychecksumsjson) and the
gzip rule in the `gircap-hash` crate doc (`tools/capture/hash/src/lib.rs`);
this note keeps only what it means for the differ.

So the compressed bytes are **not** part of the recorded contract at all, and
comparing `.gz` payloads decompressed is the right granularity. If a change ever
does alter how the `.gz` is produced, compare the compressed bytes directly with
`bundle_differ.py --digest-gz` on a bundle that has them; to produce one under the
instrument, use the `gzip512` profile, which lowers `--gzip-threshold` (§6). The
default probe profile never takes the `.gz` path.

## 4. Proving the differ works

A differ that scrubs too much reports "identical" for two different bundles,
and every conclusion drawn from it is then worthless. So the kinds of
change listed in `tools/mutation_control.py` are injected into a known
fingerprint, and the differ is required to catch each one:

```
  CAUGHT  stored_as filled in on an api row
  CAUGHT  a request header value changed
  CAUGHT  a chunk blob's bytes changed
  CAUGHT  an assertion's wording narrowed
  CAUGHT  a document added
  CAUGHT  a document removed
  CAUGHT  attempts=2 on a probe row
  CAUGHT  bytes_in set on a 404 row
  CAUGHT  paths.tsv rows reordered          (sort drift)
  OK     unmutated copy reads identical
```

The unmutated copy is the negative control, and it is the one that matters: a
harness that always fires proves nothing.

Each mutation asserts its own precondition first — that the fixture really
contains the string it is about to change — so a mutation cannot pass by quietly
doing nothing. That is not hypothetical: a wording mutation once asserted
against text this bundle does not contain, and failed on its own precondition
rather than silently "passing".

## 5. The per-commit guard

Every probed commit must produce agreeing fingerprints across captures,
or the probe is rejected and no fingerprint is cached. That is what stops a
badly-normalised commit from entering the search as a false boundary — the
failure mode where one commit looks like it changed the output because its
`elapsed_ms` happened to be slightly wider.

## 6. Profiles, and what each one can and cannot see

One profile, `World::all_shapes()`, produces a bundle covering
every document type the tool writes — the same `api/`, `manifests/`, `diff/`,
`patchmaps/` set and chunk blobs as a captured bundle.

It is small, deterministic, offline, and produces the whole document surface —
which is what makes a commit-by-commit search affordable. It is also a *healthy*
capture, and a healthy capture cannot see several things:

| not seen | why | how it is covered |
|---|---|---|
| the `.gz` write path | the synthetic manifests are below the default threshold, so nothing is ever gzipped | a second profile with a lowered `--gzip-threshold` |
| a mis-served chunk | every blob the mock serves is a real zstd frame | **not covered — the armed path that would serve non-frame bytes is broken (below)** |
| a non-2xx on the retryable path | the world answers 200, and the probes' 404s go through `observe`, which read the body regardless | **not covered — the armed path that would answer 503/429 with a body is broken (below)** |

**The armed profiles are broken against the current mock and are not
coverage.** The live mock is `impl Mock` in
`tools/capture/test-support/src/server.rs`, serving through axum routes;
`tools/capture/tests/common/mod.rs` is a thin shim that re-exports that
library and defines no `impl` and no `serve` of its own. The armed path
patches the shim: `probe.ps1 -Arm` runs `tools/capture/tools/mockpatch.py`
on the worktree's `tests/common/mod.rs`, and the patcher's anchors — the
`#![allow(dead_code)]` line, `impl Mock {`, and either of the two historical
`serve` dispatch shapes — are none of them present in the shim. The patcher
refuses rather than half-applying, and `probe.ps1` reports that as exit `7`;
an armed run never reaches a capture. The arming probe
(`tools/capture/tools/zz_probe_arm.rs`) also calls `arm_fail`/`arm_body` on
the mock and `_probe_reset` through the shim, none of which the current
mock provides. Until the patcher and the arming probe are repointed at the
live mock, degraded-input profiles produce nothing and the two rows above
stay uncovered. The ordinary and `gzip512` profiles are unaffected: they
never patch, and their fingerprints come from the repository's own mock.

Two requirements any repoint must keep, both learned from runs that failed
for exactly these reasons:

- **The needle is matched against the whole request target, path *and* query.**
  The negative probes share their *paths* with the metadata capture
  (`/sophon/getBuild`, `/hyp/getGameConfigs`), so a path-only needle cannot tell
  "the capture asked for this" from "the probe asked for this on purpose". A
  needle of `/chunk/` is not sufficient either: it also selects the 404 probes,
  which live under the same prefix — so it would measure `observe`, which already
  reads the body regardless, rather than the path under test.
- **Armed rules are re-armed between the probe's captures.** Otherwise a later
  capture meets a mock that has already spent its one armed answer, the
  captures legitimately differ, and the determinism guard rejects the commit
  for a reason that has nothing to do with the tool. The guard is right to
  reject; the instrument was wrong.

The patcher's remaining property is worth keeping in a repoint: each anchor
must match exactly one line, exactly one dispatch shape must match, the
inserted block's braces must balance, and every anchor must survive the
write — a check that cannot fail is not a check, which is the lesson §4's
negative control teaches, applied to the instrument rather than to the tool.
The patcher is applied only for the armed profiles, never for the ordinary
search, so every ordinary fingerprint was produced by a mock byte-for-byte
the one in the repository.

## 7. The search, and why it is not a sweep

Two captures of one binary tell you nothing about history. Comparing every
adjacent pair would. So a boundary is found by divide and conquer, using a
predicate that is monotone:

> P(lo, hi) — "some change lies in (lo, hi]" — is true **iff** F(mid) ≠ F(lo).

One probe of the midpoint splits the interval and proves one half boundary-free.
For *k* boundaries among *n* commits that is O(k·log(n/k)) builds instead of n−1,
and the results are cached, so a re-run costs nothing.

Rules the search must follow, both learned the hard way:

- **A split that finds a difference must search both halves; only a split that
  finds equality may discard one.** A search that pops one interval and pushes
  one back is a binary-search *chain* rather than a tree: it follows one branch,
  abandons the other, and reports one boundary having examined half the range.
- **The index bound is `n - 1`.** Seeding the frontier at `(0, n)` makes the leaf
  branch read `commits[n]`, one past the end. That crashes *after* resolving most
  of the tree, leaving one interval unexamined — and it is the crash, not the
  gap, that gets noticed.

Both are the same shape as the differ's own false positive: an instrument that
reports a result rather than failing.

## 8. Validated against the real bundles, not only the mock

The mock is convenient and deterministic; it is also not the thing anybody
reads. So the same differ was run over the reference bundles, with no build at
all. Comparing captures of the same world — an earlier capture against a later
one — showed the same small set of volatile documents changing.

These are recorded outcomes, not a recipe and not a standing claim about
today's bundles: the bundles compared were snapshots under `artifacts/` of
the kind `docs/gircap/spec.md` §4.1 describes. The property to re-check is
the same either way — a small set of documents moves on a capture of the
same world.

The volatility floor recorded for a real capture was that small set of
documents, close to the mock's volatility floor — close enough to be a check
on the normaliser rather than a coincidence:

| document | why it moves on a live capture |
|---|---|
| `MANIFEST.json` | `tool_argv[0]` is the binary's own path — `target\debug\…` vs an absolute path |
| `api/error_shapes.json` | the CDN's per-request `RequestId`, echoed in the recorded 404 body |
| `api/requests.ndjson` | `ts`, `elapsed_ms`, and CDN response headers |
| `verify/checksums.json` | the digests of those above |

`api/error_shapes.json` is the one the mock does **not** need to exempt — its
`RequestId` is a constant there — which is exactly why it is worth running the
differ over real bundles once: a live capture has an extra volatile document
compared with a mock capture, and a gate that only ever sees mock captures will
not know that.

The recorded finding was: **every chunk blob, every assembled
`game/` and `expected/` file, every `patchmaps/`, every `diff/`, every
`manifests/` document was byte-identical across the captures of the same
world taken at different times.** That is the property worth re-checking
after any change to the writer, and it is a cheap check — no build required.

## 9. Cost

| | |
|---|---|
| commits built for the search | a few midpoints and leaves, for a few boundaries among many commits |
| commits built for the degraded-input pairs (armed profiles, currently broken — §6) | one before/after pair per degraded input, when they run |
| what a sweep would have built | one build per adjacent pair |

That ratio is the whole argument for §7: O(k·log(n/k)) behaving as advertised,
rather than one build per adjacent pair.

Sharing one `CARGO_TARGET_DIR` across the worktrees is what makes a per-commit
build affordable at all: dependencies are compiled once and only `gircap` itself
is rebuilt. On a small machine builds do not run concurrently anyway — cargo
takes a target-directory lock — so this is deliberately serial.

## 10. Reproducing it

How to run every tool in this directory — invocations, flags, environment
variables, exit codes and preconditions — is owned by
[the bundle differ manual](../../tools/capture/tools/README.md#running-it),
which states them once; this document does not restate them. The one local
rule worth repeating here is the proof obligation: after any edit to
`bundle_differ.py`, run `mutation_control.py` (§4) before trusting a result
from it.

The driver checks out each commit in a `git worktree`, copies in the probe, and
leaves the build cache alone. No packet leaves the host: the mock is the only
listener and binds `127.0.0.1:0`.

## 11. What this instrument does not establish

- **It is not the crate's own suite.** `cargo nextest run` is what proves the
  code is correct; this proves what the bytes say. They are different questions
  and neither substitutes for the other.
- **It compares mock captures, not live ones.** A change that only manifests
  against the real CDN — a header the mock does not model, a body the mock
  cannot produce — is out of reach by construction. A change to the wire needs a
  live check as well.
- **"Identical" means identical to this fixture.** A mock bundle
  exercises the same document surface as the reference, but it does not
  exercise scale, and a difference that only appears at full manifest size would
  not show up here.
- **`--jobs > 1` is not swept.** Every probe pins `--jobs 1`, because `seq` is
  reserved at issue time and chunk-row *order* in the request log genuinely varies
  at higher concurrency. That is real, and it is not what this measures.
- **Non-default flags are not swept.** `--no-chunk-blobs`, `--audio`,
  `--per-class > 1`, `--max-download-bytes` and `--probe-tags` are out of scope.
  A low `--gzip-threshold` is the one exception, for the case in §3.
- **It sees the bundle, not the contract.** A field that was wrong in the same
  way at both ends is invisible to any before/after comparison. Fixing that needs
  a written expectation, which is what the crate's own per-document pins are.
