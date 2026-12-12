# Documentation index and rules

This is the developer/agent index for the whole workspace: it maps every
living document to its home and states the organizing rules the documents
follow. Each binary tool also has a manual beside its code; the manual is
the entry point for its audience, and this index is the entry point for
the developers and agents who maintain the tools.

## Layout

The tree has three kinds of place, separated structurally so the audience
of a document is visible from its path:

```text
README.md                        girpr operator manual
tools/capture/README.md          gircap manual
tools/sync/README.md             girsync manual
tools/sync/cache-json/README.md  cache-json manual (standalone binary)
tests/scripts/io-profile/README.md       test I/O profiler manual
tests/fixtures/persistent_inputs/README.md  persistent-fixtures doc

docs/README.md                   this index (developer/agent)
docs/girpr/                      girpr developer documents
docs/gircap/                     gircap developer documents
docs/girsync/                    girsync developer documents
docs/archive/                    frozen research records (not living docs)
```

- **Manuals.** A binary tool's operator manual is the `README.md` at the
  tool's root, beside its code: the root `README.md` for `girpr`,
  `tools/capture/README.md` for `gircap`, `tools/sync/README.md` for
  `girsync`, and the nested `tools/sync/cache-json/README.md` for the
  standalone `cache-json` binary. Test tooling and test fixtures keep
  their doc beside the tool or fixtures it describes, for the same
  reason: the reader of the thing finds its doc next door.
- **Developer documents.** Everything a maintainer needs beyond operating
  a tool — specs, schemas, evidence, audits, design rationale — lives
  under `docs/`, grouped by project in `docs/girpr/`, `docs/gircap/` and
  `docs/girsync/`. Grouping by project keeps a project's documents
  together without forcing one project's lookup documents into another
  project's reading order.
- **Library crates have no README.** A library crate's `lib.rs` header
  and its `Cargo.toml` description are its documentation. Only binary
  tools get manuals.
- **Frozen records.** `docs/archive/` holds finished experiment records,
  each research tree preserved whole under its own folder, scripts and
  sample data travelling with the records they produced so the record
  stays reproducible as frozen. Archived material is dated, past-tense
  evidence, never a living contract: no living document cites it as
  authority, and a conclusion that still holds is restated in the living
  document that owns it. Internal filenames inside an archived tree are
  part of the record and are preserved as they are.
- **One owner per contract.** Each contract (a flag's semantics, an exit
  code, a schema, a record format) is stated in full in exactly one
  living document; every other document points at the owner instead of
  restating it. Values that code generates or pins — help text, the exit
  table — are owned by the generating code, and documents name the
  generating symbol rather than copying the values.
- **Plain Markdown.** Documents are plain Markdown read on GitHub and by
  agents. There is no publishing pipeline to design for.

## Naming rule

One rule for living documents, across all projects:

- A manual or entry point is named `README.md` and sits beside the code
  or fixture it describes.
- A developer document is named by its topic slug in lowercase
  kebab-case — `artifact-schema.md`, `panic-audit.md`,
  `design-notes.md` — with no leading number, no project prefix (the
  folder already names the project), and no screaming-case. The same
  kind of document carries the same slug in each project folder; the
  folder disambiguates.
- Numbers do not organize living documents. Where documents genuinely
  form a reading sequence, the sequence is stated by this index, never
  encoded in filenames — so no two series can collide, and a document
  can be inserted or moved without renumbering anything. Numbers inside
  the frozen archive are the record's own names, not a model for living
  documents.
- A developer document is created with its content, at its topic slug,
  by the work that owns it. There are no placeholder documents and no
  empty categories.

## Audiences

- **Operators** read manuals. `girpr` is run unattended by an operator
  who needs install, run, and output guidance, distinct from the
  developer contract documents.
- **Developers and agents** read `docs/` plus crate `lib.rs` headers.
  The `gircap` and `girsync` manuals are written for this same audience:
  those tools are dev tools built for the main projects, so their
  manuals may be technical without apology.
- **Archived records** are evidence for whoever audits a past
  conclusion. They are not written for either living audience and must
  never be read as current guidance.

## Citing code

Two citation conventions exist, for two different kinds of source. They
never blur: a reference-project claim is never cited the way this
repository's own code is cited, and vice versa. This index owns both
rules; project documents point here instead of restating them.

### Reference projects: pinned hash, line, GitHub link

The checkouts under `reference-projects/` are read-only evidence. Which
projects exist, where they are checked out, and their upstream
repositories are owned by `.gitmodules`; the commit a claim was verified
against is the gitlink commit for that checkout (the full hash shown by
`git submodule status`).

A claim about a reference project that is presented as evidence always
carries the full form:

- the project and the file's path inside its checkout,
- the symbol or passage relied on, with a **line number** identifying
  the focused passage,
- the **full pinned commit hash** the passage was read at, and
- a **GitHub link** to that passage at that hash, built from the
  upstream URL in `.gitmodules` (without any trailing `.git`):
  `<upstream>/blob/<full-hash>/<path>#L<line>`.

Verify the passage at the pin before citing it; if the claim no longer
holds at the current pin, correct or delete the claim — never cite a
line that was not read at that hash. Pin values themselves are not
restated in prose: the gitlink is their owner, and a citation names the
hash it was verified at through its link.

A bare provenance label — a project name in a table, a
"<project>-style" aside — is not evidence. Where such a label would
stand as the support for a claim, either attach the full form at that
claim or replace the label with a pointer to the living document that
carries the cited claim. Routine mentions that make no auditable claim
about a reference project point at the checkout through `.gitmodules`
or at the document carrying the claim; they never present the label
itself as proof.

### This repository's own code: symbol and targeted lookup

Code in this repository is cited by symbol plus a targeted lookup —
name the file or module and the symbol, then find it with a targeted
search. Line numbers are never published for own code, because they rot
on every edit, and commit hashes are never used, because own code moves
with the tree the reader is already in. For example, to locate a
function: search for its symbol name within its owning file.

## Anchors between documents and code

Documents point at each other, and code comments point at documents.
Those anchors follow one rule, so that moving a document is a
mechanical retargeting rather than a search for lost references:

- **Cite by path and heading, not by section number.** A code comment
  naming a living document gives the repository-root-relative path in
  backticks plus the heading or topic relied on, in prose — for
  example, `` `docs/girpr/artifact-bridge.md` ``, the build-id
  invariant. Section numbers are not the anchor, because a rewrite
  renumbers sections while headings keep their names.
- **No depth-relative links in new code comments.** Existing clickable
  links from code comments are updated in the same change that moves
  their target; no stub or redirect file is left at the old location,
  and no alias index of old names is kept. An old numbered name that
  someone remembers resolves through the rewrite, not through a
  permanent second naming system.
- **Moves update their inbound anchors.** The change that moves a
  document updates every in-tree link and comment anchor pointing at
  it — in documents, in code comments, and in manifests — in that same
  change, lookup by the old path. A document path that code or a test
  reads at runtime is an anchor too: its consumer is updated and
  checked in the move change.
- **Doc-to-doc links are relative Markdown links**, resolved from the
  linking file, and updated when either side moves. An anchor (the
  `#heading` fragment) must name a heading that exists in the settled
  target document; a link to the right file with a dead heading is
  still broken.
