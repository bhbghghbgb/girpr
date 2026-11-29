# T02 — Repair design, findings and implementation docs (`docs/01`–`03`)

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Bring the three design documents into agreement with the pinned reference
checkouts and the current product code, without changing the algorithm they
describe. Resolve the known drift (the "chunks strictly sequential" claim, the
duplicated write-mode tables, and the persistent-tier facts that live in
several documents) and decide one citation convention for the hundreds of
`File.cs:NNN` claims scattered across this set.

## Findings references (read only these)

- `FINDINGS.md` §3 — `docs/01`–`03` claims, duplication and authority.
- `FINDINGS.md` §8.1 — the stale Starward/Collapse web links (background only;
  T09 owns the code comments that contain them).
- `FINDINGS.md` §8.3 — the HYP/Sophon endpoint URLs in D01/D02/D03.
- `FINDINGS.md` §8.4 — no-URL citations of reference-project files.
- `FINDINGS.md` §9 — local pins, upstream heads and the rename trap.
- `FINDINGS.md` §10 — cross-cutting risks.

## Boundary / approach

This task owns `docs/01-repair-findings-and-verdict.md`,
`docs/02-repair-chunk-spec.md` and `docs/03-repair-rust-implementation-plan.md`.
It does not edit `README.md` (T01), `docs/04`–`06` (T03), tool docs (T04/T06/T08)
or code comments (T05/T07/T09).

- **Reference citations.** Re-check each cited file and line range in D01
  (`:25–56`, `:60–78`, `:84–86`, `:123–168`, `:214–229`) against the *pinned*
  local clone; `FINDINGS.md` §8.4 says they matched at research time, but the
  clones must not be updated. Use T01's convention: name the pinned checkout;
  where a live link is useful, pin it to a revision that actually contains the
  cited lines and re-derive any line range. Never point a `Starward.RPC` path
  at upstream head without checking the rename first. Prefer naming the method
  (for example `BuildUrl` or `GetUnusedFileInfoList`) plus a targeted `rg -n`
  query over carrying a `File.cs:NNN` pointer forward; keep a SHA pin only where
  the claim genuinely needs that historical revision.
- **Algorithm drift.** `D02:163` says chunks within a file are strictly
  sequential; README and `REPAIR_FLOW.md` describe `--chunk-window` and a
  staged tier. Confirm from `src/repair/file/*` and rewrite D02's concurrency
  section accordingly, keeping the algorithm authority there.
- **Duplication.** Write modes appear at `D02:166–178`, `:425–441`, `:428–432`,
  `D03:195–203`, and the sentence at `D02:434–435` is verbatim at `D03:205`.
  Pick one owning location (D02 for the algorithm, D03 §7 for persistent
  design) and make the others a short pointer or an identical statement.
- **Persistent tier.** D03 §7 is the authority; D01 §6, `README.md:483–502`,
  `D04 §9` and FLOW re-summarise it. This task aligns D01 §6 and D03 §7 with
  each other and with current code (marker names, placement, key/seed
  attribution at D03 `:339–345`); T03 handles D04 and T01 handles README.
- **External URLs.** Check availability of the HYP/Sophon hosts at
  `D01:30–31`, `D02:11,15–16` and `D03:427`. A production endpoint that is
  temporarily unreachable is not necessarily wrong; if it has genuinely moved,
  update it and every copy in the same task. D03 `:339–340` names release
  metadata files without a revision; leave that unless a checked source gives
  a better citation.

## Guardrails

- No algorithm, flag, exit-code, report-key or published-byte change. The docs
  follow the code; code changes belong to a separate work item.
- Do not turn D02 into a CLI reference — exact defaults, caps and flag names
  stay owned by README.
- Do not delete the research evidence in D01 to reduce length; condense it and
  keep the source identifiable.
- Apply `README.md` § "Volatility policy": do not migrate the findings'
  `File.cs:NNN` pointers or counts into the rewritten docs as bare literals.
  Use method names and targeted searches; duplicate a load-bearing number only
  if one authority owns it and says how to re-derive it.
- Do not update submodules or edit their working trees.

## Proposed commit breakdown

1. `docs(repair): revalidate the reference-project findings` — D01 claims and
   citation convention.
2. `docs(repair): sync the chunk spec with the shipped concurrency and modes` —
   D02, including the `--chunk-window` correction and write-mode consolidation.
3. `docs(repair): align the Rust implementation plan and persistent design` —
   D03, including §7 marker/placement/key facts.
4. `docs(repair): converge cross-document wording` — only if the first three
   commits leave duplicated statements that still disagree (optional).

## Validation

- Each cited reference-project path exists at the pinned checkout; every
  checked line range still contains the named code. Report any exception.
- Endpoint URLs were actually fetched; record live/moved/dead in the report,
  not in the docs unless the doc needs the new URL.
- `cargo nextest run --workspace` remains green (docs-only change; a failure
  means an accidental code edit).

## Done when

D01–D03 agree with the pinned references and the current code, one location
owns each duplicated spec, and the citation convention is applied uniformly in
all three documents.
