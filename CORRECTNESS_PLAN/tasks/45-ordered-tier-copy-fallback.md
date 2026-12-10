# 45 — Ordered-tier copy read-failure fallback symmetry

- **Source:** follow-up triage promotion.
- **Goal:** a read failure during an ordered-tier in-file copy falls back
  the same way the staged tier does (warn + count + download the chunk),
  instead of aborting the attempt.
- **Validate first:** confirm the asymmetry (ordered tier propagates the
  read error; staged tier falls back), and define the error classification
  the util-io leaf must expose (read vs write vs charge) without breaking
  its existing callers' contracts.
- **Planned changes:** plumb read-vs-write classification through the leaf;
  ordered tier treats read failures like staged read failures (fallback
  accounting identical), write/charge failures keep current behaviour.
- **Tests:** ordered-tier unreadable-source integration case; existing
  util-io and repair suites green.
- **Out of scope:** changing staged/temp tier behaviour.
