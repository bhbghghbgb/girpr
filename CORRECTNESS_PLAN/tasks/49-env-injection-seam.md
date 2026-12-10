# 49 — Env-injection seam for checked-form construction

- **Source:** follow-up triage promotion.
- **Goal:** in-process callers (and the ~50 in-process CLI tests) can supply
  endpoint/base environment values as data instead of the checked-form
  constructor reading ambient process env, so polluted shells cannot fail
  in-process tests opaquely.
- **Validate first:** trace how the checked-form constructor resolves
  `GIRPR_*_BASE` today and every production caller that must keep reading
  the real environment exactly once.
- **Planned changes:** an explicit env-source parameter with the production
  entry point passing the process environment; validation, precedence, and
  error classes unchanged. Migrate the affected in-process tests to pass
  an empty/controlled source.
- **Tests:** in-process CLI tests pass under a polluted parent env;
  binary behaviour unchanged.
- **Out of scope:** changing which variables are read or their precedence.
