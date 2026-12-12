# `gircap` bundle differ

The instrument behind [`docs/gircap/bundle-differ.md`](../../../docs/gircap/bundle-differ.md),
which is how it works and why. This file is how to run it.

Standard library only. Nothing here is part of the crate: `gircap` has no
dependency on these scripts and they have no dependency on the tool beyond
reading bundles and, for the probe driver, running the `gircap` binary.

## What each file is

| file | what it does |
|---|---|
| `bundle_differ.py` | **the instrument.** normalises a bundle and compares two of them, file-set first then byte-for-byte |
| `case_coverage.py` | the instrument behind [the spec's matrix and class section](../../../docs/gircap/spec.md#41-matrix-not-a-single-file): the class population, what the in-place repair would do with each captured file, and the candidate ranking. It carries **both** class sets so they can be compared, and it is gated against the artifact by `tests/case_coverage.rs` |
| `mutation_control.py` | proves the instrument: injects the kinds of change this tool's output has actually been through, and requires them all to be caught |
| `search.py` | the divide-and-conquer that finds which commits moved the output; it finds `probe.ps1` and `bundle_differ.py` beside itself |
| `probe.ps1` | build one commit, capture it and fingerprint the result; rejects it if the captures disagree |
| `zz_probe.rs` | the capture driver, copied into `tests/` by `probe.ps1` |
| `zz_probe_arm.rs` | the same, plus the mock arming that produces degraded inputs. **Broken against the current mock** (below) |
| `mockpatch.py` | teaches the loopback mock to misbehave; anchored, refuses to half-apply. **Broken against the current mock** (below) |

## What checks each file

Nothing here is checked by being imported — the crate's gate reaches these
scripts only as subprocesses, and only two of them:

| file | checked by |
|---|---|
| `case_coverage.py` | gated against the artifact it measures, in `tests/case_coverage.rs` (skipped, visibly, when no python is on PATH) |
| `bundle_differ.py` | smoke-gated in `tests/differ_smoke.rs`: volatile scrubbing reads identical, a content change is caught and named; the full mutation proof is `mutation_control.py`, hand-run (below) |
| `mutation_control.py` | hand-run only — it needs a cached probe fingerprint under `GIRCAP_PROBE_HOME`, which is external state the gate does not have |
| `search.py`, `probe.ps1`, `zz_probe*.rs`, `mockpatch.py` | hand-run drivers: they walk git history or patch a mock in a scratch copy, and are exercised only when someone runs a probe by hand |

The hand-run rows are not silent gaps to mistake for coverage: if a change
here matters, the run that proves it is the probe itself, and
`mutation_control.py` says so before its first assertion.

## Running it

```powershell
# one commit
pwsh -File tools/capture/tools/probe.ps1 -Commit <sha> -Profile default

# the whole history (caches; safe to re-run, safe to interrupt)
python tools/capture/tools/search.py

# prove the differ still works - run this after any edit to bundle_differ.py
python tools/capture/tools/mutation_control.py

# raw-first diagnosis: what actually moved, before any token scrubbing
python tools/capture/tools/bundle_differ.py save <bundle> --raw --out <dir>
python tools/capture/tools/bundle_differ.py diff <dir-a> <dir-b>

# compare the compressed .gz bytes themselves, not the decompressed payloads
python tools/capture/tools/bundle_differ.py fingerprint <bundle> --digest-gz
```

`mutation_control.py` mutates the fingerprint of the commit named by
`GIRCAP_MUTATION_SRC` — its first seven characters name the fingerprint
directory, so set it to a probed commit's sha and probe that commit first.
Unset or `HEAD` resolves via `git rev-parse --short=7 HEAD` (run from the
repo root derived from the script's own path, falling back to `HEAD` if git
resolution fails) to the current HEAD's 7-char sha.

Set `GIRCAP_PROBE_HOME` to choose the scratch root; it defaults to
`%TEMP%\gircap-probe`. A `git worktree` and a shared `CARGO_TARGET_DIR` live
under it, which is what keeps a rebuild cheap.

### `bundle_differ.py`

Modes are `fingerprint` and `save` (one bundle: the first path, plus `--out`
to write the fingerprint to a directory) and `diff` (two fingerprints: both
paths). A path that is not itself a bundle is searched for the directory
holding `MANIFEST.json`.

| flag | meaning |
|---|---|
| `--out <dir>` | with `fingerprint`/`save`, write the fingerprint files under this directory |
| `--out-root <dir>` | the `--out` root recorded in the bundle, scrubbed as run-local; defaults to the bundle path given |
| `--strict` | fail when `MANIFEST.json` or `verify/checksums.json` matched no exemption row |
| `--raw` | fingerprint without normalisation (`.gz` payloads are still decompressed, unless `--digest-gz`) |
| `--digest-gz` | compare `.gz` files by a digest of their compressed bytes instead of their decompressed payloads |
| `--limit <n>` | with `diff`, how many changed files get a byte-level detail account (default 40) |

Success exits `0`; a missing bundle and a `--strict` miss stop with a message
instead of a fingerprint.

### `case_coverage.py`

```
python tools/capture/tools/case_coverage.py <bundle-dir> [--section population|outcome|ranking|all] [--json]
```

`--section` selects one named section or all of them (the default).
`--json` prints the population and outcome sections as JSON for the gate;
ranking is printed as text only. The population and ranking sections read
the manifests the bundle carries for its two tags (`7.0.0` and `7.1.0` as
the script names them); the outcome section reads `patchmaps/`. A directory
with no `MANIFEST.json` exits `1` naming it; otherwise the exit is `0`.

### `probe.ps1`

Builds one commit in a detached worktree under the probe home, captures it
twice through the copied probe test, fingerprints both captures, and caches
the fingerprint only when they agree. It invokes `git`, `cargo` (a release
build of the `gircap` tests, then the probe under nextest), and `python`, so
all four must be on `PATH`. `CARGO_TARGET_DIR` is set to `<home>\target` for
the run, so dependencies compile once across commits.

| parameter | meaning |
|---|---|
| `-Commit <sha>` | required; the commit to probe, checked out detached in the worktree |
| `-Profile <name>` | cache label (default `default`); `gzip512` also passes `--gzip-threshold 512` to the capture, every other name only labels the cache and logs |
| `-Arm <spec>` | arm the mock for a degraded-input profile: `fail\|<needle>\|<status>\|<body>\|<times>` or `body\|<needle>\|<body>\|<times>` (see the broken-armed note below) |
| `-NoCache` | ignore a cached fingerprint for this commit and probe it again |

Prints `OK <short-sha>` and exits `0` on success, `CACHED <short-sha>` and
exits `0` when a fingerprint for the profile already exists and `-NoCache`
was not given. Failures are the last word on stdout, with the exit code:

| exit | word | meaning |
|---|---|---|
| `7` | `MOCKPATCH-FAIL` | `mockpatch.py` refused to patch the mock for an `-Arm` run |
| `2` | `BUILD-FAIL` | the release test build failed |
| `3` | `CAPTURE-FAIL` | the probe test failed |
| `6` | `NONDETERMINISTIC` | the two captures of the one commit disagree after normalisation; nothing is cached |

Fingerprints land in `<home>\fp\<profile>\<short-sha>` with a
`<short-sha>.done` marker beside them; captures in `<home>\caps\...` and the
run log in `<home>\log\<profile>-<short-sha>.txt`.

### `search.py`

```
python tools/capture/tools/search.py [--repo <path>] [--since <sha>] [--profile <name>]
```

`--repo` defaults to the repository root resolved from this script's own
path; `--since` is the baseline commit, included as index 0 (the default is
the first commit that ever touched `tools/capture/src`); `--profile`
(default `default`) is handed to `probe.ps1`. No copy step is needed to
probe: `search.py` runs the `probe.ps1` beside itself, and diffs with the
`bundle_differ.py` beside itself. Progress and boundaries persist in
`<home>\search-state.json`, so a re-run resumes from cached fingerprints. A
failed probe, a missing fingerprint, or a differ that keeps failing stops
the search with a message rather than a boundary list.

### `mutation_control.py`

Hand-run proof of the differ. It needs a cached `default`-profile
fingerprint under the probe home for the commit named by
`GIRCAP_MUTATION_SRC` (its first seven characters name the fingerprint
directory, so set it to a probed commit's sha and probe that commit first;
unset or `HEAD` resolves via `git rev-parse --short=7 HEAD` to the current
HEAD's 7-char sha). It exits `0` only
when every mutation is caught and the unmutated copy reads identical; any
miss, or a broken negative control, exits `1`. With no fingerprint cached it
stops with a message naming the probe command that produces one.

### The armed path is broken

`mockpatch.py` (invoked as `python tools/capture/tools/mockpatch.py
<file>...`, printing `<file>: patched` or `already patched` per file) and
the `-Arm` profiles built on it do not work against the current mock, and
are not coverage: the patcher targets the test shim
`tools/capture/tests/common/mod.rs`, whose anchors it no longer finds
anywhere, so it refuses and `probe.ps1` exits `7`; the arming probe
additionally calls mock methods the current mock does not provide. The
differ document states the same status and why. Until the patcher and
`zz_probe_arm.rs` are repointed at the live mock in
`tools/capture/test-support/src/server.rs`, an `-Arm` run produces no
capture.

### Environment

The probe home variable is read by `probe.ps1`, `search.py` and
`mutation_control.py`; the rest are read by the copied probe tests
(`zz_probe.rs`, and `zz_probe_arm.rs` where noted). `probe.ps1` sets the
`GIRCAP_PROBE_*` values itself for the runs it drives.

| variable | meaning |
|---|---|
| `GIRCAP_PROBE_HOME` | scratch root: worktree, target dir, captures, fingerprints, logs, search state (default `%TEMP%\gircap-probe`) |
| `GIRCAP_PROBE_OUT` | required by the probe tests: directory the captures are written into |
| `GIRCAP_PROBE_N` | number of captures per probe; the probe tests default to `1` when unset, and `probe.ps1` always sets `2` |
| `GIRCAP_PROBE_ARGS` | extra capture flags, space-separated (how `gzip512` passes its threshold) |
| `GIRCAP_PROBE_ARM` | armed probe only: the `-Arm` spec; the first non-empty `;`-separated entry is used |
| `GIRCAP_PROBE_ALLOW_FAIL` | presence (any value) lets a capture exit non-zero without failing the probe; `probe.ps1` sets it only for `-Arm` runs |
| `GIRCAP_MUTATION_SRC` | `mutation_control.py` only: commit whose cached fingerprint is mutated (default: unset or `HEAD` resolves via `git rev-parse --short=7 HEAD` to the current HEAD's 7-char sha, falling back to `HEAD` if git resolution fails — set it to a probed commit's sha) |

## The rules that make it mean something

1. **Never compare one binary to itself and conclude "nothing changed".** That
   is `tests/bundle_diff.rs`'s job, and it is blind by construction to a change
   applied uniformly to every capture. This tool exists to compare *across*
   binaries.
2. **Prove the differ before trusting it.** `mutation_control.py` is that proof,
   including the negative control: an unmutated copy must read identical, or a
   harness that always fires would prove nothing.

They exist because the failure mode is real: a volatile value recorded throughout
a bundle can make unrelated commits look like they changed many documents, and a
self-check that only ever compares one binary to itself cannot find a field that
one binary happens to share with itself.

## Before changing `bundle_differ.py`

Re-run `mutation_control.py`. If a new exemption matches nothing, the differ
fails rather than quietly comparing nothing — that is deliberate, and it is the
same rule `tests/bundle_diff.rs` states about its own exemptions. The cheapest
way to find a missing volatile field is to diff **raw** first: `save --raw` and
compare captures before normalising anything, and read what actually moved.