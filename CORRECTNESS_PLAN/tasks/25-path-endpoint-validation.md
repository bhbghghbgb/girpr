# 25 — Empty `--game-path` and endpoint-override validation

- **Report:** C-02, lines 439–443; C-03, lines 444–453. Guardrails:
  negatives, lines 1084–1087.
- **Goal:** an empty (or whitespace-only) `--game-path` is a usage error, not
  "current directory"; endpoint overrides (flag and env) are validated as
  absolute http(s) bases at parse/config time with usage exit 1, and a
  non-UTF-8 env value fails loudly instead of silently becoming production.

## Validate first

Re-read `src/cli.rs` (`--game-path` value parser, endpoint flags,
`into_ctx`), `src/config.rs` (`env_options` precedence/fallback), and the
downstream reqwest-builder failure inside the retry loop. Probe: empty and
whitespace `--game-path`; empty/whitespace/garbage/relative endpoint bases
via flag and via env; non-UTF-8 `GIRPR_*_BASE` (spawn-level probe if the
harness allows). Note the existing tests only use valid loopback bases and
that `env_options` itself is currently untested because tests inject
structs.

## Plan (commits)

1. **`--game-path`:** reject empty (and trim-then-empty) values at parse
   time with a usage error. Keep `"."` explicit working. Check the
   resume-record path doesn't reintroduce emptiness (coordinate with
   task 26; if it can, note it rather than duplicating the fix here).
2. **Endpoint validation:** parse-validate overrides where they enter
   (`cli.rs` flag values and `config.rs` env values): must be an absolute
   `http://`/`https://` base URL (host present). `Some("")` from a flag must
   not silently win over env as an empty base — treat empty/whitespace as
   unset-or-error consistently, and document the rule at the precedence
   site. A present-but-non-UTF-8 env var → usage/config error naming the
   variable, never `var().ok()` → production.
3. **Tests:** unit tests for `env_options` directly (struct injection
   bypass is why this was untested — test the real function);
   binary-level tests for empty game-path and garbage base → exit 1 before
   any network/retry behaviour (assert fast failure, no backoff);
   valid loopback overrides (test servers) still pass everywhere.

## Validation

- `cargo nextest run -p girpr` CLI/config subsets + contracts root;
  clippy.

## Out of scope

- Dispatcher URL template rules (task 07), region/host logic itself,
  changing which env vars exist.
