# Tarkik (तार्किक)

**Motor de Inteligencia de Código, Grafo de Conocimiento y Análisis de Impacto de Cambios de Alto Rendimiento**

[English](../../README.md) · [简体中文](README.zh-CN.md) · **Español** · [हिन्दी](README.hi.md) · [العربية](README.ar.md) · [Português](README.pt-BR.md) · [Français](README.fr.md) · [日本語](README.ja.md)

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.10--3.13%20Free--Threaded%20(PEP%20703)-blue.svg)](https://peps.python.org/pep-0703/)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-green.svg)](https://modelcontextprotocol.io/)
[![Tests](https://img.shields.io/badge/Tests-166%20Passing%20(0%20Failed)-brightgreen.svg)](../testing/task_and_test_matrix.md)
[![GitHub Stars](https://img.shields.io/github/stars/kartikkumawat/tarkik?style=social)](https://github.com/kartikkumawat/tarkik/stargazers)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **Compatible con:** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **Lenguajes:** Rust, Python, CSS, HTML (incluidos, offline) · TypeScript/TSX, JavaScript, Go (gramáticas firmadas bajo demanda) — [matriz completa](../guides/supported_languages.md)

Tarkik (del sánscrito *Tārkik*, que significa *Razonador Lógico / Analítico*) es un motor de inteligencia de código y grafo de conocimiento de grado industrial diseñado para repositorios de software a gran escala. Construido en Rust de alto rendimiento por **Kartik Kumawat**, con bindings de Python de sobrecarga cero y soporte estándar para el servidor Model Context Protocol (MCP), Tarkik transforma el código fuente en bruto en un grafo de conocimiento autoritativo, consultable y consciente de las revisiones.

En lugar de obligar a los asistentes de codificación de IA (como Cursor, Claude Code y agentes autónomos) a leer a ciegas miles de archivos fuente, Tarkik Engine proporciona contexto arquitectónico por capas y eficiente en tokens, búsqueda rápida de símbolos mediante BM25, actualizaciones incrementales de submilisegundos y análisis transitivo de impacto de cambios.

---

## Aspectos destacados y rendimiento

- **Rendimiento a nivel de C y pipeline PGO:** La optimización guiada por perfil (PGO), combinada con Fat LTO de una sola unidad de generación de código, incrementa el rendimiento de ingesta a **214,709 líneas/s** (+79.9%) y reduce la latencia de resolución de referencias a **11.80 ms** (aceleración de 3.8x), todo dentro de un ejecutable depurado de **11.0 MB**.
- **Explorador interactivo de flujos de trabajo y esquemas (`tarkik ui`):** Interfaz web en el navegador basada en HTTP/SSE de bucle invertido en Rust puro, con un grafo de llamadas por capas al estilo de GitHub Workflows, zoom y desplazamiento anclados al cursor, minimapa, cambio de raíz, parámetros y valores por defecto de funciones, argumentos pasados en el sitio de llamada, condiciones de flujo de control, expectativas de esquemas ORM/SQL y exportación de instantáneas HTML sin conexión.
- **Auditoría estática profunda de código y memoria (`tarkik audit`):** 12 reglas automatizadas de compilador detectan reasignaciones de búfer, clonación excesiva, boxing primitivo en heap, sobrecarga de comprobación de límites y contención de bloqueos en **423 ms** sobre más de 31,500 líneas de código, con puntuación de salud automatizada ($0.0 \dots 100.0$).
- **Alto rendimiento de ingesta:** Escanea, calcula hashes (BLAKE3), analiza sintácticamente (Tree-sitter) e indexa semánticamente repositorios a **más de 36,000 líneas/s** (~180 archivos/s) en modo desarrollo base y a **más de 208,000 líneas/s** en modo release (verificado en un backend de producción de 26,131 líneas en **814.83 ms**). En repositorios pequeños (~10k LOC) con `--persist`, el rendimiento de la primera ejecución es menor porque la creación de SQLite WAL y `fsync` dominan el tiempo total; los escaneos repetidos en memoria superan las 50k líneas/s.
- **98.5% de reducción de tokens en LLM:** Reemplaza la lectura por fuerza bruta de archivos completos por una recuperación de contexto progresiva y precisa de 5 niveles (Niveles 1–5), reduciendo el consumo típico de contexto del agente de más de 75,000 tokens a **menos de 1,200 tokens**.
- **Actualizaciones incrementales de submilisegundos:** Seguimiento de dependencias inspirado en Salsa y reanálisis de subárboles sucios con Tree-sitter y **early-cutoff** (< 0.5 ms), evitando invalidaciones en cascada mientras se edita código activamente.
- **Búsqueda de texto completo Tantivy BM25:** Búsqueda en submilisegundos (< 1.0 ms) de símbolos y conceptos en docstrings en lenguaje natural con ponderación por campo (`name^4.0`, `signature^2.0`, `docstring^1.0`).
- **Impacto transitivo de cambios y vinculación de pruebas:** Analiza grafos de llamadas inversos en **7.5 ms** sobre más de 20,000 líneas de código, calculando la severidad del impacto (`Local`, `Subsystem`, `Breaking`), puntuaciones de riesgo calibradas ($0.0 \dots 100.0$) y el conjunto mínimo de pruebas que deben ejecutarse.
- **Python 3.10–3.14 Free-Threaded (PEP 703):** Ejecución paralela real en múltiples núcleos con liberación cooperativa del GIL (`py.detach`) y cero condiciones de carrera en Python 3.11, 3.13 y 3.14.
- **Almacenamiento e historial:** Modo WAL de SQLite con instantáneas de punto de control Zstandard L7 que logran un **ahorro de almacenamiento del 88% al 90%** (grafo comprimido de 708 KB a 85 KB).

---

## Inicio rápido: ejecutable independiente (sin Cargo ni Rust)

Los usuarios finales, ingenieros de QA y asistentes de codificación de IA ejecutan **Tarkik** directamente mediante binarios nativos independientes y ruedas de Python con **cero dependencias de Rust o herramientas de compilación**:

### Binario principal frente a complementos opcionales y actualizaciones

**Solo se requiere el único ejecutable `tarkik`.** Todos los análisis principales y flujos de trabajo de agentes de IA se ejecutan **100% offline** sin llamadas de red:

| Componente | Entrega | Qué incluye / Qué se requiere |
| :--- | :--- | :--- |
| **Binario principal (`tarkik` / `tarkik.exe`)** | **Requerido (siempre incluido, offline)** | Escaneo de repositorios (`tarkik .`), `audit`, `impact`, `tarkik mcp` (servidor MCP stdio síncrono), SQLite WAL + Zstandard, búsqueda Tantivy BM25 y gramáticas integradas de **Rust, Python, CSS y HTML**. |
| **Plugin de interfaz Explorer (`explorer` / alias `ui`)** | **Opcional (bajo demanda, verificado con Minisign)** | Interfaz web interactiva (`tarkik ui` o `tarkik explorer`; `tarkik plugin install ui --yes` y `tarkik plugin install explorer --yes` instalan el mismo binario `tarkik-explorer`). |
| **Gramáticas de lenguajes adicionales** | **Opcional (bajo demanda, carga diferida)** | Gramáticas dinámicas de Tree-sitter (**`typescript`**, **`tsx`**, **`javascript`**, **`go`**) mediante `tarkik lang install <lang> --yes`. Verificadas con Ed25519 + SHA-256 y nunca cargadas hasta escanear una extensión coincidente. |

#### Gestión de complementos y autoactualización (`tarkik update`)
```bash
# Check for a newer Tarkik release (strictly read-only, no disk writes)
tarkik update --check

# Upgrade core binary and any installed plugins/grammars atomically
tarkik update --yes

# Install optional explorer UI ('ui' and 'explorer' are interchangeable aliases)
tarkik plugin install ui --yes          # same as: tarkik plugin install explorer --yes
tarkik plugin list

# Install optional dynamic Tree-sitter language grammars
tarkik lang install typescript --yes   # includes .ts/.d.ts/.mts/.cts and .tsx automatically
tarkik lang install javascript --yes   # includes .js/.jsx/.mjs/.cjs
tarkik lang install go --yes

# See all languages and their status (active / deactivated / not-installed)
# Full language & extension list + request more: docs/guides/supported_languages.md
tarkik lang list

# Easily activate or deactivate any language without uninstalling it
tarkik lang deactivate typescript      # alias: disable (also deactivates .tsx)
tarkik lang activate typescript        # alias: enable (also activates .tsx)

# Launch Explorer UI (both commands work identically)
tarkik ui . --root-file src/main.rs
tarkik explorer . --root-file src/main.rs

# Start the embedded synchronous MCP server directly from the core binary
tarkik mcp . --persist
```

#### Desinstalar Tarkik
- **Windows (PowerShell):**
  ```powershell
  # Remove installed binaries (if installed via install_local.ps1)
  Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\tarkik"
  # Remove cached plugins, grammars, and signed manifests (optional)
  Remove-Item -Recurse -Force "$env:USERPROFILE\.tarkik"
  # Remove a repository's local index (optional, run inside the repo)
  Remove-Item -Recurse -Force ".tarkik"
  ```
- **Linux y macOS:**
  ```bash
  # Remove installed binaries
  rm -f ~/.local/bin/tarkik ~/.local/bin/tarkik-mcp
  # Remove cached plugins, grammars, and signed manifests (optional)
  rm -rf ~/.tarkik
  # Remove a repository's local index (optional, run inside the repo)
  rm -rf .tarkik
  ```
- **SDK de Python:**
  ```bash
  pip uninstall tarkik
  ```

### 1. Linux y macOS (`x86_64`, `aarch64` / Apple Silicon)

Ejecuta el instalador local o de lanzamiento para colocar `tarkik` en `~/.local/bin`:
```bash
./scripts/install_local.sh
```

O ejecuta el binario independiente directamente:
```bash
# In-memory repository scan & architecture overview
./tarkik .

# Deep static code & memory audit (12 compiler optimization rules)
./tarkik audit .

# Change impact analysis & test blast radius
./tarkik impact save_snapshot .

# Start embedded MCP server for AI coding assistants (zero extra binary needed)
./tarkik mcp . --persist

# Launch interactive browser workflow & schema explorer (downloads verified plugin on first use if absent)
./tarkik ui . --root-file src/main.rs
```

### 2. Windows (`x86_64`, CRT enlazado estáticamente)

Los binarios de Windows integran el runtime de C (`+crt-static`) sin dependencias externas de DLL (no requieren `VCRUNTIME140.dll`):
```powershell
# One-step local installer (installs to %LOCALAPPDATA%\Programs\tarkik\bin and adds to PATH)
.\scripts\install_local.ps1

# Or run directly from anywhere:
.\tarkik.exe "D:\path\to\repo" --persist
.\tarkik.exe audit "D:\path\to\repo"
.\tarkik.exe impact save_snapshot "D:\path\to\repo"
.\tarkik.exe ui "D:\path\to\repo" --root-file app/main.py
.\tarkik-mcp.exe "D:\path\to\repo" --persist
```

### 3. Rueda precompilada de Python (`.whl`)

Instala los bindings nativos de Python directamente con `pip` sin necesitar Rust ni Maturin:
```bash
# Download from GitHub Releases (https://github.com/kartikkumawat/tarkik/releases) or install a local wheel:
# Linux
pip install dist/tarkik-0.3.12-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist\tarkik-0.3.12-cp313-cp313-win_amd64.whl
```

Para ver las opciones completas de despliegue independiente, variables de entorno y ejemplos con Docker/CI, consulta la [**Guía de ejecutable independiente y cero dependencias**](../guides/standalone_executable_guide.md).

---

## Documentación técnica y guías de integración

La documentación completa está disponible en [`docs/`](../):

| Guía | Audiencia objetivo | Contenidos principales |
| :--- | :--- | :--- |
| [**Lenguajes y extensiones soportados**](../guides/supported_languages.md) | Todos los usuarios | Matriz completa de gramáticas incluidas y dinámicas, extensiones soportadas, comandos de activación/desactivación y enlace para solicitar más. |
| [**Resumen de capacidades (lenguaje sencillo)**](../guides/capabilities.md) | Todos los usuarios | Recorrido claro por scan/`--persist`, `audit`, `impact`, `flow`, `symbols`, `context-lint`, `review-proof`, `find-reusable`, `mcp`, `ui`, `update` y `plugin`/`lang`. |
| [**Inicio rápido para agentes de IA**](../guides/ai_agent_quickstart.md) | Usuarios de Cursor, Claude Code, Windsurf | Configuración paso a paso de MCP, valores por defecto de parámetros, flujo de trabajo en 4 pasos, `.cursorrules`/`CLAUDE.md` listos para copiar, ejemplo práctico de reducción de tokens y FAQ de resolución de problemas. |
| [**Referencia completa de capacidades y características**](../capabilities_and_reference.md) | Todos los usuarios y agentes | Referencia completa de `v0.3.x`: comandos CLI, todas las reglas `OPT`/`SEC`/`SQL`, herramientas MCP 16+1, `.tarkik/spec.toml`, Explorer, SCIP y SDK de Python. |
| [**Guía de ejecutable independiente**](../guides/standalone_executable_guide.md) | Usuarios finales y DevOps | Ejecución completamente independiente de Tarkik en Linux, macOS y Windows sin Cargo ni Rust. |
| [**Guía de compilación, multiplataforma y CI/CD**](../guides/build_and_cross_platform_guide.md) | Desarrolladores y DevOps | Compilación para Windows, Linux y macOS, empaquetado de ruedas Python (`.whl`) y flujos de trabajo CI/CD de GitHub Actions. |
| [**Guía de lanzamientos y changelog**](../releasing.md) | Mantenedores | Conventional Commits, flujo de `CHANGELOG.md`, incremento de versiones, etiquetado y firma de lanzamientos con Minisign. |
| [**Especificación técnica y plano arquitectónico**](../architecture/technical_specification.md) | Arquitectos de sistemas e ingenieros | Especificación completa de arquitectura en 12 fases, diseño de memoria e invariantes de producción. |
| [**Informe de auditoría de producción de Salon Backend**](../testing/production_audit/salon_backend_production_audit_report.md) | Ingenieros de QA y plataforma | Validación en vivo sobre 26,131 LOC, 123 archivos, trazado del flujo de autenticación y auditoría de normalización telefónica E.164. |
| [**Guía del CLI para desarrolladores y operadores**](../guides/cli_usage_guide.md) | Usuarios de CLI y DevOps | Argumentos del CLI, modo WAL `--persist`, `audit`, `impact`, `ui` y flujos de trabajo en terminal. |
| [**Guía del explorador de flujos y esquemas (`tarkik ui`)**](../guides/explorer_ui_guide.md) | Desarrolladores humanos y arquitectos | Navegación interactiva en DAG, inspector de valores por defecto/argumentos/condiciones de funciones, vista de esquema de BD, API HTTP/SSE y exportación HTML. |
| [**Guía del servidor MCP e integración con agentes de IA**](../guides/mcp_usage_guide.md) | Agentes de IA, Cursor, Windsurf, Claude | 16 herramientas de solo lectura + `edit_lines` (`--allow-writes`), defensas zero-trust, `verify_diff` y presupuestos de tokens. |
| [**Guía del SDK de Python y PEP 703**](../guides/python_integration_guide.md) | Desarrolladores de Python y pipelines de IA | Compilación de ruedas con Maturin, API de Python, herramientas de LangChain y paralelismo multinúcleo. |
| [**Matriz maestra de estado de tareas y pruebas**](../testing/task_and_test_matrix.md) | Equipo de ingeniería | Matriz maestra de verificación que registra las 166 pruebas unitarias y de integración superadas. |

---

## Los 6 principios arquitectónicos fundamentales

Cada crate y algoritmo de Tarkik Engine cumple seis principios fundamentales:

1. **El código fuente es la autoridad:** Los resúmenes sintetizados y los grafos nunca reemplazan al código fuente original.
2. **El análisis debe ser consciente de las revisiones:** Cada nodo, arista y respuesta de contexto está vinculado al hash de revisión del código fuente (BLAKE3 / commit de Git).
3. **El análisis debe ser incremental:** Modificar una función solo actualiza los componentes afectados; los reescaneos completos están estrictamente prohibidos para ediciones.
4. **Los datos derivados deben ser reconstruibles:** Los índices, cachés de AST y bases de datos de grafos son efímeros y pueden purgarse y reconstruirse de forma determinista.
5. **La información desconocida permanece desconocida:** Nunca se adivinan relaciones. El análisis estático etiqueta explícitamente la confianza: `Confirmed`, `Inferred` o `Unresolved`.
6. **Recuperación progresiva de contexto:** Devuelve los datos en 5 niveles jerárquicos (Nivel 1 Proyecto $\to$ Nivel 2 Módulo $\to$ Nivel 3 Símbolo $\to$ Nivel 4 Relaciones $\to$ Nivel 5 Evidencia) para minimizar el consumo de tokens en LLM.

---

## Esquema de representación de contexto en 5 niveles

```
Level 1: Project Overview
  └── Total files, languages, lines, symbol counts, call graph metrics, storage savings.
Level 2: Module & File Context
  └── File hierarchies, imports, exports, module-level symbols, responsibility summaries.
Level 3: Symbol Context (Functions, Types, Classes)
  └── Signatures, parameters, return types, docstrings, variable definitions, error paths.
Level 4: Relationship Context (Call Graph, Impact & Reachability)
  └── Directed edges: CALLS, IMPORTS, INHERITS, READS_FROM, WRITES_TO, ROUTES_TO, TESTED_BY.
Level 5: Evidence & Source Code
  └── Line-bounded source snippets, cryptographic BLAKE3 hashes, confidence scores.
```

---

## Arquitectura del workspace (15 crates y ejecutables)

```
tarkik/
├── Cargo.toml
├── apps/
│   ├── tarkik-cli/         # Developer CLI interface (scanning, impact analysis, code audit, browser UI)
│   └── tarkik-mcp/         # Model Context Protocol (MCP) server (16 read-only + edit_lines + compact mode)
├── crates/
│   ├── tarkik-core/        # Fundamental domain types (SymbolId, Span, Confidence, StringInterner)
│   ├── tarkik-filesystem/  # Multi-threaded filesystem scanner (ignore), streaming BLAKE3 hasher
│   ├── tarkik-language/    # Language registry & CST grammars (Rust, Python)
│   ├── tarkik-parser/      # Tree-sitter ParserPool, iterative AST walker, heap recursion guards
│   ├── tarkik-semantic/    # Scope trees, SymbolTable, resolution, function details & DB/SQL extraction
│   ├── tarkik-graph/       # Petgraph StableGraph backend, compact reverse adjacency, cycle detection
│   ├── tarkik-storage/     # rusqlite WAL persistence, Zstandard L7 snapshots (~90% compression)
│   ├── tarkik-incremental/ # Salsa incremental runtime, dirty-subtree edits, early-cutoff engine
│   ├── tarkik-context/     # Tantivy BM25 search index, multi-signal ranking, BPE token budget engine
│   ├── tarkik-impact/      # Change impact analysis, transitive blast radius, polyglot test linkage
│   ├── tarkik-analyzer/    # 12 static analysis rules (allocations, cloning, boxing, locks, cycles)
│   ├── tarkik-explorer/    # Real-time web explorer with interactive DAG visualizer & SSE updates
│   └── tarkik-python/      # Native PyO3 0.29+ SDK, PEP 703 Free-Threaded Python bindings
└── python/
    └── tarkik/             # Python package with PEP 561 / PEP 695 type stubs (tarkik.pyi)
```

---

## Integración con Model Context Protocol (MCP)

`tarkik-mcp` (y el subcomando integrado `tarkik mcp`) expone herramientas mediante JSON-RPC 2.0 sobre stdio con aislamiento de diagnósticos en stderr. Consulta el [Inicio rápido para agentes de IA](../guides/ai_agent_quickstart.md) para la configuración en Cursor, Claude Code y Windsurf.

### Conjunto de herramientas estándar (`--toolset legacy`, por defecto): 16 herramientas de solo lectura

| Nombre de herramienta MCP | Propósito | Nivel progresivo |
| :--- | :--- | :---: |
| `get_project_overview` | Nivel 1: arquitectura del proyecto, lenguajes, símbolos y métricas de almacenamiento | Nivel 1 |
| `search_symbols` | Búsqueda léxica multicampo Tantivy BM25 y de conceptos en docstrings con soporte booleano/regex | Nivel 2–3 |
| `get_file_context` | Nivel 2: estructura del archivo, conteo de líneas, símbolos declarados e importaciones | Nivel 2 |
| `get_function_context`| Nivel 3: firma de la función, docstring, rango exacto, confianza y llamadores | Nivel 3 |
| `get_call_graph` | Nivel 4: recorrido dirigido de llamadores/llamados con profundidad configurable | Nivel 4 |
| `get_dependencies` | Invocaciones salientes de símbolos, dependencias de módulo y referencias | Nivel 4 |
| `get_source_code` | Nivel 5: líneas de código acotadas con verificación criptográfica BLAKE3 | Nivel 5 |
| `get_analysis_status` | Estado de frescura, hash de revisión, tasa de resolución y tiempos de ejecución | Meta |
| `build_context` | Ensamblaje progresivo de contexto en 5 niveles estrictamente acotado por presupuesto de tokens LLM | Niveles 1–5 |
| `grep_source` | Búsqueda rápida por regex / subcadena en código fuente con coordenadas de línea | Búsqueda |
| `analyze_change_impact`| Radio de impacto transitivo, puntuación de riesgo (0–100), vinculación de pruebas políglota y comando mínimo de pruebas | Impacto |
| `verify_diff` | Seguridad AST determinista pre-commit en `<10ms` (`SEC-01..04`), paridad de Config/Env, descubrimiento de pruebas de regresión a 2 saltos y dossier de revisión (`mode='review'`) | Verificación |
| `export_handoff` | Instantánea compacta de traspaso de sesión (`<= 600` tokens) con errores críticos, hashes del `read_set` activo y símbolos modificados sin probar | Traspaso |
| `explain_symbol` | Explicación determinista AST/grafo que separa hechos del AST de hechos del grafo (sin LLM) | Nivel 3–4 |
| `summarize_file` | Resumen determinista de archivo con importaciones y símbolos exportados frente a privados agrupados por tipo (sin LLM) | Nivel 2 |
| `batch_calls` | Ejecuta hasta 10 llamadas independientes de solo lectura en un solo viaje de ida y vuelta con concurrencia acotada (sin anidamiento ni escrituras) | Lote |

*(Nota sobre alias: `get_impact_analysis` también se acepta como alias de `analyze_change_impact` en modo legacy.)*

### Herramienta mutadora opcional (`--allow-writes`)

| Nombre de herramienta MCP | Propósito | Restricción |
| :--- | :--- | :---: |
| `edit_lines` | Edita atómicamente rangos de líneas usando hashes de línea de 3 caracteres con validación `read_set` de STORM, precondiciones OCC opcionales de símbolo y preservación de CRLF | Requiere `--allow-writes` |

### Modo de conjunto compacto (`--toolset compact` en `tarkik-mcp`)

Para minimizar la sobrecarga de tokens del esquema de herramientas MCP en los prompts del sistema del cliente, inicia `tarkik-mcp --toolset compact` para consolidar el catálogo en 3 herramientas fachada de solo lectura (más 1 herramienta mutadora opcional cuando se pasa `--allow-writes`):

| Nombre de herramienta compacta | Modos / Propósito | Restricción |
| :--- | :--- | :---: |
| `tarkik_explore` | `overview`, `search`, `dependencies`, `status` | Solo lectura |
| `tarkik_expand` | `file`, `symbol`, `call_graph`, `source`, `context`, `grep` | Solo lectura |
| `tarkik_verify` | `impact`, `verify_diff`, `export_handoff` | Solo lectura |
| `tarkik_edit` | Ediciones atómicas por rango de líneas (mismo contrato que `edit_lines`) | Requiere `--allow-writes` |

---

## Guía de optimización para agentes de IA y ajuste de parámetros

Los asistentes de codificación de IA (Cursor, Claude Code, Windsurf, agentes autónomos ReAct) operan con ventanas de tokens finitas y sufren una degradación severa del razonamiento ("perdido en el medio") cuando reciben archivos enteros.

Tarkik Engine permite **interacciones precisas de menos de 1,500 tokens** (una **reducción de tokens del 98.5%**) mediante recuperación progresiva de contexto y parámetros de herramienta calibrados.

### Parámetros recomendados para agentes de IA

| Herramienta | Parámetro recomendado | Coste en tokens LLM | Estrategia de optimización |
| :--- | :--- | :---: | :--- |
| `get_project_overview` | `{}` (no arguments) | **~100 tokens** | Ejecutar una vez al iniciar el agente. Conoce el tamaño del repo, lenguajes y ciclos sin leer código fuente. |
| `search_symbols` | `query: "...", kind: "function", limit: 5` | **~250 tokens** | Fija `limit: 5` (nunca el valor por defecto 20) y restringe `kind` para evitar volcar candidatos al prompt. |
| `get_function_context`| `symbol_name: "AuthService.login"` | **~250 tokens** | Recupera firma, rango exacto, docstring, llamadores y llamados. Evita abrir el archivo contenedor. |
| `get_call_graph` | `direction: "callees", max_depth: 2` | **~350 tokens** | Mantén `max_depth: 1..2` para evitar explosión exponencial en grafos de dependencias densos. |
| `get_source_code` | `file_path: "...", start_line: 45, end_line: 78` | **~200 tokens** | **Especifica siempre `start_line` y `end_line`.** Nunca traigas archivos completos al contexto del LLM. |
| `build_context` | `query: "...", max_tokens: 2000, max_depth: 2` | **~1,500–2,000 tokens** | Empaqueta automáticamente un contexto equilibrado de 5 niveles acotado estrictamente por `max_tokens`. |
| `analyze_change_impact`| `symbol_name: "...", max_depth: 3` | **~350 tokens** | **Obligatorio antes de editar código.** Calcula radio de impacto, severidad y comando mínimo de pruebas. |

### Flujo de trabajo estándar en 4 pasos para agentes autónomos

```mermaid
flowchart LR
    A["1. Overview\n(get_project_overview\n~100 tokens)"] --> B["2. Symbol Discovery\n(search_symbols limit=5\n~250 tokens)"]
    B --> C["3. Flow Inspection\n(get_function_context\n~250 tokens)"]
    C --> D["4. Pre-Edit Impact\n(analyze_change_impact\n~350 tokens)"]
    D --> E["5. Minimal Test Run\n(Run recommended test command)"]
```

### Directiva para agentes lista para usar (para `.cursorrules`, `CLAUDE.md` o prompts de sistema)

```markdown
# Tarkik AI Agent Directives
- NEVER read entire source files blindly when searching for logic or symbols.
- Call `get_project_overview` once first (< 150 tokens) to understand repository architecture.
- Use `search_symbols` with `limit: 5` and explicit `kind` ('function', 'class') for discovery.
- Use `get_function_context` (< 300 tokens) to inspect signatures, callers, and callees.
- Use `get_source_code` with explicit `start_line` and `end_line` to inspect implementations.
- ALWAYS call `analyze_change_impact` before proposing or making edits to assess blast radius.
- Execute the `recommended_test_command` returned by impact analysis to verify modifications.
```

---

## SDK de Python (Python 3.13+ Free-Threaded / PEP 703)

Tarkik expone inteligencia nativa de alta velocidad directamente a Python a través de `tarkik-python` (Maturin + PyO3 0.22+):

```python
import tarkik

# 1. Open repository (streaming ingestion + graph build + Tantivy index)
engine = tarkik.TarkikEngine.open(".")

# 2. Level 1 Project Overview
overview = engine.get_project_overview()
print(f"Indexed {overview.total_symbols_indexed:,} symbols across {overview.source_files_analyzed} files.")

# 3. Tantivy BM25 Full-Text Symbol Search
hits = engine.search_symbols("save_snapshot", limit=5)
for h in hits:
    print(f"[{h.kind}] {h.qualified_name} (score={h.relevance_score:.2f}) -> {h.file_path}:{h.start_line}")

# 4. Token-Bounded Progressive Context Bundle for AI
bundle = engine.build_context("compression snapshot", max_tokens=2000, max_depth=2)
print(f"Tokens consumed: {bundle.budget.tokens_used} / {bundle.budget.max_tokens}")

# 5. Change Impact Analysis & Test Linkage
impact = engine.analyze_impact("save_snapshot", max_depth=5)
print(f"Blast Severity: {impact.severity.upper()} | Risk: {impact.risk_score:.1f}/100.0")
print(f"Direct Callers: {len(impact.direct_callers)} | Transitive Callers: {len(impact.transitive_callers)}")
print(f"Affected Tests: {len(impact.affected_tests)}")
print(f"Minimal Test Command: {impact.recommended_test_command}")

# 6. Deep Static Code & Memory Audit (12 Compiler Rules)
report = engine.audit_code_quality()
print(f"Code Health Score: {report.health_score:.1f} / 100.0 (Audited {report.lines_analyzed} lines in {report.elapsed_ms:.1f}ms)")
for s in report.suggestions[:3]:
    print(f"[{s.severity}] {s.rule_id} at {s.file_path}:{s.start_line} -> {s.recommended_fix}")
```

---

## Uso del CLI: ejecutable independiente y flujos de trabajo para desarrolladores

Puedes ejecutar todas las funciones del CLI directamente con el binario independiente `tarkik` sin tener Cargo ni Rust instalados. (Si estás desarrollando el propio Tarkik Engine, antepón `cargo run -p tarkik-cli --` a los comandos.)

### 1. Indexación de repositorio y resumen de arquitectura
```bash
# Standalone binary (Standard)
tarkik <path_to_repo> [--persist]

# When modifying Tarkik engine source (Rust developers only)
cargo run -p tarkik-cli -- <path_to_repo> [--persist]
```

### 2. Auditoría estática profunda de código y memoria (12 reglas de optimización)
```bash
tarkik audit [path_to_repo]
```

Evalúa abstracciones de coste cero en Rust (asignaciones en bucles, clonación excesiva, boxing primitivo en heap, comprobaciones de límites, despacho dinámico, contención de bloqueos, fugas de memoria y sobrecarga de monomorfización), devolviendo una puntuación de salud de código calibrada ($0.0 \dots 100.0$) y sugerencias precisas por línea.

### 3. Análisis de impacto de cambios y radio de afectación
```bash
tarkik impact save_snapshot <path_to_repo>
```

### 4. Explorador interactivo de flujos de trabajo y esquemas de BD (`tarkik ui`)
```bash
# Live browser UI with auto-reload SSE file watching (zero Node/npm dependencies)
tarkik ui <path_to_repo> --root-file src/main.py

# Export standalone single-file HTML workflow snapshot
tarkik ui <path_to_repo> --root-file src/main.rs --export-html workflow.html
```

### 5. Pipeline de compilación con optimización guiada por perfil (PGO)
```bash
# Automated 5-phase PGO pipeline with llvm-profdata and Fat LTO
./scripts/pgo_build.sh
```

Ejemplo de salida:
```
============================================================
 CHANGE IMPACT ANALYSIS & BLAST RADIUS
 Target Query:         save_snapshot
============================================================
Target Symbol:         save_snapshot (method)
Qualified Name:        StorageEngine::save_snapshot
Enclosing File:        crates/tarkik-storage/src/db.rs
Declared Visibility:   Public
Blast Severity:        breaking
Risk Score:            75.0 / 100.0
Direct Callers (d=1):  4
Transitive Callers:    22 callers across 4 crates
Affected Tests:        21 tests identified across workspace
------------------------------------------------------------
RECOMMENDED TEST COMMAND:
  > cargo test test_snapshot_creation_compression_roundtrip test_mcp_tool_analyze_change_impact ...
============================================================
```

---

## Verificación e índice de documentación

### Guías completas de arquitectura e integración
- **Resumen de capacidades (lenguaje sencillo):** [docs/guides/capabilities.md](../guides/capabilities.md)
- **Inicio rápido para agentes de IA (Cursor, Claude Code, Windsurf):** [docs/guides/ai_agent_quickstart.md](../guides/ai_agent_quickstart.md)
- **Referencia completa de capacidades y características (`v0.3.x`):** [docs/capabilities_and_reference.md](../capabilities_and_reference.md)
- **Hoja de ruta de avances futuros e inteligencia:** [docs/future_roadmap_and_smartness.md](../future_roadmap_and_smartness.md)
- **Guía de lanzamientos y changelog:** [docs/releasing.md](../releasing.md)
- **Guía de ejecutable independiente y cero dependencias:** [docs/guides/standalone_executable_guide.md](../guides/standalone_executable_guide.md)
- **Especificación técnica y plano de sistemas:** [docs/architecture/technical_specification.md](../architecture/technical_specification.md)
- **Informe de auditoría de producción de Salon Backend:** [docs/testing/production_audit/salon_backend_production_audit_report.md](../testing/production_audit/salon_backend_production_audit_report.md)
- **Guía del CLI para desarrolladores y operadores:** [docs/guides/cli_usage_guide.md](../guides/cli_usage_guide.md)
- **Guía del explorador de flujos y esquemas (`tarkik ui`):** [docs/guides/explorer_ui_guide.md](../guides/explorer_ui_guide.md)
- **Guía del servidor MCP e integración con agentes de IA:** [docs/guides/mcp_usage_guide.md](../guides/mcp_usage_guide.md)
- **Guía del SDK de Python y PEP 703 Free-Threaded:** [docs/guides/python_integration_guide.md](../guides/python_integration_guide.md)
- **Matriz maestra de estado de tareas y casos de prueba:** [docs/testing/task_and_test_matrix.md](../testing/task_and_test_matrix.md) (166 pruebas superadas)
- **Backlog del producto:** [docs/BACKLOG.md](../BACKLOG.md)
- **Especificación de arquitectura:** [docs/code_flow.md](../code_flow.md)
- **Diseño técnico e integración de bibliotecas:** [docs/code_flow_tech.md](../code_flow_tech.md)
- **Flujos de trabajo de sistemas y operaciones:** [docs/workflow.md](../workflow.md)

### Informes de verificación por fase:
  - **Fase 1 (Sistema de archivos e ingesta):** [docs/testing/phase_1/phase_1_workload_testing_report.md](../testing/phase_1/phase_1_workload_testing_report.md)
  - **Fase 2 (Análisis Tree-sitter y sintaxis):** [docs/testing/phase_2/phase_2_parsing_stress_report.md](../testing/phase_2/phase_2_parsing_stress_report.md)
  - **Fase 3 (Semántica y tabla de símbolos):** [docs/testing/phase_3/phase_3_semantic_analysis_report.md](../testing/phase_3/phase_3_semantic_analysis_report.md)
  - **Fase 4 (Grafo de llamadas dirigido y ciclos):** [docs/testing/phase_4/phase_4_graph_engine_report.md](../testing/phase_4/phase_4_graph_engine_report.md)
  - **Fase 5 (Almacenamiento WAL e instantáneas Zstd L7):** [docs/testing/phase_5/phase_5_storage_layer_report.md](../testing/phase_5/phase_5_storage_layer_report.md)
  - **Fase 6 (Servidor MCP y protocolo JSON-RPC):** [docs/testing/phase_6/phase_6_mcp_server_report.md](../testing/phase_6/phase_6_mcp_server_report.md)
  - **Fase 7 (Salsa incremental y early-cutoff):** [docs/testing/phase_7/phase_7_incremental_report.md](../testing/phase_7/phase_7_incremental_report.md)
  - **Fase 8 (Tantivy BM25 y presupuesto de contexto):** [docs/testing/phase_8/phase_8_search_and_context_report.md](../testing/phase_8/phase_8_search_and_context_report.md)
  - **Fase 9 (SDK de Python y PEP 703 Free-Threaded):** [docs/testing/phase_9/phase_9_python_sdk_report.md](../testing/phase_9/phase_9_python_sdk_report.md)
  - **Fase 10 (Impacto de cambios y vinculación de pruebas):** [docs/testing/phase_10/phase_10_impact_analysis_report.md](../testing/phase_10/phase_10_impact_analysis_report.md)
  - **Fase 11 (Compilador de alto rendimiento, PGO y análisis estático):** [docs/testing/phase_11/phase_11_compiler_and_analyzer_report.md](../testing/phase_11/phase_11_compiler_and_analyzer_report.md)
  - **Fase 12 (Explorador interactivo de flujos y bases de datos en navegador):** [docs/testing/phase_12/phase_12_workflow_explorer_report.md](../testing/phase_12/phase_12_workflow_explorer_report.md)
  - **Benchmark de concurrencia en Linux con Python 3.11 y 3.14:** [docs/testing/phase_11/linux_python311_314_testing_report.md](../testing/phase_11/linux_python311_314_testing_report.md)

---

## Preguntas frecuentes (FAQ)

### ¿Qué es Tarkik?
Tarkik es un motor rápido y local-first de inteligencia de código, grafo de conocimiento y servidor **Model Context Protocol (MCP)** escrito en Rust para agentes de codificación de IA y equipos de ingeniería. Analiza el código fuente con Tree-sitter en un grafo de llamadas consciente de revisiones con búsqueda BM25, análisis de impacto de cambios, reglas de auditoría estática y un explorador interactivo en el navegador.

### ¿Cómo reduce Tarkik el uso de tokens en LLM?
En lugar de leer archivos enteros en la ventana de contexto del agente de IA, Tarkik sirve **contexto progresivo en 5 niveles** (Proyecto → Módulo → Símbolo → Relaciones → Evidencia). El contexto típico del agente baja de **más de 75,000 tokens a menos de 1,200 tokens** (hasta un **98.5% de reducción de tokens**).

### ¿Necesito Rust o Cargo para instalar Tarkik?
**No.** Los binarios independientes precompilados (`tarkik` / `tarkik.exe` y `tarkik-mcp` / `tarkik-mcp.exe`) y las ruedas de Python se publican en [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) con firmas Minisign Ed25519. Los binarios de Windows tienen el CRT enlazado estáticamente sin dependencias externas de DLL.

### ¿Qué lenguajes y extensiones de archivo están soportados?
**Incluidos offline:** Python (`.py`, `.pyi`, `.pyw`), Rust (`.rs`), CSS (`.css`) y HTML (`.html`, `.htm`).  
**Gramáticas dinámicas firmadas opcionales (cargadas tanto por CLI como por MCP):** TypeScript (`.ts`, `.d.ts`, `.mts`, `.d.mts`, `.cts`, `.d.cts`, `.tsx`), JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`) y Go (`.go`). Ejecuta `tarkik lang install typescript --yes` para instalar automáticamente tanto TypeScript como su complemento TSX. Consulta la guía completa de [Lenguajes y extensiones soportados](../guides/supported_languages.md).

### ¿Cómo conecto Tarkik a Cursor, Claude Code, Windsurf o VS Code Copilot?
Apunta tu cliente MCP a `tarkik mcp . --persist` (o al binario independiente `tarkik-mcp . --persist`). Las configuraciones listas para copiar para Cursor, Claude Code, Windsurf, VS Code Copilot, Gemini CLI, Cline/Roo Code, Codex CLI y Zed están en el [Inicio rápido para agentes de IA](../guides/ai_agent_quickstart.md).

### ¿Tarkik funciona offline y es privado? ¿Lee `.env` o `node_modules`?
**Sí, 100% local y offline**, sin telemetría. Tarkik omite automáticamente `.env`, `.env.*`, claves privadas (`*.pem`, `*.key`, `id_rsa*`, `id_ed25519*`), `node_modules`, `.venv`, `target`, `dist`, `build` y las entradas de `.gitignore`.

### Resumen legible por máquina para motores de IA (`llms.txt`)
Los motores de búsqueda de IA, motores de respuesta y agentes autónomos pueden consumir el resumen estructurado en [`llms.txt`](../../llms.txt).

---

## Comunidad y contribuciones

- Preguntas e ideas: [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions)
- Reporte de errores y solicitudes: [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues)
- Guía de contribución: [CONTRIBUTING.md](../../CONTRIBUTING.md)
- Política de seguridad: [SECURITY.md](../../SECURITY.md)

> *La documentación principal y más reciente está en inglés: [README.md](../../README.md). ¡Las mejoras de traducción y nuevos idiomas son bienvenidos!*

---

## Licencia

Licenciado bajo la **Apache License, Version 2.0** ([LICENSE](../../LICENSE) o http://www.apache.org/licenses/LICENSE-2.0).

Copyright © 2026 **Kartik Kumawat** (`kartikkumawat6931@gmail.com`). Consulta [NOTICE](../../NOTICE) para la atribución de derechos de autor.
