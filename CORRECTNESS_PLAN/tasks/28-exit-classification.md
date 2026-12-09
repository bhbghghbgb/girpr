# 28 — Exit-code classification edges

- **Report:** C-10, lines 532–536; S-14, lines 671–676. Guardrails:
  negatives, lines 1165–1171 (exit table + mapping precedents).
- **Goal:** environment failures classify as environment failures (write/
  runtime class), usage failures as usage — specifically tokio runtime
  construction failure is not exit 1, and fast-resume prepare-time I/O
  failures are not usage errors while the same failure at store time is
  exit 3.

## Validate first

Re-read `src/main.rs` runtime-build mapping (and README's exit table,
lines per A5), `src/repair/session.rs` prepare error mapping
(open/read-meta/snapshot) vs store-time mapping, and `crates/exit`
precedents for class choice. Confirm which prepare failures are genuinely
usage-class (corrupt record under `--resume` is documented exit 1 — keep)
vs plain I/O (permission/disk) misclassified today.

## Plan (commits)

1. **Runtime build (C-10):** map tokio runtime construction failure to the
   runtime/write exit class the table reserves for environment failure
   (confirm the exact code from README/`config.rs` exit definitions —
   do not invent one). Message must say environment/resource, not usage.
2. **Prepare classification (S-14):** split prepare errors: record-corrupt/
   wrong-revision under `--resume` stays usage (documented); open/read-meta/
   snapshot I/O failures (permission, disk) become the I/O exit class
   matching store-time. Keep `--fast-resume` discard semantics (task 30)
   orthogonal — classification only here, no lifecycle change.
3. **Tests:** unit-level mapping tests for each arm (inject failing open/
   read via existing test seams; runtime-build failure via the existing
   mapping point, not by actually exhausting resources); contracts still
   pin exit codes 0–5 unchanged in meaning.

## Validation

- `cargo nextest run -p girpr` (fast_resume root + contracts) and
  `crates/exit` suite if touched; clippy.

## Out of scope

- Redefining the exit table, clap remap behaviour (negative, correct),
  corrupt-row discard flow (task 30).
