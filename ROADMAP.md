# Tarkik Roadmap

Tarkik follows **Semantic Versioning** (`vMAJOR.MINOR.PATCH`). Current release line: **`v0.3.x`**.
For what is already implemented and verified per language, see [capability/support.toml](capability/support.toml) and [docs/guides/supported_languages.md](docs/guides/supported_languages.md).

---

## Recently Shipped (`v0.3.x`)

- **Native JS/TS Module Resolution:** `tsconfig.json` / `jsconfig.json` `paths`, `baseUrl`, `extends`, `package.json` `#imports` & conditional `exports`, `moduleResolution` modes (`bundler`, `node16`, `nodenext`), and `.js` → `.ts`/`.tsx`/`.d.ts` substitution.
- **Smart Dead-Code Analysis:** Next.js convention entrypoints, JSX/namespace/default-export tracking, `why` evidence, `unresolved_reference_count`, and 3-tier scope-qualified exemptions.
- **Multi-Language Parity (`P1`):** Structural `clone_detection` and semantic `details` (control flow, call sites, JSX component invocations, Go variadic params) for JavaScript, TypeScript, TSX, and Go.
- **React/JSX Accuracy:** `React.memo` / `forwardRef` component indexing and upstream Tree-sitter `0.23` false-positive filtering (bare `&` / `&#` in JSX and comma-separated CSS `@keyframes`).
- **MCP Context & Concurrency:** Immutable LRU/TTL/byte-bounded `ContextSnapshotCache` (`apps/tarkik-mcp/src/state.rs`) and bounded parallel read-only `batch_calls` tool (`apps/tarkik-mcp/src/tools.rs`, verified by `test_phase3_context_delta_and_batch_calls`).
- **Framework & Config Intelligence (`P2`, `#26`):** Lightweight Vite/Rolldown entry discovery (`vite.config.*`), static `import("./...")` / `React.lazy(() => import("./..."))` reachability, `.tarkik/dead_code.toml` user config, and anonymous `export default` function/arrow indexing.
- **Community & Global Access:** GitHub Discussions with automated release announcements, categorized release notes, PR templates, and full-parity READMEs in 8 languages.

---

## Planned Next

### Semantic Precision & Real-World Evidence (`P3`)
- [ ] Cross-file semantic resolution fixture matrix across Rust, Python, TypeScript, TSX, JavaScript/JSX, and Go (`#27`).
- [ ] Real-world `clone_detection` & `details` verification against pinned `vite`, `nextjs-commerce`, `trpc`, and `go-chi` repos.
- [ ] Real-project verification promotions in [capability/support.toml](capability/support.toml) as evidence expands.

---

## How to Help

- Browse open issues labeled `good first issue` or `help wanted` in [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues).
- Propose ideas or ask design questions in [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions).
- Improve or add documentation translations via [docs/i18n/LOCALIZATION.md](docs/i18n/LOCALIZATION.md).
