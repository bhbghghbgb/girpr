# T13 — Build one folded placement index

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Replace the O(rows × base_files) case-folding scan in persistent placement with
one folded index built once, without changing which asset matches which base
file.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:293-301` — F27, the per-call
  lowercase allocation, the nested scan and the folding rule to preserve.
- `docs/07-workspace-optimization-research.md:57-60` — A7, first-match ordering
  is published behaviour.
- `docs/07-workspace-optimization-research.md:28-33` — A3, published bytes.

## Boundary / approach

`app/persistent-plan/src/placement.rs:53-57` allocates a lowercased `String` on
every call; `:76-90` calls it for every key of `base_md5_by_rel` and again for
each dispatcher row (`plan.rs:58`). The map is built from every base file at
`src/repair/persistent.rs:230-245`. Build one folded `HashMap<String, &str>`
once, giving O(N+M) with one allocation per key instead of N×M.

Preserve exactly two rules from F27:

- "first folded match wins" — the indexed lookup must return the same entry the
  linear scan would have returned, including collisions;
- `fold_ascii_case(rel, true)` — Windows-style folding on **every** host. Do not
  substitute `util_path::path_key`, which folds only on Windows.

## Guardrails

- Selection order and the chosen paths are byte-identical on all fixtures.
- Windows-style folding applies regardless of host.
- No change to the public plan output or error text.
- No references to this package or the report.

## Proposed commit breakdown

1. Build the folded index once and use it in the placement lookup, with tests
   for collision order and non-Windows hosts.
2. Measure the scan reduction; keep as a single commit if small.

## Validation

- Relevant `cargo nextest run` targets for persistent-plan and repair are green.
- A fixture with two base files folding to the same key reports the same winner
  as before.
- Verify on a non-Windows host that folding still uses the Windows rule.
- Report the lookup count reduction before/after.

## Done when

Placement is O(N+M) with a single folded index, and first-match order and
cross-host folding are unchanged.
