# Persistent offline inputs

This directory is the canonical home of the synthetic fixture set under
`samples/fixtures/`: offline tests consume those bytes via `include_str!` /
`include_bytes!`, and they must not be regenerated or edited here. The set
originated with the research generator; its archived provenance note
(`docs/archive/persistent-sophon-research/samples/FIXTURES.md`) remains the
record of how it was made and what its digests describe, but the archive no
longer keeps a second copy of the bytes — mentions of `samples/fixtures/`
in archived records refer to the copy here. The recorded summaries under
`samples/` are likewise consumed from here and kept unchanged.

The URLs recorded inside the captured `*.json` and `*.txt` samples pin the game
version at capture time; they are evidence of that capture, not live endpoints
to refresh. The bytes are kept unchanged.

## Consumers of the fixture set

Every live consumer reads `samples/fixtures/` from here, via
`include_str!` / `include_bytes!`:

- `app/dispatch/src/tests.rs` — `FIXTURE_DOC` (`fixtures.json`), `TEST_KEY_PEM`
  (`test_key.pem`), `DISPATCH_RESPONSE` (`dispatch_response.json`), and
  `RES_NDJSON` / `DATA_NDJSON` / `SILENCE_NDJSON`.
- `app/fetch/src/persistent.rs` (tests) — `RES`, `DATA`, `SILENCE`, `HOTFIX_A`.
- `app/persistent-plan/src/plan.rs` (tests) — `RES`, `DATA`, `SILENCE`.
- `app/persistent-plan/src/marker.rs` —
  `fixture_rows_keep_the_server_keys_out_of_the_value_types` (`res.ndjson`).
- `app/persistent-plan/src/digest.rs` (tests) — `BLOB` (`hotfix_a.blk`).
- `src/repair/persistent_exec.rs` (tests) — `HOTFIX_A`.
- `tests/repair_persistent.rs` — `RES`, `DATA`, `SILENCE`, `HOTFIX_A`,
  `HOTFIX_B`.
- `tests/repair_machinery.rs` — the `HOTFIX_A` in `overlap_case`.
- `tests/fast_resume.rs` — `HOTFIX_A`.
