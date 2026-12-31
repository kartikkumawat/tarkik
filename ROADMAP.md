# Tarkik Roadmap

Tarkik follows **Semantic Versioning** (`vMAJOR.MINOR.PATCH`). Current release line: **`v0.3.x`**.
For what is already implemented and verified per language, see [capability/support.toml](capability/support.toml) and [docs/guides/supported_languages.md](docs/guides/supported_languages.md).

---

## Recently Shipped (`v0.3.x`)

- **Native JS/TS Module Resolution:** `tsconfig.json` / `jsconfig.json` `paths`, `baseUrl`, `extends`, `package.json` `#imports` & conditional `exports`, `moduleResolution` modes (`bundler`, `node16`, `nodenext`), and `.js` → `.ts`/`.tsx`/`.d.ts` substitution.
- **Smart Dead-Code Analysis:** Next.js convention entrypoints, JSX/namespace/default-export tracking, `why` evidence, `unresolved_reference_count`, and 3-tier scope-qualified exemptions.
- **Multi-Language Parity (`P1`):** Structural `clone_detection` and semantic `details` (control flow, call sites, JSX component invocations, Go variadic params) for JavaScript, TypeScript, TSX, and Go.
- **React/JSX Accuracy:** `React.memo` / `forwardRef` component indexing and upstream Tree-sitter `0.23` false-positive filtering (bare `&` / `&#` in JSX and comma-separated CSS `@keyframes`).
- **Community & Global Access:** GitHub Discussions with automated release announcements, categorized release notes, PR templates, and full-parity READMEs in 8 languages.

---

## Planned Next

### Framework & Config Intelligence
- [ ] Lightweight Vite / Rolldown entry discovery (gated on `vite` in `package.json`, native Rust, no Node.js required).
- [ ] User-defined entrypoints and ignore rules in `.tarkik/` config for plugin registries and reflection-based callers.
- [ ] Static `import("./...")` / `React.lazy(() => import("./..."))` reachability edges in dead-code analysis.
- [ ] Anonymous `export default` function/component indexing.

### Context & MCP Performance (`v0.4.x`)
- [ ] Context delta caching (LRU, TTL, memory bounds, immutable snapshot IDs).
- [ ] Bounded parallel `batch_calls` MCP tool (read-only allowlist, max 10 calls, per-call timeout).

### Semantic Precision (`v0.5.x`)
- [ ] Expanded language-specific cross-file resolution fixtures (import aliases, shadowing, re-exports, nested module paths) across all supported languages.
- [ ] Real-project verification promotions in [capability/support.toml](capability/support.toml) as evidence expands.

---

## How to Help

- Browse open issues labeled `good first issue` or `help wanted` in [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues).
- Propose ideas or ask design questions in [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions).
- Improve or add documentation translations via [docs/i18n/LOCALIZATION.md](docs/i18n/LOCALIZATION.md).
