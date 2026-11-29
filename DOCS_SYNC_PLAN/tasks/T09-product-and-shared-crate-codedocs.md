# T09 — Product and shared-crate code documentation

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Sync the code-documentation surface of the shipped product and its shared
leaves, including every SHA-pinned link to Collapse and Starward. This is the
largest cross-cutting comment surface: it owns the reference links that the
prose docs only describe, plus the shared-crate ownership policy repeated in
`README.md` and the root `Cargo.toml`.

## Findings references (read only these)

- `FINDINGS.md` §8.1 — all 16 Starward SHA links and the Collapse SHA link, with
  the stale line ranges and the unreachable pin.
- `FINDINGS.md` §8.4 — no-URL reference-project citations in product code.
- `FINDINGS.md` §9 — pinned revisions, upstream heads, nested Collapse submodules.
- `FINDINGS.md` §10 — contract surfaces.
- `FINDINGS.md` §11 — comment-heavy product/shared modules and the ownership prose.

## Boundary / approach

This task owns documentation content in the root `src/**/*.rs`, `tests/**/*.rs`,
`app/**/*.rs` (except `tools/`), `crates/**/*.rs`, the vendored header comment
in `crates/proto/proto/Sophon.proto`, and explanatory dependency comments in
the root `Cargo.toml`. It changes comments only. It does not edit prose docs
(T01–T04/T06/T08) or tool code comments (T05/T07).

- **Pinned source links.** Decide each of the 17 SHA-pinned links individually
  under `ORCHESTRATION.md` §6 and the convention set in T01:
  - The three `HoYoPlayClient.cs` links (`app/fetch/src/hyp.rs:50,362,363`)
    point at line ranges that no longer say what the comments claim, even at
    their own pin. Re-read the cited code at the pinned checkout, rewrite the
    claim if needed, and choose either the pin that contains the cited lines or
    a reachable revision with re-derived line numbers.
  - The other 13 Starward links target unchanged files; only their SHA is old.
    Re-pin them to a revision that actually exists and contains the cited
    lines — the checked-out `df8ae07…` is a safe candidate, but verify it before
    using it. Upstream head renamed `src/Starward.RPC/GameInstall`, so a blind
    retarget to head breaks every path.
  - The vendored proto header (`crates/proto/proto/Sophon.proto:1–2`) names the
    same unreachable SHA; align it with the decision above without changing the
    proto bytes.
  - The Collapse `GenshinInstall.cs` link (`src/repair/purge.rs:30`) uses an
    older ancestor pin; re-pin or explicitly scope it after checking the
    cited `GetUnusedFileInfoList` range.
  - For a `Hi3Helper.*` citation, check the nested Collapse submodule gitlink,
    not just the superproject head.
- **Ownership policy.** Verify the long shared-leaf claims in the root
  `Cargo.toml` dependency comments and the matching prose in `README.md:517–706`
  and `REPAIR_FLOW.md:1131–1138`. If a crate moved or a boundary changed, fix the
  comment; report a prose discrepancy as a follow-up for T01 rather than editing
  README here.
- **Contract comments.** Revalidate retry/backoff descriptions, exit-code
  tables, log-file policy, report key order, `--chunk-window` and `--jobs`
  claims, and the no-`unsafe` statements in comment-heavy modules
  (`src/repair/file/{mod.rs,inplace.rs,temp.rs}`, `src/repair/mod.rs`,
  `app/fetch/src/sophon/stream.rs`, `app/util-path/src/path.rs`,
  `app/util-ini/src/ini.rs`, `app/report/src/ledger.rs`, `crates/log/src/plan.rs`,
  `crates/log/src/test_support.rs`, `app/test-fixtures/src/lib.rs`,
  `tests/artifact_repair_bridge.rs`). The tracing issue/PR links in
  `crates/log/src/test_support.rs:213–219` need an availability check.
- Keep the vendored wire facts (misspelled `chuncks`, opaque tag 6, `Sophon.proto`
  tags) intact; they describe bytes, not style.

## Guardrails

- Comments only: no type/signature/constant/string/test-name/proto-byte change.
  `git diff` must show comment lines only except for the proto header comment.
- Never invent a commit hash, line number or URL. An unverifiable revision stays
  as-is and becomes a follow-up with the reason.
- Apply `README.md` § "Volatility policy" to the pinned links: keep a SHA pin
  only when the claim needs that historical revision; when a symbol name or a
  targeted `rg -n '<method>' reference-projects/<repo>` query finds the same
  code at the current revision, prefer that and drop the line range. Do not add
  bare counts or line pointers to comments.
- Do not update submodules or their nested clones.
- Do not change published output, `--help`, exit codes or test contracts to make
  a comment true.

## Proposed commit breakdown

1. `docs(repair): re-pin and revalidate the source links in the repair path` —
   `src/repair/file/*`, `src/repair/purge.rs`, `tests/artifact_repair_bridge.rs`.
2. `docs(fetch): re-pin and revalidate HYP/Sophon source links` — `app/fetch/*`,
   `app/util-ini/*`, `crates/proto/*`, including the vendored proto header.
3. `docs(crates): align shared-leaf ownership and contract comments` — root
   `Cargo.toml`, `crates/**`, `app/report/**`, `app/dispatch/**`, log/test
   crates and their issue links.
4. `docs(product): sweep the remaining product and test comments` — the rest of
   `src/**`, `app/**` and `tests/**`.

## Validation

- Every one of the 17 pinned links was actually fetched and the cited lines
  re-read at the chosen revision; a status table goes in the implementor's
  report (not in a committed doc).
- `cargo check --workspace --all-targets --all-features` is clean, the diff is
  comment-only, and `cargo nextest run --workspace` is green.
- No reference-project working tree or gitlink changed.

## Done when

Every SHA-pinned link either resolves to a revision whose cited claim still
holds or is explicitly scoped to the reviewed pin; all product/shared-crate
comments agree with the code and with T01's authority map; no behaviour changed.
