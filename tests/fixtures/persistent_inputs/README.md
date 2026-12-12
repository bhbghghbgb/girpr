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
