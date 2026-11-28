# T08 — Fix hash buffer reservation and skip unknown-digest ranges

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Remove mid-read reallocations on reused staging buffers and stop building MD5
state for ranges whose verdict can never be true. This is a logic fix as much as
an allocation optimisation: the reserve arithmetic currently contradicts its
own documentation.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:202-211` — F15, the
  `reserve_exact` have/want arithmetic and the affected callers.
- `docs/07-workspace-optimization-research.md:227-232` — F18, `RangeState`
  creation for `expect: None` and the pre-sizing opportunity.
- `docs/07-workspace-optimization-research.md:28-33` — A3, digest bytes and
  verdicts are contracts.

## Boundary / approach

`app/util-hash/src/md5.rs:43-50` computes `have = capacity - len` and calls
`try_reserve_exact(want - have)`, guaranteeing `capacity >= len + (want - have)`
rather than `len + want`. Fix the arithmetic so a buffer with partial spare
capacity is not forced to grow mid-read (`read_to_end` at `:62-66`). The fix
affects `read_up_to`, `read_range` (`:328-346`),
`md5_reader_slice_digest` (`:419-442`) and
`capture_bounded` (`app/util-io/src/lib.rs:212-248`).

At `app/util-hash/src/md5.rs:209-231,255-271,297-320`, do not create a
`RangeState` or absorb bytes for `(offset, len, md5)` tuples with `expect: None`:
`is_ok()` at `:148-153` can never be true for them. Pre-size the state `Vec` and
the candidate `HashMap` at `:210-211` to avoid growth reallocations. Manifests
can carry empty MD5 strings (`:631-640` tests the shape), so distinguish an
empty/unknown digest from a real one carefully.

## Guardrails

- Published digests and all verdicts are byte-identical; only allocation and
  work for impossible cases change.
- First-match ordering in candidate maps is published behaviour (A7).
- Do not change the public API shape of `RangeState` or the reader helpers
  unless required, and keep error text identical.
- No references to this package or the report.

## Proposed commit breakdown

1. Correct `reserve_exact` arithmetic with a regression test using a reused
   buffer with partial spare capacity.
2. Skip `expect: None` ranges and pre-size the containers, with tests covering
   empty and absent MD5 strings.

## Validation

- Relevant `cargo nextest run` targets for the hash, util-io and capture crates
  are green.
- A reused buffer no longer reallocates mid-piece; verify with an allocation or
  capacity assertion where practical.
- Digests and range verdicts are byte-identical on the existing fixtures,
  including manifests with empty MD5 strings.

## Done when

Reservation matches its documented guarantee, unknown-digest ranges do no
absorption work, and all digest bytes and verdicts remain identical.
