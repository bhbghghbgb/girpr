# T02 — Move `test-http` into the girpr crate root

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Make `crates/` contain only genuinely shared crates by relocating the girpr-only,
test-only `girpr-test-http` leaf into the product's crate root. This is a
**location-only** change: the package and lib names stay `girpr-test-http` /
`girpr_test_http`.

## Report references (read only these)

- `docs/10-shared-crate-ownership-findings.md:116` — F1 inventory row (girpr-only).
- `docs/10-shared-crate-ownership-findings.md:149-175` — F3, the single
  dev-dependency, the two source uses and the overstated "every axum server"
  claims.
- `docs/10-shared-crate-ownership-findings.md:255-256` — F7, the overstated header.
- `docs/10-shared-crate-ownership-findings.md:282-284` — F8, no rename indicated.
- `docs/10-shared-crate-ownership-findings.md:52-54` — A7, published bytes.
- `docs/10-shared-crate-ownership-findings.md:25-36` — A3, ownership signal.
- `docs/10-shared-crate-ownership-findings.md:76-80` — A11, workspace plumbing.

## Boundary / approach

Move `crates/test-http/` to `app/test-http/`. Update the workspace `members`
list, the root package's dev-dependency path reported in F3, and `Cargo.lock`
together (A11). Verify against the current tree that the root dev-dependency is
still the only edge and that `src/test_origin.rs` is still the only consumer;
F3's static reading may be stale.

The crate stays a mechanics-only leaf: ephemeral loopback bind, `Drop`-safe stop
signal and in-flight gate, with the router, statuses and reply policy injected by
the caller. Do **not** adopt it into capture's synchronous mock or the artifact
replay server: F3 and the earlier review (F9) explicitly declined those
adoptions, and the two servers deliberately use different mechanics. Do not add
a re-export surface "in case a third server appears" (F9).

Correct the manifest and module header so they no longer claim every axum server
in the workspace uses the leaf; name the actual test-only consumer instead.

## Guardrails

- No rename: the `girpr-` prefix already matches the owning project (F8).
- Test-only status is unchanged; do not promote the dev-dependency to a normal
  dependency or widen the consumer set.
- Published contract bytes, test names and `#[ignore]` filters stay unchanged;
  the move must not alter which tests nextest discovers.
- README inventory rows are handled by T04, not by this task.

## Proposed commit breakdown

1. Move the crate directory and update workspace membership, the root
   dev-dependency path and `Cargo.lock`.
2. Correct the crate's manifest description and module header to stop
   overstating its consumers.

The breakdown is a hypothesis; a different split is fine if the done condition
is met and no published byte changes.

## Validation

- `cargo metadata --no-deps` shows no `crates/test-http` path and the root
  dev-dependency on the new path, with no tool-side consumer.
- `cargo nextest` for the root package's test targets, especially the contract
  and offline integration roots that link `src/test_origin.rs`.
- Search the tree for stale `crates/test-http` paths.

## Done when

The leaf lives under `app/`, its name and test-only role are unchanged, every
path resolves, and no source or permanent doc claims it is shared by all axum
servers.
