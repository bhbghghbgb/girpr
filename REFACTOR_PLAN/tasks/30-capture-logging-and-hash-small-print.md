# 30 — Delete the redundant AppendFile wrapper; hash Sink consistency

- **Report:** F7 bullets 5–6, lines 474–484 (AppendFile wrapper,
  lines 474–480; `measure_decoded` direct `Md5::new`, lines 481–484).
  Guardrails: F12 per-binary log-contract tests, lines 678–684 (log
  *defaults* are contracts; this task changes no defaults).
- **Classification:** pure refactor / consistency. Two small commits;
  either can be dropped independently if validation surprises.
- **Goal:** gircap's `AppendFile` wrapper disappears (the shared log leaf
  already opens in append mode; girpr/girsync pass `File` directly), and
  capture-hash's one direct `Md5::new()` goes through the `Sink` its own
  file already uses elsewhere.

## Validate first

For AppendFile: confirm `crates/log::open_log_file` still opens in append
mode and `subscriber_for`'s opener bound still accepts a plain `File`;
confirm gircap's wrapper + opener wrapper are the only layers. For the
hash item: confirm the direct-`Md5::new` site is the only one in
`tools/` and that the `Sink` path computes the identical digest and
ceiling counting (its ceiling policy is local — do not move it into a
leaf).

## Plan (commits)

1. **Delete `AppendFile`** and its opener wrapper in gircap logging; pass
   `File` the way the other two programs do. Gircap's append-mode test
   stays — it tests the now-shared property.
2. **Route `measure_decoded` through `Sink`** (~15 lines), keeping its
   local ceiling counting and every returned value identical.

## Validation

- Capture logging and capture-hash suites (`cargo nextest`), clippy on
  touched crates. Per-binary log-file contract tests (all three programs)
  pass unchanged.

## Out of scope

- The log-initialization skeleton unification (task 31): this task is the
  pure-deletion groundwork; if the skeleton extraction turns out to want
  the wrapper gone first, that ordering is already satisfied. Do not
  parameterize the skeleton here.
