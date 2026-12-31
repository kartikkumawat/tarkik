# Localization Strategy (`docs/i18n/`)

English ([README.md](../../README.md)) is the **single authoritative source** for Tarkik documentation.
Multilingual READMEs make the project easier, friendlier, and more accessible for developers worldwide.

## Supported Languages

| Language | Code | File |
|---|---|---|
| English (source) | `en` | [README.md](../../README.md) |
| Simplified Chinese (简体中文) | `zh-CN` | [README.zh-CN.md](README.zh-CN.md) |
| Spanish (Español) | `es` | [README.es.md](README.es.md) |
| Hindi (हिन्दी) | `hi` | [README.hi.md](README.hi.md) |
| Arabic (العربية) | `ar` | [README.ar.md](README.ar.md) |
| Portuguese (Português) | `pt-BR` | [README.pt-BR.md](README.pt-BR.md) |
| French (Français) | `fr` | [README.fr.md](README.fr.md) |
| Japanese (日本語) | `ja` | [README.ja.md](README.ja.md) |

## Translation Guidelines

1. **Preserve technical literals verbatim:** never translate code blocks, CLI commands, flags, URLs, crate/file names, JSON keys, or version numbers.
2. **Keep relative links valid for `docs/i18n/`:**
   - `docs/...` → `../...`
   - `LICENSE`, `NOTICE`, `CONTRIBUTING.md`, `SECURITY.md`, `llms.txt` → `../../...`
3. **Keep the unified language switcher bar** directly below `# Tarkik (तार्किक)`.
4. **Natural developer prose:** prefer clear, idiomatic phrasing over literal word-for-word translation.
5. **Adding a new language:** open a PR adding `docs/i18n/README.<lang>.md` and add it to the switcher bar across existing READMEs.
