# Supported Languages & File Extensions

This document is the **single source of truth** for Tarkik's language grammar delivery and feature support.

Tarkik splits language grammars into two delivery tiers so the core binary stays small, fast, and 100% offline:

- **Bundled (Always Available, Offline):** Compiled directly into `tarkik` — zero download needed.
- **Dynamic (On-Demand, Minisign-Verified):** Downloaded only when you run `tarkik lang install <lang> --yes`, verified with Ed25519 + SHA-256, and lazy-loaded only when a matching file extension is scanned.

> **Grammar Delivery vs. Feature Support:** Delivery (`Bundled` vs `Dynamic`) describes how a grammar reaches the binary. Feature Support below describes what each Tarkik subsystem does once that grammar is installed and active.

---

## 1. Grammar Delivery & Extensions

| Language | ID / Aliases | Grammar Delivery | Supported Extensions | Install Command | Notes |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Python** | `python`, `py`, `pyi`, `pyw` | Bundled | `.py`, `.pyi`, `.pyw` | Built-in | Always active unless deactivated. |
| **Rust** | `rust`, `rs` | Bundled | `.rs` | Built-in | Always active unless deactivated. |
| **TypeScript** | `typescript`, `ts`, `mts`, `cts` | Dynamic | `.ts`, `.d.ts`, `.mts`, `.d.mts`, `.cts`, `.d.cts`, `.tsx` | `tarkik lang install typescript --yes` | Auto-installs and toggles companion `tsx` grammar. |
| **TSX** *(companion)* | `tsx` | Dynamic | `.tsx` | Included with `typescript` *(or `tarkik lang install tsx --yes`)* | Separate Tree-sitter parser table for JSX syntax. |
| **JavaScript** | `javascript`, `js`, `mjs`, `cjs`, `jsx` | Dynamic | `.js`, `.jsx`, `.mjs`, `.cjs` | `tarkik lang install javascript --yes` | Covers CommonJS, ES Modules, and JSX. |
| **Go** | `go`, `golang` | Dynamic | `.go` | `tarkik lang install go --yes` | Dynamic Go Tree-sitter grammar. |
| **CSS** | `css` | Bundled | `.css` | Built-in | Stylesheet grammar (no executable CFG/DFG). |
| **HTML** | `html`, `htm` | Bundled | `.html`, `.htm` | Built-in | Markup grammar (no executable CFG/DFG). |

---

## 2. Feature × Language Support Matrix

Allowed status labels: `Supported` | `Partial` | `Planned` | `Unsupported` | `N/A`

| Feature | Python | Rust | TypeScript | TSX | JavaScript | Go | CSS | HTML |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Grammar Delivery** | Bundled | Bundled | Dynamic | Dynamic | Dynamic | Dynamic | Bundled | Bundled |
| **AST / Symbols** | Supported | Supported | Supported¹ | Supported¹ | Supported¹ | Supported¹ | Supported | Supported |
| **Text Search** (`grep_source` / Tantivy) | Supported | Supported | Supported | Supported | Supported | Supported | Supported | Supported |
| **Change Impact** (`impact`) | Supported | Supported | Supported¹ | Supported¹ | Supported¹ | Supported¹ | N/A | N/A |
| **Rich Param Defaults / Call-Sites** (`details.rs`) | Supported | Supported | Planned | Planned | Planned | Planned | N/A | N/A |
| **DB / ORM Schemas** (`database.rs`) | Supported | Supported | Partial² | Partial² | Partial² | Partial² | N/A | N/A |
| **Dead-Code SCC** (`dead_code.rs`) | Supported | Supported | Partial³ | Partial³ | Partial³ | Partial³ | N/A | N/A |
| **Symbol OCC** (`symbol_occ.rs`) | Supported | Supported | Supported⁴ | Supported⁴ | Supported⁴ | Supported⁴ | Supported | Supported |
| **Clone Detection** (`clone_gate.rs`) | Supported | Supported | Planned | Planned | Planned | Planned | N/A | N/A |
| **CFG** (`flow`) | Supported | Supported | Supported¹⁵ | Supported¹ | Supported¹ | Supported¹ | Unsupported⁶ | Unsupported⁶ |
| **DFG** (`flow --dfg`) | Supported | Supported | Supported¹⁵ | Supported¹ | Supported¹ | Supported¹ | Unsupported⁶ | Unsupported⁶ |
| **Static Audit Rules** (`audit`) | Supported | Supported | Partial⁷ | Partial⁷ | Partial⁷ | Partial⁷ | N/A | N/A |

### Matrix Notes
1. **Dynamic grammar requirement:** Requires the grammar to be installed (`tarkik lang install <lang> --yes`) and active (`tarkik lang activate <lang>`). When missing or deactivated, `tarkik flow` exits with code `2` (`UnsupportedLanguage`) and prints the exact install/activate command.
2. **DB / ORM Schemas (`database.rs`):** Python supports SQLAlchemy, Django ORM, Pydantic, SQLModel, and raw SQL; Rust supports SQL DDL, `rusqlite`/`sqlx`, and typed DB structs. TypeScript, TSX, JavaScript, and Go currently inspect embedded SQL strings only (no ORM model extraction yet).
3. **Dead-Code SCC (`dead_code.rs`):** Python and Rust have full AST exemption rules (dunders, decorators, attributes, trait impls, test modules, `pub use`). Go applies exported-identifier exemptions when active; TS/TSX/JS use basic AST or export-line fallback heuristics.
4. **Symbol OCC (`symbol_occ.rs`):** Uses Tree-sitter AST digests whenever the grammar is active; TS/TSX/JS also fall back to comment-stripped line-based digests if the dynamic grammar is not installed.
5. **TypeScript declaration files (`.d.ts`, `.d.mts`, `.d.cts`):** Parsed for AST symbols and searchable by text, but contain type declarations only. `tarkik flow` intentionally skips executable CFG/DFG extraction on declaration files with an explicit diagnostic rather than emitting empty graphs.
6. **CSS & HTML flow exclusion:** Stylesheet and markup files do not have executable control flow or data flow. `tarkik flow` returns `UnsupportedLanguage` (exit code `2`) for CSS/HTML targets.
7. **Static Audit Rules (`audit`):** All 12 performance/safety detectors, embedded SQL N+1 checks, and `SEC-01..04` security rules target Python and Rust first; TS/TSX/JS/Go receive partial structural coverage.

### Issue #9 Follow-Ups
Tracked separately outside the multi-language CFG/DFG rollout:
- Expand `details.rs` rich parameter defaults, call-site bindings, and route detection to TypeScript/TSX/JavaScript and Go.
- Extend `database.rs` beyond embedded SQL strings for TS/JS ORMs (e.g., Prisma, Drizzle, TypeORM) and Go ORMs (e.g., GORM, sqlc).
- Add TypeScript/TSX/JavaScript and Go support to `clone_gate.rs`.
- Tighten language-specific exemption rules in `dead_code.rs` for TS/TSX/JS (replacing the shared Rust-style helper) and expand `audit` / `SEC-01..04` rule coverage beyond Python and Rust.

---

## 3. Non-Code, Config & Generated Files

Files without an AST code grammar are handled as follows:

| File Type / Extension | Example | Tarkik Behavior |
| :--- | :--- | :--- |
| JSON / Config | `tsconfig.json`, `tsconfig.app.json`, `tsconfig.node.json`, `package.json` | Not AST-indexed as code symbols; still searchable and readable via `grep_source` and `get_source_code`. |
| Source maps | `.map` | Not parsed as code symbols. |
| Build caches | `.tsbuildinfo` | Not parsed as code symbols. |

---

## 4. Managing Languages (Install, Status, Activate & Deactivate)

### Check all languages and their status
```bash
tarkik lang list
```

Displays every supported language with its current state (`active`, `deactivated`, or `not-installed`), source (`bundled` or `dynamic`), and location or install command.

### Install optional dynamic grammars
```bash
tarkik lang install typescript --yes   # auto-installs companion tsx too
tarkik lang install javascript --yes
tarkik lang install go --yes
```

### Activate or deactivate without uninstalling
Deactivated languages are skipped during scans and their dynamic grammar library is never loaded:

```bash
# Deactivate (alias: disable)
tarkik lang deactivate typescript      # also deactivates tsx
tarkik lang deactivate go
tarkik lang disable python

# Activate again (alias: enable)
tarkik lang activate typescript        # also activates tsx
tarkik lang activate go
tarkik lang enable python
```

Deactivation state is stored in `<tarkik_home>/disabled_langs.txt` (`$XDG_DATA_HOME/tarkik/disabled_langs.txt` or `~/.local/share/tarkik/disabled_langs.txt` on Linux/macOS, `%LOCALAPPDATA%\tarkik\disabled_langs.txt` on Windows) and persists across `tarkik update`.

---

## 5. What Tarkik Skips by Default (Environments, `node_modules`, Secrets)

To keep scans fast, token-efficient, and safe, Tarkik automatically skips the following (in addition to everything in your `.gitignore`):

| Category | Excluded by Default |
| :--- | :--- |
| **Environments & package stores** | `node_modules`, `.pnpm-store`, `venv`, `.venv`, `env`, `.env`, `virtualenv`, `.virtualenv`, `site-packages`, `.cargo`, `.gradle` |
| **Build outputs & caches** | `target`, `dist`, `build`, `out`, `bin`, `obj`, `.next`, `.nuxt`, `.turbo`, `__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache`, `.tox`, `.nox`, `.hypothesis`, `.coverage`, `.eggs` |
| **VCS, IDE & tool metadata** | `.git`, `.hg`, `.svn`, `.idea`, `.vscode`, `.vs`, `.tarkik`, `.agent`, `.gemini` |
| **Secrets & credentials** | `.env`, `.env.*`, `*.pem`, `*.key`, `*.pfx`, `*.p12`, `id_rsa*`, `id_ed25519*` (and files whose content matches known secret patterns) |

### How to Include or Inspect External Libraries & Environment Config
1. **Analyze a specific library directly (recommended):**
   Instead of indexing all of `node_modules/` or `.venv/`, run Tarkik directly on the package directory you want to understand:
   ```bash
   tarkik node_modules/my-package
   tarkik .venv/Lib/site-packages/my_package
   ```
   *(On Linux/macOS Python venvs: `tarkik .venv/lib/python3.13/site-packages/my_package`.)*
2. **Keep secrets safe (`.env.example` / `.env.template`):**
   Real `.env` / `.env.*` files are intentionally blocked so credentials are never indexed or sent to AI agents. Document required variable **names** (without real secrets) in `.env.example` or `.env.template`.
3. **Want selective library inclusion from the repo root?**
   There is currently no CLI flag (like `--include-dir`) to override `DEFAULT_EXCLUSIONS` during a root scan. Request selective include rules in a [feature request issue →](https://github.com/kartikkumawat/tarkik/issues/new?template=feature_request.yml).

---

## 6. Request a New Language or Missing Extension

Need support for **more file extensions** for an existing language (or want to request a **new language** grammar such as Java, C/C++, C#, Ruby, PHP, etc.)?

Open a feature request on GitHub:

- **[Request a Language or Extension Enhancement →](https://github.com/kartikkumawat/tarkik/issues/new?template=feature_request.yml)**
- **[Browse All Open Issues →](https://github.com/kartikkumawat/tarkik/issues)**

When filing an issue, please include:
1. The **language name** and exact **file extension(s)** (e.g., `.vue`, `.svelte`, `.astro`, `.cjs`).
2. Whether you need full **AST symbol / call-graph indexing** or only **text search (`grep_source`)**.
3. A short sample snippet or public repository link demonstrating the syntax.
