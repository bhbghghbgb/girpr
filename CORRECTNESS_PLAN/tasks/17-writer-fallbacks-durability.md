# 17 — Writer fallbacks, special files, durability decision

- **Report:** R-08, lines 289–293; R-09, lines 294–299; R-10, lines 300–304;
  R-11, lines 305–310. Guardrails: negatives, lines 1001–1003, 1027–1030.
- **Goal:** staging read/seek failures fall back to download instead of
  aborting the file; special-file targets can't block a worker slot on open;
  silent writer paths stop being silent; and the durability gap is either
  closed or becomes an explicit, tested contract.

## Validate first

Re-read `inplace.rs` staging read path vs temp's fallback
(`temp.rs:518-556`, the model), `repair-policy` mode resolution vs the
`File::open`-first sites in `scan.rs`/`temp.rs`/`check.rs`, the `jobs.rs`
fold catch-all, and the root-open error detail levels. Confirm current
`flush()`-only durability at temp rename and in-place write sites, and what
README/REPAIR_FLOW promise about crash safety.

## Plan (commits)

1. **Staging fallback (R-08):** staged read/seek errors (short reads,
   allocation failure) fall through to the download path like a hash
   mismatch does, with the same accounting as temp's fallback. Keep genuine
   local-disk errors visible in logs.
2. **Special files (R-09, Unix):** stat-and-refuse/reclassify non-regular
   targets *before* `File::open` at scan/temp/check entry points, matching
   repair-policy's resolution. Windows behaviour must not change (primary
   target); gate tests with the repo's existing host-capability patterns.
   If validation shows a site already stats first, pin it and move on.
3. **Silent paths (R-10):** the jobs fold catch-all gets a counter/log
   (unreachable today — make it loudly unreachable, e.g. debug-assert +
   counted other), and root-open fallback detail reaches the user warning
   at WARN without dumping internals.
4. **Durability (R-11) — decision point:** either (a) `sync_all` on the
   file before rename/promotion plus parent-dir sync where the platform
   supports it, sized to what an HDD repair tool should promise; or
   (b) keep flush+rename and state the non-guarantee precisely in README/
   REPAIR_FLOW with a pinning test for process-atomicity (rename) vs the
   documented crash caveat. Judge by what the docs currently promise
   users; if the promise is unclear, implement (a) for the temp-rename
   path only (cheapest correct core) or report blocked — don't do nothing
   silently.

## Validation

- `cargo nextest run -p girpr` repair subsets; clippy. R-09 Unix tests are
  host-gated skips on Windows — say so in the summary, don't claim they ran.

## Out of scope

- Fast-resume/stat-guard freshness (tasks 29–31, where mtime residuals are
  documented), atomic-write helper redesign.
