# 36 — Typed errors for the http/async-join string returns and the app sibling

- **Report:** F10, lines 540–567 (http/async-join string returns:
  lines 555–556; app sibling leak: lines 563–567). Prerequisites:
  tasks 33–35 (pattern proven). Guardrails: assumption 1, lines 45–52.
- **Classification:** API/type refactor; Display bytes pinned where
  wording is observable.
- **Goal:** finish the string-error sweep: gircap-http's
  `Result<_, String>` transport shim and `crates/async-join::join_blocking`'s
  `Result<T, String>` become typed, and the one app-side string leak
  (`persistent.rs` dispatch-override `Result<DispatchInfo, String>`)
  becomes a typed error at that boundary.

## Validate first

Enumerate every consumer of `join_blocking` and of the http shim's
`SendFuture` alias — changing `async-join`'s return type touches all of
them, so the consumer list is the risk register. Check how the shim
currently re-wraps leaf errors into strings (wording must survive as
`Display`). For the app sibling, check who consumes the string and
whether it reaches logs/`SUMMARY` (if it does, bytes pin it; if it is
purely internal, same treatment).

## Plan (commits)

1. **`async-join` typed error:** replace `Result<T, String>` with a small
   typed error (panic/cancel payloads as fields, `Display` reproducing
   today's wording), migrate all consumers in-tree.
2. **gircap-http shim:** adopt the typed error through `tasks.rs` /
   `transport.rs`, keeping the wording-passthrough test task 14 retained.
3. **App sibling:** type the `persistent.rs` dispatch-override return at
   its boundary (the existing typed dispatch error family), no wording
   change at any observable surface.

Any commit whose consumer list turns out larger than reported stops and
reports; the earlier commits stand alone.

## Validation

- async-join, gircap-http, capture, and root-package suites
  (`cargo nextest`), clippy on touched crates. Panic/cancel wording tests
  pass unchanged.

## Out of scope

- Unifying girpr's `anyhow` usage (F10 scopes it out beyond the sibling;
  boundary-typed errors there already exist where they matter).
- Retry/backoff error policy (F8 keep verdict).
