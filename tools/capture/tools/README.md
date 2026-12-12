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
| `search.py` | the divide-and-conquer that finds which commits moved the output |
| `probe.ps1` | build one commit, capture it and fingerprint the result; rejects it if the captures disagree |
| `zz_probe.rs` | the capture driver, copied into `tests/` by `probe.ps1` |
| `zz_probe_arm.rs` | the same, plus the mock arming that produces degraded inputs |
| `mockpatch.py` | teaches the loopback mock to misbehave; anchored, refuses to half-apply |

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
`GIRCAP_MUTATION_SRC` (default `HEAD`), so probe that commit first.

Set `GIRCAP_PROBE_HOME` to choose the scratch root; it defaults to
`%TEMP%\gircap-probe`. A `git worktree` and a shared `CARGO_TARGET_DIR` live
under it, which is what keeps a rebuild cheap.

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