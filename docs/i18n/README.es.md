# Tarkik (तार्किक)

**Motor de Inteligencia de Código, Grafo de Conocimiento y Análisis de Impacto de Cambios**

[English](../../README.md) · [हिन्दी](README.hi.md) · **Español** · [简体中文](README.zh-CN.md) · [日本語](README.ja.md)

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **Compatible con:** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **Lenguajes:** Rust, Python, CSS, HTML (incluidos, offline) · TypeScript/TSX, JavaScript, Go (gramáticas firmadas bajo demanda) — [matriz completa](../guides/supported_languages.md)

**Tarkik** es un motor de inteligencia de código y grafo de conocimiento escrito en Rust para repositorios grandes. En lugar de obligar a los agentes de IA a leer miles de archivos completos, Tarkik ofrece contexto progresivo eficiente en tokens, búsqueda rápida de símbolos, grafos CFG/DFG, análisis de código muerto y análisis de impacto transitivo.

Funciona **100% offline**, sin requerir Node.js ni toolchain de Rust, y todos sus binarios de lanzamiento están firmados con Minisign (Ed25519).

---

## Características principales

- **Binario nativo en Rust:** escaneo y análisis rápido sin dependencias externas.
- **98.5% menos tokens para IA:** recuperación de contexto progresiva en 5 niveles (Proyecto → Módulo → Símbolo → Relaciones → Evidencia).
- **Impacto de cambios y `review-proof`:** grafo de llamadas inverso, radio de impacto, puntuación de riesgo y pruebas relacionadas.
- **Código muerto y detección de clones:** exenciones calificadas por alcance con evidencia (`why` y referencias sin resolver) y detección estructural de clones.
- **Soporte JS/TS/Next.js:** resolución nativa de `paths` en `tsconfig.json`/`jsconfig.json`, `#imports` y `exports` condicionales de `package.json`, y puntos de entrada de Next.js.
- **Servidor MCP y bindings de Python:** integración directa con asistentes de IA y Python 3.10–3.13 (PEP 703).
- **Explorador interactivo (`tarkik ui`):** visualiza grafos de llamadas, detalles de funciones y esquemas en tu navegador.

---

## Inicio rápido

1. Descarga el binario `tarkik` para tu sistema operativo desde [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest).
2. Escanea y audita un repositorio:

```bash
tarkik .
tarkik audit .
tarkik symbols . --limit 50
tarkik impact src/main.rs .
```

3. Instala gramáticas opcionales (TypeScript, TSX, JavaScript, Go):

```bash
tarkik lang install typescript --yes
tarkik lang install javascript --yes
tarkik lang install go --yes
tarkik lang list
```

---

## Comunidad y contribuciones

- Preguntas e ideas: [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions)
- Reporte de errores y solicitudes: [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues)
- Guía de contribución: [CONTRIBUTING.md](../../CONTRIBUTING.md)
- Política de seguridad: [SECURITY.md](../../SECURITY.md)

> *La documentación principal y más reciente está en inglés: [README.md](../../README.md). ¡Las mejoras de traducción y nuevos idiomas son bienvenidos!*
