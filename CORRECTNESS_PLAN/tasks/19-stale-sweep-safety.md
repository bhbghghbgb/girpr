# 19 — Stale sweep: case-folded exemption, keep-set, delete ceiling

- **Report:** P-02, lines 327–338; P-09, lines 376–379; P-10, lines 380–384.
  Guardrails: negatives, lines 1043–1055.
- **Goal:** the stale sweep can neither delete a live file because of case,
  nor delete files purge's rules protect, nor delete more bytes than the
  operator's `--max-delete-bytes` ceiling; read-only orphans are handled
  consistently with the accounting.

## Validate first

Re-read `build_stale_list` in `src/repair/mod.rs` (exact-string set +
`contains`), the sink in `phases/post.rs`, purge's rules 0–5 and
`path_key` folding in `app/repair-plan/src/purge_values.rs`, and README's
stated stale-bytes exclusion. Reproduce on Windows semantics:
deprecated entry `GAME/FOO.DAT` vs live `game/foo.dat`; a stale entry naming
`config.ini` absent from live manifests; a large stale list under a byte
ceiling.

## Plan (commits)

1. **Case-folded identity (P-02):** key the live set and the stale list by
   `path_key` (as purge does), dedup case-variants so each physical file is
   attempted once, and exempt live files regardless of case spelling.
2. **Keep-set at the sink (P-02):** route stale candidates through the same
   protections purge applies beyond scope — at minimum the server-keep/
   blacklist/root-keep rules (purge rules 2–5) — so `config.ini`,
   `pkg_version`, verification markers and blacklisted names survive unless
   a rule explicitly says otherwise. Preserve rule 0 (out-of-scope → keep,
   checked before everything) exactly.
3. **Byte ceiling (P-09):** pass the delete-bytes limit into the stale sink;
   exceeding it refuses like purge's ceiling refusal (same error class) and
   deletes nothing beyond the allowance. Update the README exclusion note
   in the same commit (it currently documents the bypass — the contract
   changes deliberately; flag for task 41 if README wording needs the
   sweep's pass).
4. **Read-only unlink (P-10):** clear the read-only bit before unlink in
   purge/stale deletion (via the existing contained, per-path mechanism
   persistent prerequisites use), so planned totals match what deletion
   actually does. Keep failures counted as left-in-place, never faked freed.

## Tests

Case-variant live exemption + duplicate attempt count; protected names from
the server list survive; ceiling refusal deletes nothing over allowance;
read-only orphan is actually deleted and counted; dry runs delete nothing.

## Validation

- `cargo nextest run -p girpr` (`repair_post` + `repair` roots) and
  `girpr-repair-plan` suite if touched; clippy.

## Out of scope

- Purge keep-pattern tuning (task 22), the plain-purge hotfix gap (task 22).
