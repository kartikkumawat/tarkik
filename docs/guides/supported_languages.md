# Supported Languages & File Extensions

Tarkik splits language grammars into two tiers so the core binary stays small, fast, and 100% offline:

- **Bundled (Always Available, Offline):** Compiled directly into `tarkik` — zero download needed.
- **Dynamic (On-Demand, Minisign-Verified):** Downloaded only when you run `tarkik lang install <lang> --yes`, verified with Ed25519 + SHA-256, and lazy-loaded only when a matching file extension is scanned.

---

## 1. Full Language & Extension Matrix

| Language | ID / Aliases | Delivery | Supported Extensions | Install Command | Notes |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Python** | `python`, `py`, `pyi`, `pyw` | Bundled | `.py`, `.pyi`, `.pyw` | Built-in | Always active unless deactivated. |
| **Rust** | `rust`, `rs` | Bundled | `.rs` | Built-in | Always active unless deactivated. |
| **CSS** | `css` | Bundled | `.css` | Built-in | Always active unless deactivated. |
| **HTML** | `html`, `htm` | Bundled | `.html`, `.htm` | Built-in | Always active unless deactivated. |
| **TypeScript** | `typescript`, `ts`, `mts`, `cts` | Dynamic | `.ts`, `.d.ts`, `.mts`, `.d.mts`, `.cts`, `.d.cts`, `.tsx` | `tarkik lang install typescript --yes` | Automatically installs and toggles companion `tsx` grammar. |
| **TSX** *(companion)* | `tsx` | Dynamic | `.tsx` | Included with `typescript` *(or `tarkik lang install tsx --yes`)* | Separate Tree-sitter parser table for JSX syntax; managed automatically with `typescript`. |
| **JavaScript** | `javascript`, `js`, `mjs`, `cjs`, `jsx` | Dynamic | `.js`, `.jsx`, `.mjs`, `.cjs` | `tarkik lang install javascript --yes` | Covers CommonJS, ES Modules, and JSX. |
| **Go** | `go`, `golang` | Dynamic | `.go` | `tarkik lang install go --yes` | Full Go AST symbol and call-graph indexing. |

> **Why `.d.ts`, `.d.mts`, and `.d.cts` work automatically:** Tarkik matches the final file extension (`.ts`, `.mts`, `.cts`), so declaration files are parsed with the `typescript` grammar.

---

## 2. Non-Code, Config & Generated Files

Files without an AST code grammar are handled as follows:

| File Type / Extension | Example | Tarkik Behavior |
| :--- | :--- | :--- |
| JSON / Config | `tsconfig.json`, `tsconfig.app.json`, `tsconfig.node.json`, `package.json` | Not AST-indexed as code symbols; still searchable and readable via `grep_source` and `get_source_code`. |
| Source maps | `.map` | Not parsed as code symbols. |
| Build caches | `.tsbuildinfo` | Not parsed as code symbols. |

---

## 3. Managing Languages (Install, Status, Activate & Deactivate)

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

## 4. What Tarkik Skips by Default (Environments, `node_modules`, Secrets)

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

## 5. Request a New Language or Missing Extension

Need support for **more file extensions** for an existing language (or want to request a **new language** grammar such as Java, C/C++, C#, Ruby, PHP, etc.)?

Open a feature request on GitHub:

- **[Request a Language or Extension Enhancement →](https://github.com/kartikkumawat/tarkik/issues/new?template=feature_request.yml)**
- **[Browse All Open Issues →](https://github.com/kartikkumawat/tarkik/issues)**

When filing an issue, please include:
1. The **language name** and exact **file extension(s)** (e.g., `.vue`, `.svelte`, `.astro`, `.cjs`).
2. Whether you need full **AST symbol / call-graph indexing** or only **text search (`grep_source`)**.
3. A short sample snippet or public repository link demonstrating the syntax.
