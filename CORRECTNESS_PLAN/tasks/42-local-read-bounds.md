# 42 — Bound unbounded local whole-file reads

- **Source:** follow-up triage promotion (merged follow-ups on remaining
  whole-body buffering and unbounded on-disk mirror reads).
- **Goal:** no normal run path allocates memory proportional to an unbounded
  local file read; every whole-file local read is either size-capped while
  streaming, streamed, or explicitly bounded by a checked size.
- **Validate first:** audit the sites named at triage — mirror and base-hash
  reads via `contained_join` in the persistent planning path, the check-phase
  mirror read, and whole AV source+destination reads in the AV move path —
  plus a repo-wide grep for remaining unbounded whole-file reads
  (`fs::read`, whole-body buffering) outside test code. Reproduce the
  allocation shape (oversized local file accepted whole) before fixing.
- **Planned changes:** cap or stream each site found, mirroring the network
  buffered-read caps landed earlier (refuse the piece that crosses the cap
  before appending; over-cap is the existing fatal/usage class for that
  path, not a silent truncation). Keep legitimately small inputs (config,
  stamps) on their existing bounded readers.
- **Tests:** per-site over-cap and exactly-at-cap tests; existing suites for
  touched crates green.
- **Out of scope:** capture/sync tool local reads unless the audit shows the
  same unbounded shape reachable from product runs; changing file formats.
