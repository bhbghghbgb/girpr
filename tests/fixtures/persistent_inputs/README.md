# Persistent offline inputs

Byte-exact copies of the research tool's trimmed fixtures and recorded
summaries. These are the canonical bytes for offline tests outside that tool:
consume them via `include_str!` / `include_bytes!`, and do not regenerate or
edit them here. The research tool's `FIXTURES.md` remains the authority for
digests and provenance.

The URLs recorded inside the captured `*.json` and `*.txt` samples pin the game
version at capture time; they are evidence of that capture, not live endpoints
to refresh. The bytes are kept unchanged.
