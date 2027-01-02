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
- **Cross-File Semantic & Language Intelligence (`P0` / `P3`, `#30`):**
  - Cross-file semantic resolution fixture matrix across Rust, Python, TypeScript, TSX, JavaScript/JSX, and Go (`#27`).
  - Canonical construct catalogue, conformance harness, and mandatory `[[required_test_suites]]` CI gate (`#31`, `#38`, `#39`).
  - Shared `DeclarationFlags` parity (`#40`), Go implicit interfaces & OOP graph integration with `O(N)` `TreeCursor` traversal (`#42`).
  - Lazy interprocedural & cross-file DFG + taint propagation (`#43`) and taint-backed `SEC-01..09` security rules (`#44`).
  - TypeScript `abstract_method_signature` indexing and construct/grammar-node inventory suite (`#45`).

---

## Planned Next

### Real-World Evidence & Tier-2 Language Onboarding
- [ ] Promote capabilities in [capability/support.toml](capability/support.toml) and [capability/construct_support.toml](capability/construct_support.toml) from `unit_verified` → `real_project_verified` as pinned real-world evidence expands.
- [ ] Wire `taint_security` and `interproc_dfg` into optional CLI/MCP commands (keeping cold-scan overhead at zero and preserving the 10 MiB release binary cap).
- [ ] Onboard Tier-2 languages (`planned`): Java, C, C++, C#, Kotlin, PHP, Ruby, Swift.

---

## How to Help

- Browse open issues labeled `good first issue` or `help wanted` in [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues).
- Propose ideas or ask design questions in [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions).
- Improve or add documentation translations via [docs/i18n/LOCALIZATION.md](docs/i18n/LOCALIZATION.md).
