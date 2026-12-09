# 08 — `pinned_seed` and stamp resolution strictness

- **Report:** N-08, lines 107–112; N-09, lines 113–121. Guardrails:
  negatives, lines 1109–1118, 1115–1118.
- **Goal:** `pinned_seed` accepts exactly the version shapes the rest of the
  system accepts (no `&`/`{` smuggling into task 07's builder, no leading-dot
  oddities) and rejects the rest; stamp resolution dedups non-consecutively,
  never silently drops wanted rows, and cannot escape the metadata prefix.

## Validate first

Re-read `app/dispatch/src/metadata.rs` (`pinned_seed` take(3)-before-filter,
stamp `dedup()`/`filter_map`, path concatenation) and
`minor_version` in `dispatch.rs` (leading-zero acceptance). Probe the cited
inputs (`"7..2"`, `".7.2"`, `"7.2.0&evil=1"`, `"07.02"`, non-consecutive
duplicate stamps, `../../x.json` config path) against current code.

## Plan (commits)

1. **`pinned_seed`:** parse strictly — split into components, require the
   numeric/dot shape of a real version, filter empties *before* counting,
   accept leading zeros consistently with `minor_version` (decide once,
   apply in one place both call). The patch component's role stays as-is
   unless validation shows the raw string's later use (task 07) needs it
   encoded/sanitised — don't widen this task into URL building.
2. **Stamp resolution:** dedup by identity (set-based, order-preserving),
   not consecutive-only `Vec::dedup`; a row with missing/non-string
   `MetadataPath` that was *wanted* is an error, not a silent drop (rows
   excluded by region filtering may still be skipped — keep that
   distinction explicit); validate the config path (no `..`, no absolute,
   stays under the metadata base prefix) before concatenation, failing
   closed like the downstream gates expect.
3. **Tests:** all probes above; legitimate multi-region/multi-row stamp
   sets resolve identically to today (pin with a table-driven test);
   `07.02`-style versions behave per the chosen rule consistently in both
   `pinned_seed` and `minor_version`.

## Validation

- `cargo nextest run -p girpr-dispatch`; clippy on touched crate.

## Out of scope

- Dispatcher URL template/validation changes (task 07); descriptor/CDN
  hygiene (task 09).
