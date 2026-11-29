# T05 — `gircap` code documentation

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Bring gircap's `//!`/`///` and explanatory inline comments into line with the
current module ownership and with the prose docs set by T04. Several comments
are historical migration notes ("lived in `run.rs`", "the orchestrator's last
job, moved here") that still teach useful reasoning but name stale structures;
keep the reasoning, correct the structure.

## Findings references (read only these)

- `FINDINGS.md` §5 — the prose authority map this task must agree with.
- `FINDINGS.md` §11 — comment-heavy gircap modules and the shared-leaf claims.
- `FINDINGS.md` §8.3 — literal CDN URLs in `tools/capture/src/hyp/types.rs`
  (`:797,801`) and `tools/capture/src/http/tests.rs` (`:15,27`).

## Boundary / approach

This task owns the documentation content of `tools/capture/src/**/*.rs`,
`tools/capture/{http,hash,test-support}/src/**/*.rs` and explanatory comments in
`tools/capture/tools/*.py`. It changes comments only; it does not change code,
prose docs (T04), girsync (T06/T07) or product comments (T09).

- Walk the comment-heavy modules first: `src/emit/index.rs` (503 comment lines),
  `test-support/src/lib.rs` (454), `src/blobs/mod.rs` (341),
  `src/manifest/diff.rs` (319), `http/src/fetcher.rs` (314), `src/emit/mod.rs`
  (311), `src/select/mod.rs` (308), `hash/src/lib.rs` (267),
  `src/blobs/props.rs` (266), `src/hyp/types.rs` (260), `src/config/mod.rs`
  (241), `src/emit/selfcheck.rs` (273), `src/run/mod.rs`, `src/report/mod.rs`,
  `src/failure/mod.rs`.
- For each ownership or boundary claim ("this lives in the logic-free crate",
  "the tool owns no policy", "shared with the product"), locate the referenced
  module/crate and confirm it. Where a comment narrates a past move, check that
  it still describes the current arrangement; if it no longer does, rewrite the
  comment to state the present fact and the reason, not the migration history.
- Reconcile comment-level claims with T04's prose: `--audio` default, schema
  version, A-ID meanings, exit codes, key order, gate blindness and the
  "capture tool never invokes girpr" boundary. If a comment and the prose say
  different things, check the code and make the comment follow it; report the
  prose discrepancy as a follow-up for T04 if it survives.
- Availability-check the literal CDN URLs in the files named above. They are
  test fixtures or illustrative constants, not runtime dependencies; mark them
  as such if the surrounding comment could mislead a reader into fetching them.

## Guardrails

- Comments only. No signature, type, constant, test name, printed string, JSON
  key or control flow changes. A no-op reformat that moves code is not allowed
  in this task.
- Do not reference this plan package or `FINDINGS.md` from a comment.
- Apply `README.md` § "Volatility policy" to comments: state the current fact
  and a stable symbol lookup, not a line number, a count, a file inventory or a
  "lived in `run.rs`" migration story.
- Do not "fix" a code/comment mismatch by changing the code; report it.

## Proposed commit breakdown

1. `docs(capture): correct emit, blobs and manifest module comments` — the
   largest three clusters.
2. `docs(capture): correct select, hyp, config and orchestration comments` —
   run/report/failure/selfcheck included.
3. `docs(capture): align http/hash/test-support comments and fixture URLs` —
   the logic-free crates and test seams.

## Validation

- `cargo check -p gircap --all-targets --all-features` produces no new warnings
  and no behaviour diff (`git diff` shows comment lines only).
- Each rewritten ownership claim names a module that exists; each fixture URL
  that could not be fetched is explicitly labelled as a fixture.

## Done when

The code comments describe the current gircap tree and agree with T04's prose
on every shared fact, with no code or published-output change.
