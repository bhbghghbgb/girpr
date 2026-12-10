# 48 — Refund write-meter charges after a failed publish

- **Source:** follow-up triage promotion.
- **Goal:** when publishing a verified hotfix file fails after the
  pre-publish charge succeeded, the write meters refund the charged bytes
  so settled/live figures only count what landed.
- **Validate first:** trace the publish path and its failure modes
  (atomic-persist failure, temp-keep, re-read mismatch) and define what
  "landed" means for each; confirm the fetch crate hook API is where the
  charged-bytes signal must be plumbed.
- **Planned changes:** plumb charged bytes / landed signal through the
  publish hook; refund on the failure arms that did not land, keep charges
  on arms that did; keep the ceiling-refusal refund from the earlier fix.
- **Tests:** per-failure-arm meter assertions (settled/live back to
  pre-charge values where nothing landed).
- **Out of scope:** changing ceiling semantics themselves.
