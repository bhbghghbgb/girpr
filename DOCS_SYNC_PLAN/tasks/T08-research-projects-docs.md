# T08 — Research-project documentation

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Sync the three research documentation trees: make each tree's authority clear,
correct the known contradictory counts and broken citations, check every live
URL and every `File.cs:NNN` claim against the pinned local clones, and preserve
the original measurements as evidence rather than silently rewriting them.
This is one task by project family, not three small link fixes.

## Findings references (read only these)

- `FINDINGS.md` §7 — all research files, authority ranking and duplication.
- `FINDINGS.md` §8.2–§8.4 — unpinned links, live endpoints, no-URL citations,
  the control characters and the missing `Properties/` path segment.
- `FINDINGS.md` §9 — pinned revisions and upstream rename.
- `FINDINGS.md` §10 — cross-cutting risks.

## Boundary / approach

This task owns the Markdown under `tools/persistent-sophon-research/`,
`tools/persistent-launch-research/` and `tools/sophon-minimal-research/`
(including `samples/FIXTURES.md`, `notes/`, `notes-short/`, `logs-short/` and
`snapshots-short/`), plus explanatory comments/docstrings in the Python scripts
inside those trees. It does not edit core docs (T01–T03), tool Rust code
comments (T05/T07), or `tests/fixtures` README (T10).

- **Authorities.** Full Sophon report `README.md` + `CHANNELS.md` own the
  dispatcher/Sophon answer; `samples/FIXTURES.md` owns fixture digests;
  `persistent-launch-research/notes/*.md` own findings and `notes/PROCESS.md`
  owns procedure; `sophon-minimal-research/README.md` owns conclusions and
  `PROCESS.md` owns reproduction. `FINDINGS.md` in the Sophon tree is a
  condensed duplicate and currently disagrees with CHANNELS (3164 vs **3168**
  rows); either correct it and label it a summary, or fold it into the authority
  and leave a pointer. Do not fold away evidence.
- **Generated extracts.** `*-short/` directories say they are regenerated from
  gitignored dumps. Keep that warning; do not hand-edit a generated value to
  change a fact. If a source note changes and the generator is available,
  regenerate; otherwise report the derived file as a follow-up.
- **External links.** Availability-check every URL in §8.2/§8.3: release-repo
  raw metadata, PRs 608/505/504, Hi3Helper.Sophon, GenshinSlimmer and
  ReleaseRepo repos, the live dispatcher/HYP/getBuild/manifest examples, and
  `http://bt.t-ru.org/ann`. Update a moved resource to a checked replacement;
  for a dead tracker, label it as historical evidence or remove it with the
  fact preserved locally. Fix the stray `0x1A` control characters at
  `persistent-sophon-research/README.md:270,272` and add a real URL for
  `GenshinSlimmer issue #19` only if it can be verified (`notes/04:34`,
  `notes/PROCESS.md:103`).
- **Source citations.** Re-check every no-URL file:line claim in §7 and §8.4
  against the pinned clones. Fix the missing `Properties/` segment in the
  Collapse `launchSettings.json` citation. Apply T01/T02's convention: if a
  claim is retargeted to an upstream revision, re-derive its line numbers, or
  keep it explicitly scoped to the pinned checkout.
- Keep captured numbers, hashes and log excerpts as measurements with their
  original context; a rewrite that makes them look like current live values is
  worse than an old number.

## Guardrails

- No change to fixture bytes, sample JSON, generator scripts' behaviour, or the
  reference-project submodules. Comments/docstrings only in Python files.
- Do not invent a count, hash, revision or URL to replace one that cannot be
  verified; leave it and report it.
- Apply `README.md` § "Volatility policy": measured numbers stay in the
  authority note with their historical context, not in a new "current" table;
  resolve the 3164/3168 conflict by pointing at the owning table or by giving a
  way to recompute it, rather than blessing a second bare count. Convert
  `File.cs:NNN` citations to method names plus targeted searches where possible,
  keeping a SHA pin only when the finding truly depends on that revision.
- Do not turn a redacted example URL into a fabricated live one.

## Proposed commit breakdown

1. `docs(research): reconcile the persistent-Sophon report, channels and fixtures` —
   the 3164/3168 conflict, URLs, control characters and source citations.
2. `docs(research): sync the real-install launch notes` — README index vs
   `notes/*`, generated extracts, issue #19 and the tracker URL.
3. `docs(research): verify the minimal-Sophon conclusions` — README/PROCESS
   Starward line-range audit and numbers.
4. `docs(research): converge cross-tree wording` — only if the first three
   commits leave contradicting summaries (optional).

## Validation

- Report a checked status for every external URL in this tree (live, moved,
  dead, historical) and every pinned source citation (matches pinned checkout,
  retargeted with re-derived lines, or unverifiable).
- `tests/fixtures/persistent_inputs/` bytes are unchanged (`git status` clean
  for those paths).
- No generated `*-short/` fact was hand-edited without regenerating or
  reporting it.

## Done when

Each research tree has one authority per fact, the contradictory counts are
resolved, all checked URLs and source citations are current or explicitly
scoped to a pin, and the original evidence is still present somewhere.
