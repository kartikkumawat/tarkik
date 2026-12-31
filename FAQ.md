# Frequently Asked Questions (FAQ)

## General

### What is Tarkik?
Tarkik (तार्किक) is a fast, native Rust code intelligence, knowledge graph, and change impact engine for AI coding agents (Cursor, Claude Code, Windsurf, Copilot, Gemini CLI, Zed) and developers.

### Does Tarkik send my source code to the cloud or require an LLM?
No. Tarkik runs **100% offline** with zero cloud calls, zero telemetry uploads, and zero runtime LLM or Node.js dependencies.

### Why are some languages bundled and others installed on demand?
Rust, Python, CSS, and HTML are bundled directly into the default binary to keep downloads small (~11 MB). TypeScript, TSX, JavaScript, and Go are delivered as signed, optional dynamic grammars via:
```bash
tarkik lang install typescript --yes
tarkik lang install javascript --yes
tarkik lang install go --yes
```
See [docs/guides/supported_languages.md](docs/guides/supported_languages.md) for the full matrix.

---

## Security & Releases

### How are releases verified?
Every release ships with `SHA256SUMS.txt` and an Ed25519 Minisign signature (`SHA256SUMS.txt.sig`). The installer (`tarkik update`, `tarkik lang install`, `tarkik plugin install`) verifies signatures before writing to disk.

### How do I report a security vulnerability?
Please do **not** open a public issue. Follow [SECURITY.md](SECURITY.md).

---

## Usage & Troubleshooting

### Why does Tarkik report `Inferred` instead of `Confirmed` for some findings?
Tarkik follows the rule **"Unknown information stays unknown."** When a symbol is exported inside an app, parsed without an AST, or has unresolved same-name references, Tarkik downgrades confidence to `Inferred` and lists the exact reason in `why`.

### Does Tarkik parse `tsconfig.json` / `jsconfig.json` path aliases?
Yes. Tarkik natively parses JSONC `tsconfig.json` / `jsconfig.json` (`paths`, `baseUrl`, `extends`, `moduleResolution`) and lazy `package.json` `"imports"` / conditional `"exports"` without running Node.js or `tsc`.

### Where can I ask questions or suggest features?
- Questions & ideas: [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions)
- Bug reports & feature requests: [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues)
- Translations & multilingual READMEs: [docs/i18n/LOCALIZATION.md](docs/i18n/LOCALIZATION.md)
