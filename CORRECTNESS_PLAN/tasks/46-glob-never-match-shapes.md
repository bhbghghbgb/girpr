# 46 — Refuse never-matching glob components

- **Source:** follow-up triage promotion.
- **Goal:** glob patterns that can never match a canonical relative path
  (`..` components, brace-alternate spellings that normalize away) are
  refused at compile time on both include and exclude sides, in the shared
  filter compiler both tools use.
- **Validate first:** probe which spellings still compile-but-never-match
  after the earlier glob-shape fix (dot components, `..`, brace forms,
  character-class edge spellings), and correct the normalization doc
  overclaim about character classes found in review.
- **Planned changes:** bracket/brace-aware normalization or refusal in the
  shared compiler; written spelling preserved for fingerprints as before;
  girsync and girpr behaviour identical.
- **Tests:** per-shape compile-refusal and round-trip tests in the filter
  crate and both consumers.
- **Out of scope:** changing glob semantics for spellings that do match.
