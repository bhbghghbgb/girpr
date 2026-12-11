# Guardrails — negative findings and deliberate non-tasks

Source: `docs/07-optimization-research.md` §5 (lines 794-882) plus the negative/observation findings inside §2-§4. Pass the relevant bullet(s) to a session whenever its task touches adjacent machinery. These areas are already optimized or deliberately structured; re-landing, 'cleaning up', or restructuring them is out of scope for every task unless a task file explicitly says otherwise.

## Report §5 — do not re-land

- **N1 Hash/scan engine** — already single-pass and pooled; write-time digesting of temp files was considered and rejected (resume-prefix trust/gap-fill correctness). Do not add a second hashing pass or 'optimize' the promote re-read away.
- **N2 No fsync tax / bounded reads / no product polling** — sync only on small durable artifacts; every product sleep outside tests is a bounded retry budget. Do not add syncs, unbounded reads, or polling sleeps to product paths.
- **N3 Concurrency discipline** — blocking-pool file tasks, jobs-bounded windows, pooled zstd contexts, overlapped fetches/plans are deliberate. TOCTOU re-validations that look redundant are defences, not waste (R5/R7/R10 must respect this).
- **N4 Deliberate redundant checks** — the pre-decode wire-count walk is a security allocation bound (R10 must not trim it); plan fingerprint is cached at construction on purpose.
- **N5 Test infrastructure already shaped** — root grouping 14->5, thin shims, shared support libs, no-fsync test env, discarded-port connects, cross-process caches, ignored manual/bench suites are all intentional. T2 extends grouping to the tools; it does not redesign this.
- **N6 Compact/unique docs to keep** — docs/06, docs/01 evidence conventions, docs/04 pointer discipline (the pattern D6 propagates), REPAIR_FLOW's symbol-search guide, zero/low-comment manifests, short `//!` headers, and every safety doc named in D7/D8. Do not churn these to hit line targets.
- **N7 Build profiles already tuned** — dev/test/release profile choices and their rationales (incl. why incremental is off and codegen-units is 4 on this host class) are deliberate; `futures-util` and friends are already default-features=false. No sccache/target-dir config — unmeasured, do not add speculatively (B7).

## Findings with no task file

- **B3 (syn 2 + syn 3)** — observation only. Eliminating a syn major needs prost-derive + strum_macros + tracing-attributes gone together; B2 + B4a/B4b are the vehicles. Never a standalone 'remove syn' task.
- **B8** — pure cross-reference to T2 (test-binary grouping). No separate work.
- **B10 remainder** — feature unification in multi-member invocations is mostly by design and the `--all-features` gate is intended coverage; only the one trial in the B10 task is actionable.
- **B11 (mock stacks / test-only libs / leaf splitting)** — deliberate contracts and visibility mechanics. Broad loopback unification and crate consolidation are rejected; T8's intra-fetch dedup is the only safe slice.
- **T11 (ignored suites)** — correctly segregated already (bridge, manual bundle shapes, throughput probes). Never scale the bridge suite into the default gate.
- **Report §0/§6** — method and validation context (static-only evidence, estimates labelled, no binary was run). Implementing sessions re-measure what their task depends on; they do not inherit the report's magnitudes as facts.

