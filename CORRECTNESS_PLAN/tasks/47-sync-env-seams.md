# 47 — Remove test env seams from the shipped sync binary

- **Source:** follow-up triage promotion.
- **Goal:** the sync binary's shipped code paths cannot be altered by
  `GIRSYNC_TEST_*` environment variables, mirroring the earlier removal of
  the analogous seams from the girpr fast-resume writer.
- **Validate first:** inventory every `GIRSYNC_TEST_*` reader reachable from
  the shipped binary (config, cache write, scan), and which tests depend
  on each seam.
- **Planned changes:** delete the production env readers or gate them
  `#[cfg(test)]`; tests that relied on them move to explicit injected
  settings (the test-hooks data path already exists for most).
- **Tests:** a pinning test proving the former variables are inert in the
  shipped paths; full sync suite green under nextest and threaded cargo
  test.
- **Out of scope:** renaming the remaining internal test-hook settings.
