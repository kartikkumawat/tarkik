# Dogfooding, Real-Project Testing & Living Backlog Policy

1. **Dogfood-First Validation:**
   Every new developer-facing capability (workflow graphs, browser UI, Python/Rust parsers, schema/SQL correlation, MCP/CLI flows) must be immediately usable and tested on real Python and Rust projects (including this repository itself). Prefer shipping interactive, end-to-end usable flows over theoretical abstractions so real usage uncovers accuracy gaps early.

2. **Living Product Backlog (`docs/BACKLOG.md`):**
   Keep [`docs/BACKLOG.md`](../../docs/BACKLOG.md) up to date whenever usage reveals missing syntax/ORM patterns, edge cases, UI friction, or requested enhancements. Complete current-milestone priorities cleanly before pulling lower-priority backlog items forward, and promote/refine backlog items as user requirements arrive.

3. **Keep Unknowns Explicit:**
   Never guess runtime types, dynamic ORM results, or ambiguous SQL table targets when static analysis cannot prove them—tag surfaced facts as `Confirmed`, `Inferred`, or `Unresolved` while logging unsupported patterns into [`docs/BACKLOG.md`](../../docs/BACKLOG.md) for future enhancement.

