# 50 — Test-cache lock-file lifecycle design

- **Source:** follow-up triage promotion.
- **Goal:** both shared test caches (capture bundles, published manifests)
  have a coherent lock-file lifecycle: sweeps do not strand holders on
  unlinked inodes creating split-brain publishers, and lockless entries
  have a safe, defined reclaim rule.
- **Validate first:** map current lifecycle in both caches (who unlinks
  lock files, who may hold a returned handle while its lock is swept,
  pathname-reclaim safety for bundles vs manifests).
- **Planned changes:** implement the chosen design (options named in
  triage: never unlink lock files and accept empty-file litter, or
  age-based lockless reclaim, or equivalent) consistently across both
  caches, with the safety invariant that a tree a live handle may be
  reading is never pathname-reclaimed.
- **Tests:** parallel-process tests exercising sweep-vs-holder races in
  both caches.
- **Out of scope:** changing cache key derivation (tasks 38 and its
  review already landed those).
