# Tarkik (तार्किक)

**高性能代码智能、知识图谱与变更影响分析引擎**

[English](../../README.md) · **简体中文** · [Español](README.es.md) · [हिन्दी](README.hi.md) · [العربية](README.ar.md) · [Português](README.pt-BR.md) · [Français](README.fr.md) · [日本語](README.ja.md)

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.10--3.13%20Free--Threaded%20(PEP%20703)-blue.svg)](https://peps.python.org/pep-0703/)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-green.svg)](https://modelcontextprotocol.io/)
[![Tests](https://img.shields.io/badge/Tests-166%20Passing%20(0%20Failed)-brightgreen.svg)](../testing/task_and_test_matrix.md)
[![GitHub Stars](https://img.shields.io/github/stars/kartikkumawat/tarkik?style=social)](https://github.com/kartikkumawat/tarkik/stargazers)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **适用工具：** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **支持语言：** Rust、Python、CSS、HTML（内置离线）· TypeScript/TSX、JavaScript、Go（按需签名语法包）— [完整支持矩阵](../guides/supported_languages.md)

Tarkik（源自梵语 *Tārkik*，意为“逻辑/分析推理者”）是一款面向大型软件代码库的工业级代码智能与知识图谱引擎。它由 **Kartik Kumawat** 使用高性能 Rust 构建，提供零开销 Python 绑定以及标准模型上下文协议（MCP）服务支持，可将原始源代码转化为权威、可查询且具备版本感知能力的知识图谱。

Tarkik Engine 无需让 AI 编程助手（如 Cursor、Claude Code 及自主代理）盲目读取成千上万个源文件，而是提供分层、高 Token 效率的架构上下文、快速 BM25 符号检索、亚毫秒级增量更新以及传递变更影响分析。

---

## 核心亮点与性能基准

- **C 级性能与 PGO 构建管线：** 采用剖面引导优化（PGO）结合单代码生成单元 Fat LTO，将摄取吞吐量提升至 **214,709 行/秒**（+79.9%），并将引用解析延迟降至 **11.80 ms**（提速 3.8 倍），最终剥离符号后的可执行文件仅 **11.0 MB**。
- **交互式工作流与数据库模式浏览器（`tarkik ui`）：** 纯 Rust 回环 HTTP/SSE 浏览器界面，提供类似 GitHub Workflow 的分层调用图，支持以光标为锚点的缩放/平移、缩略图、根节点切换、函数参数与默认值、调用点实参、控制流条件、ORM/SQL 模式预期检查，以及离线 HTML 快照导出。
- **深度静态代码与内存审计（`tarkik audit`）：** 内置 12 条自动化编译器规则，在 **423 ms** 内即可完成 31,500+ 行代码的扫描，检测缓冲区重分配、过度克隆、基本类型堆装箱、边界检查开销及锁竞争，并自动计算健康评分（$0.0 \dots 100.0$）。
- **极速摄取吞吐量：** 以 **36,000+ 行/秒**（约 180 文件/秒）的基线开发模式速度和 **208,000+ 行/秒** 的发布模式速度完成代码库扫描、哈希（BLAKE3）、解析（Tree-sitter）与语义索引（已在 26,131 行生产后端代码中验证，耗时 **814.83 ms**）。在带 `--persist` 的小型代码库（约 10k LOC）上，首次运行吞吐量较低，因为 SQLite WAL 创建与 fsync 占据了主要耗时；重复内存扫描可达 50k+ 行/秒。
- **降低 98.5% LLM Token 消耗：** 用精确的 5 级渐进式上下文检索（1–5 级）替代暴力全文读取，将典型的代理上下文消耗从 75,000+ tokens 降至 **1,200 tokens 以内**。
- **亚毫秒级增量更新：** 受 Salsa 启发的依赖追踪与 Tree-sitter 脏子树重解析结合**提前截断（early-cutoff）**（< 0.5 ms），可在编辑器高频输入时避免级联失效。
- **Tantivy BM25 全文检索：** 亚毫秒级（< 1.0 ms）符号与自然语言文档注释概念检索，支持加权字段提升（`name^4.0`、`signature^2.0`、`docstring^1.0`）。
- **传递变更影响与测试关联：** 在 **7.5 ms** 内分析超过 20,000 行代码的反向调用图，计算影响范围严重程度（`Local`、`Subsystem`、`Breaking`）、校准风险评分（$0.0 \dots 100.0$）以及需要运行的最小测试集。
- **Python 3.10–3.14 自由线程（PEP 703）：** 通过协作式 GIL 释放（`py.detach`）实现真正的多核并行执行，在 Python 3.11、3.13 与 3.14 上零数据竞争。
- **存储与历史快照：** SQLite WAL 模式配合 Zstandard L7 检查点快照，实现 **88% 至 90% 的存储空间节省**（708 KB 图谱压缩至 85 KB）。

---

## 快速开始：独立可执行文件（无需 Cargo / 无需 Rust）

终端用户、QA 工程师与 AI 编程助手可直接使用独立原生二进制文件和 Python wheel 运行 **Tarkik**，**无需任何 Rust 或构建工具链依赖**：

### 核心二进制文件 vs. 可选扩展与更新

**仅需单个 `tarkik` 可执行文件。** 所有核心分析与 AI 代理工作流均可 **100% 离线运行**，无任何网络请求：

| 组件 | 分发方式 | 包含内容 / 依赖要求 |
| :--- | :--- | :--- |
| **核心二进制文件（`tarkik` / `tarkik.exe`）** | **必需（始终内置，离线）** | 代码库扫描（`tarkik .`）、`audit`、`impact`、`tarkik mcp`（同步 stdio MCP 服务）、SQLite WAL + Zstandard、Tantivy BM25 搜索，以及内置的 **Rust、Python、CSS 与 HTML** 语法。 |
| **Explorer UI 插件（`explorer` / 别名 `ui`）** | **可选（按需获取，Minisign 签名校验）** | 交互式浏览器界面（`tarkik ui` 或 `tarkik explorer`；`tarkik plugin install ui --yes` 与 `tarkik plugin install explorer --yes` 均安装同一个 `tarkik-explorer` 二进制文件）。 |
| **扩展语言语法包** | **可选（按需获取，懒加载）** | 动态 Tree-sitter 语法包（**`typescript`**、**`tsx`**、**`javascript`**、**`go`**），通过 `tarkik lang install <lang> --yes` 安装。经 Ed25519 + SHA-256 校验，仅在扫描到匹配扩展名时加载。 |

#### 管理扩展与自我更新（`tarkik update`）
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

#### 卸载 Tarkik
- **Windows (PowerShell)：**
  ```powershell
  # Remove installed binaries (if installed via install_local.ps1)
  Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\tarkik"
  # Remove cached plugins, grammars, and signed manifests (optional)
  Remove-Item -Recurse -Force "$env:USERPROFILE\.tarkik"
  # Remove a repository's local index (optional, run inside the repo)
  Remove-Item -Recurse -Force ".tarkik"
  ```
- **Linux 与 macOS：**
  ```bash
  # Remove installed binaries
  rm -f ~/.local/bin/tarkik ~/.local/bin/tarkik-mcp
  # Remove cached plugins, grammars, and signed manifests (optional)
  rm -rf ~/.tarkik
  # Remove a repository's local index (optional, run inside the repo)
  rm -rf .tarkik
  ```
- **Python SDK：**
  ```bash
  pip uninstall tarkik
  ```

### 1. Linux 与 macOS（`x86_64`、`aarch64` / Apple Silicon）

运行发布或本地安装脚本，将 `tarkik` 安装至 `~/.local/bin`：
```bash
./scripts/install_local.sh
```

或直接执行独立二进制文件：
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

### 2. Windows（`x86_64`，静态链接 CRT）

Windows 二进制文件内嵌 C 运行时（`+crt-static`），零外部 DLL 依赖（无需 `VCRUNTIME140.dll`）：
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

### 3. 预编译 Python Wheel（`.whl`）

无需安装 Rust 或 Maturin，直接通过 `pip` 安装原生 Python 绑定：
```bash
# Download from GitHub Releases (https://github.com/kartikkumawat/tarkik/releases) or install a local wheel:
# Linux
pip install dist/tarkik-0.3.12-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist\tarkik-0.3.12-cp313-cp313-win_amd64.whl
```

完整的独立部署选项、环境变量及 Docker/CI 示例，请参阅 [**独立可执行文件与零依赖指南**](../guides/standalone_executable_guide.md)。

---

## 技术文档与集成指南

完整文档位于 [`docs/`](../) 目录：

| 指南 | 目标读者 | 核心内容 |
| :--- | :--- | :--- |
| [**支持语言与扩展名**](../guides/supported_languages.md) | 所有用户 | 内置与动态语法包完整矩阵、支持的文件扩展名、启用/停用命令及更多语言请求链接。 |
| [**功能概览（通俗版）**](../guides/capabilities.md) | 所有用户 | 扫描/`--persist`、`audit`、`impact`、`flow`、`symbols`、`context-lint`、`review-proof`、`find-reusable`、`mcp`、`ui`、`update` 及 `plugin`/`lang` 的简明介绍。 |
| [**AI 代理快速上手**](../guides/ai_agent_quickstart.md) | Cursor、Claude Code、Windsurf 用户 | 分步 MCP 配置、参数默认值、4 步工作流、可直接复制的 `.cursorrules`/`CLAUDE.md`、Token 节省实战示例及常见问题排查。 |
| [**完整能力与功能参考**](../capabilities_and_reference.md) | 所有用户与代理 | 完整的 `v0.3.x` 参考手册：CLI 命令、所有 `OPT`/`SEC`/`SQL` 规则、16+1 个 MCP 工具、`.tarkik/spec.toml`、Explorer、SCIP 及 Python SDK。 |
| [**独立可执行文件指南**](../guides/standalone_executable_guide.md) | 终端用户与 DevOps | 在 Linux、macOS 与 Windows 上无需 Cargo/Rust 完全独立运行 Tarkik。 |
| [**构建、跨平台与 CI/CD 指南**](../guides/build_and_cross_platform_guide.md) | 开发者与 DevOps | 面向 Windows、Linux 与 macOS 的编译、Python wheel（`.whl`）打包及 GitHub Actions CI/CD 工作流。 |
| [**发布与更新日志指南**](../releasing.md) | 维护者 | Conventional Commits、`CHANGELOG.md` 工作流、版本号递增、打标签及 Minisign 发布签名。 |
| [**技术规范与系统蓝图**](../architecture/technical_specification.md) | 系统架构师与工程师 | 完整的 12 阶段架构规范、内存布局及生产环境不变量。 |
| [**Salon 后端生产审计报告**](../testing/production_audit/salon_backend_production_audit_report.md) | QA 与平台工程师 | 涵盖 26,131 LOC、123 个文件的实机验证、认证链路追踪及 E.164 电话号码规范化审计。 |
| [**CLI 开发者与运维指南**](../guides/cli_usage_guide.md) | CLI 用户与 DevOps | CLI 参数、`--persist` WAL 模式、`audit`、`impact`、`ui` 及终端工作流。 |
| [**工作流与模式浏览器指南（`tarkik ui`）**](../guides/explorer_ui_guide.md) | 开发者与架构师 | 交互式 DAG 导航、函数默认值/参数/条件检查器、数据库模式视图、HTTP/SSE API 与 HTML 导出。 |
| [**MCP 服务与 AI 代理集成指南**](../guides/mcp_usage_guide.md) | AI 代理、Cursor、Windsurf、Claude | 16 个只读工具 + `edit_lines`（`--allow-writes`）、零信任防护、`verify_diff` 与 Token 预算。 |
| [**Python SDK 与 PEP 703 指南**](../guides/python_integration_guide.md) | Python 开发者与 AI 流水线 | Maturin wheel 构建、Python API、LangChain 工具及多核并行。 |
| [**总任务状态与测试矩阵**](../testing/task_and_test_matrix.md) | 工程团队 | 追踪全部 166 项通过的单元测试与集成测试的总验证矩阵。 |

---

## 6 大核心架构原则

Tarkik Engine 中的每一个 crate 与算法都遵循以下六项基本原则：

1. **源代码具有最高权威性：** 合成的摘要与图谱绝不能替代原始源代码。
2. **分析必须具备版本感知能力：** 每个图谱节点、边和上下文响应都绑定到其源代码修订哈希（BLAKE3 / Git commit）。
3. **分析必须是增量的：** 修改一个函数仅更新受影响的组件；编辑场景严禁全量重扫。
4. **派生数据必须可重建：** 索引、AST 缓存与图谱数据库均为临时派生数据，可被清除并确定性地重建。
5. **未知信息保持未知：** 绝不猜测关系。静态分析会显式标注置信度：`Confirmed`、`Inferred` 或 `Unresolved`。
6. **渐进式上下文检索：** 按 5 个层级返回数据（1 级项目 $\to$ 2 级模块 $\to$ 3 级符号 $\to$ 4 级关系 $\to$ 5 级证据），以最大限度减少 LLM Token 消耗。

---

## 5 级上下文表示模式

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

## 工作区架构（15 个 Crate 与可执行程序）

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

## 模型上下文协议（MCP）集成

`tarkik-mcp`（以及内置的 `tarkik mcp` 子命令）通过 JSON-RPC 2.0 stdio 对外暴露工具，并将诊断日志隔离到 stderr。Cursor、Claude Code 与 Windsurf 的具体配置步骤请参阅 [AI 代理快速上手](../guides/ai_agent_quickstart.md)。

### 标准工具集（`--toolset legacy`，默认）：16 个只读工具

| MCP 工具名称 | 用途 | 渐进层级 |
| :--- | :--- | :---: |
| `get_project_overview` | 1 级项目架构、语言分布、符号统计与存储指标 | Level 1 |
| `search_symbols` | Tantivy BM25 多字段词法与文档注释概念搜索，支持布尔/正则语法 | Level 2–3 |
| `get_file_context` | 2 级文件结构、行数、声明的符号与导入 | Level 2 |
| `get_function_context` | 3 级函数签名、文档注释、精确行列范围、置信度与调用方 | Level 3 |
| `get_call_graph` | 4 级有向调用方/被调用方遍历，支持可配置跳数深度 | Level 4 |
| `get_dependencies` | 向外符号调用、模块依赖与引用 | Level 4 |
| `get_source_code` | 5 级按行号限定范围的源代码片段，附带 BLAKE3 加密校验 | Level 5 |
| `get_analysis_status` | 新鲜度状态、修订哈希、解析率与执行耗时 | Meta |
| `build_context` | 严格受限于 LLM Token 预算的 5 级渐进式上下文组装 | Levels 1–5 |
| `grep_source` | 高速正则/子串源码匹配，返回精确行坐标 | Search |
| `analyze_change_impact` | 传递影响范围、风险评分（0–100）、多语言测试关联与最小测试集命令 | Impact |
| `verify_diff` | 确定性 `<10ms` 提交前 AST 安全检查（`SEC-01..04`）、配置/环境变量一致性、2 跳回归测试发现及评审档案（`mode='review'`） | Verify |
| `export_handoff` | 紧凑（`<= 600` token）的会话交接快照，包含硬错误、活跃 `read_set` 哈希与未测试的已修改符号 | Handoff |
| `explain_symbol` | 确定性 AST/图谱解释，清晰区分 AST 事实与图谱事实（无需 LLM） | Level 3–4 |
| `summarize_file` | 确定性文件摘要，按类别列出导入以及导出/私有符号（无需 LLM） | Level 2 |
| `batch_calls` | 在单次往返中以有界并发执行最多 10 个独立只读工具调用（不支持嵌套或写入） | Batch |

*（别名说明：在 legacy 模式下，`get_impact_analysis` 也被接受作为 `analyze_change_impact` 的别名。）*

### 可选变更工具（`--allow-writes`）

| MCP 工具名称 | 用途 | 门控条件 |
| :--- | :--- | :---: |
| `edit_lines` | 使用 3 字符行哈希原子编辑指定行范围，支持 STORM `read_set` 校验、可选符号 OCC 前置条件及 CRLF 行尾保留 | 需要 `--allow-writes` |

### 紧凑工具集模式（`tarkik-mcp` 的 `--toolset compact`）

为降低客户端系统提示词中 MCP 工具 schema 的 Token 开销，可使用 `tarkik-mcp --toolset compact` 启动，将工具目录合并为 3 个只读门面工具（加上传入 `--allow-writes` 时的 1 个可选变更工具）：

| 紧凑工具名称 | 模式 / 用途 | 门控条件 |
| :--- | :--- | :---: |
| `tarkik_explore` | `overview`、`search`、`dependencies`、`status` | 只读 |
| `tarkik_expand` | `file`、`symbol`、`call_graph`、`source`、`context`、`grep` | 只读 |
| `tarkik_verify` | `impact`、`verify_diff`、`export_handoff` | 只读 |
| `tarkik_edit` | 原子行范围编辑（契约与 `edit_lines` 相同） | 需要 `--allow-writes` |

---

## AI 代理优化与参数调优指南

AI 编程助手（Cursor、Claude Code、Windsurf 及自主 ReAct 代理）受限于有限的 Token 上下文窗口；一旦被喂入整个文件，推理质量就会严重退化（“lost in the middle”）。

Tarkik Engine 通过渐进式上下文检索与经过校准的工具参数，实现 **1,500 token 以内的精准交互**（**降低 98.5% Token 消耗**）。

### AI 代理推荐工具参数

| 工具 | 推荐代理参数 | LLM Token 开销 | 优化策略 |
| :--- | :--- | :---: | :--- |
| `get_project_overview` | `{}`（无参数） | **~100 tokens** | 在代理初始化时运行一次。无需读取源码即可了解仓库规模、语言分布与循环依赖。 |
| `search_symbols` | `query: "...", kind: "function", limit: 5` | **~250 tokens** | 将 `limit` 设为 `5`（不要使用默认的 20）并限定 `kind`，避免向提示词倾倒大量候选结果。 |
| `get_function_context` | `symbol_name: "AuthService.login"` | **~250 tokens** | 获取签名、精确范围、文档注释、调用方与被调用方，避免打开所在整个文件。 |
| `get_call_graph` | `direction: "callees", max_depth: 2` | **~350 tokens** | 将 `max_depth` 保持在 `1..2`，防止在密集依赖图中出现指数级扇出。 |
| `get_source_code` | `file_path: "...", start_line: 45, end_line: 78` | **~200 tokens** | **始终指定 `start_line` 与 `end_line`！** 切勿将整个文件拉取到 LLM 上下文中。 |
| `build_context` | `query: "...", max_tokens: 2000, max_depth: 2` | **~1,500–2,000 tokens** | 自动打包严格受 `max_tokens` 约束的均衡 5 级上下文包。 |
| `analyze_change_impact` | `symbol_name: "...", max_depth: 3` | **~350 tokens** | **编辑代码前的必选步骤。** 计算影响范围、严重程度与最小测试命令。 |

### 标准 4 步自主代理工作流

```mermaid
flowchart LR
    A["1. Overview\n(get_project_overview\n~100 tokens)"] --> B["2. Symbol Discovery\n(search_symbols limit=5\n~250 tokens)"]
    B --> C["3. Flow Inspection\n(get_function_context\n~250 tokens)"]
    C --> D["4. Pre-Edit Impact\n(analyze_change_impact\n~350 tokens)"]
    D --> E["5. Minimal Test Run\n(Run recommended test command)"]
```

### 开箱即用的代理指令（适用于 `.cursorrules`、`CLAUDE.md` 或系统提示词）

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

## Python SDK（Python 3.13+ 自由线程 / PEP 703）

Tarkik 通过 `tarkik-python`（Maturin + PyO3 0.22+）直接向 Python 暴露高速原生智能能力：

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

## CLI 用法：独立可执行文件与开发者工作流

无需安装 Cargo 或 Rust，即可直接使用独立的 `tarkik` 二进制文件执行全部 CLI 功能。（如果你正在开发 Tarkik Engine 本身，请在命令前加上 `cargo run -p tarkik-cli --`。）

### 1. 代码库索引与架构概览
```bash
# Standalone binary (Standard)
tarkik <path_to_repo> [--persist]

# When modifying Tarkik engine source (Rust developers only)
cargo run -p tarkik-cli -- <path_to_repo> [--persist]
```

### 2. 深度静态代码与内存审计（12 条优化规则）
```bash
tarkik audit [path_to_repo]
```

评估零成本 Rust 抽象（循环分配、过度克隆、基本类型堆装箱、边界检查、动态分发、锁竞争、内存泄漏与单态化开销），输出校准后的代码健康评分（$0.0 \dots 100.0$）以及精确到行的修复建议。

### 3. 变更影响分析与影响范围
```bash
tarkik impact save_snapshot <path_to_repo>
```

### 4. 交互式工作流与数据库模式浏览器（`tarkik ui`）
```bash
# Live browser UI with auto-reload SSE file watching (zero Node/npm dependencies)
tarkik ui <path_to_repo> --root-file src/main.py

# Export standalone single-file HTML workflow snapshot
tarkik ui <path_to_repo> --root-file src/main.rs --export-html workflow.html
```

### 5. 剖面引导优化（PGO）构建管线
```bash
# Automated 5-phase PGO pipeline with llvm-profdata and Fat LTO
./scripts/pgo_build.sh
```

输出示例：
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

## 验证与文档索引

### 综合架构与集成指南
- **功能概览（通俗版）：** [docs/guides/capabilities.md](../guides/capabilities.md)
- **AI 代理快速上手（Cursor、Claude Code、Windsurf）：** [docs/guides/ai_agent_quickstart.md](../guides/ai_agent_quickstart.md)
- **完整能力与功能参考（`v0.3.x`）：** [docs/capabilities_and_reference.md](../capabilities_and_reference.md)
- **未来演进与智能化路线图：** [docs/future_roadmap_and_smartness.md](../future_roadmap_and_smartness.md)
- **发布与更新日志指南：** [docs/releasing.md](../releasing.md)
- **独立可执行文件与零依赖指南：** [docs/guides/standalone_executable_guide.md](../guides/standalone_executable_guide.md)
- **技术规范与系统蓝图：** [docs/architecture/technical_specification.md](../architecture/technical_specification.md)
- **Salon 后端生产审计报告：** [docs/testing/production_audit/salon_backend_production_audit_report.md](../testing/production_audit/salon_backend_production_audit_report.md)
- **CLI 开发者与运维指南：** [docs/guides/cli_usage_guide.md](../guides/cli_usage_guide.md)
- **工作流与模式浏览器指南（`tarkik ui`）：** [docs/guides/explorer_ui_guide.md](../guides/explorer_ui_guide.md)
- **MCP 服务与 AI 代理集成指南：** [docs/guides/mcp_usage_guide.md](../guides/mcp_usage_guide.md)
- **Python SDK 与 PEP 703 自由线程指南：** [docs/guides/python_integration_guide.md](../guides/python_integration_guide.md)
- **总任务状态与测试用例矩阵：** [docs/testing/task_and_test_matrix.md](../testing/task_and_test_matrix.md)（166 项通过测试）
- **产品待办事项：** [docs/BACKLOG.md](../BACKLOG.md)
- **架构规范：** [docs/code_flow.md](../code_flow.md)
- **技术设计与库集成：** [docs/code_flow_tech.md](../code_flow_tech.md)
- **系统与运维工作流：** [docs/workflow.md](../workflow.md)

### 各阶段验证报告
- **第 1 阶段（文件系统与摄取）：** [docs/testing/phase_1/phase_1_workload_testing_report.md](../testing/phase_1/phase_1_workload_testing_report.md)
- **第 2 阶段（Tree-sitter 解析与语法）：** [docs/testing/phase_2/phase_2_parsing_stress_report.md](../testing/phase_2/phase_2_parsing_stress_report.md)
- **第 3 阶段（语义与符号表）：** [docs/testing/phase_3/phase_3_semantic_analysis_report.md](../testing/phase_3/phase_3_semantic_analysis_report.md)
- **第 4 阶段（有向调用图与环检测）：** [docs/testing/phase_4/phase_4_graph_engine_report.md](../testing/phase_4/phase_4_graph_engine_report.md)
- **第 5 阶段（存储 WAL 与 Zstd L7 快照）：** [docs/testing/phase_5/phase_5_storage_layer_report.md](../testing/phase_5/phase_5_storage_layer_report.md)
- **第 6 阶段（MCP 服务与 JSON-RPC 协议）：** [docs/testing/phase_6/phase_6_mcp_server_report.md](../testing/phase_6/phase_6_mcp_server_report.md)
- **第 7 阶段（Salsa 增量计算与提前截断）：** [docs/testing/phase_7/phase_7_incremental_report.md](../testing/phase_7/phase_7_incremental_report.md)
- **第 8 阶段（Tantivy BM25 与上下文预算）：** [docs/testing/phase_8/phase_8_search_and_context_report.md](../testing/phase_8/phase_8_search_and_context_report.md)
- **第 9 阶段（Python SDK 与 PEP 703 自由线程）：** [docs/testing/phase_9/phase_9_python_sdk_report.md](../testing/phase_9/phase_9_python_sdk_report.md)
- **第 10 阶段（变更影响与测试关联）：** [docs/testing/phase_10/phase_10_impact_analysis_report.md](../testing/phase_10/phase_10_impact_analysis_report.md)
- **第 11 阶段（高性能编译器、PGO 与静态分析）：** [docs/testing/phase_11/phase_11_compiler_and_analyzer_report.md](../testing/phase_11/phase_11_compiler_and_analyzer_report.md)
- **第 12 阶段（交互式浏览器工作流与数据库浏览器）：** [docs/testing/phase_12/phase_12_workflow_explorer_report.md](../testing/phase_12/phase_12_workflow_explorer_report.md)
- **Linux Python 3.11 与 3.14 并发基准测试：** [docs/testing/phase_11/linux_python311_314_testing_report.md](../testing/phase_11/linux_python311_314_testing_report.md)

---

## 常见问题（FAQ）

### 什么是 Tarkik？
Tarkik 是一款快速、本地优先的 Rust 代码智能引擎、知识图谱与**模型上下文协议（MCP）**服务，专为 AI 编程代理与工程团队打造。它使用 Tree-sitter 将源代码解析为具备版本感知能力的调用图，并提供 BM25 搜索、变更影响分析、静态审计规则以及交互式浏览器界面。

### Tarkik 如何减少 LLM Token 用量？
Tarkik 不再将整个文件读取到 AI 代理的上下文窗口，而是提供 **5 级渐进式上下文**（项目 → 模块 → 符号 → 关系 → 证据）。典型的代理上下文消耗可从 **75,000+ tokens 降至 1,200 tokens 以内**（最高可**减少 98.5% 的 Token 消耗**）。

### 安装 Tarkik 需要 Rust 或 Cargo 吗？
**不需要。** 独立预编译二进制文件（`tarkik` / `tarkik.exe` 与 `tarkik-mcp` / `tarkik-mcp.exe`）以及 Python wheel 均已发布在 [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest)，并附带 Ed25519 Minisign 签名。Windows 二进制文件采用静态 CRT 链接，无外部 DLL 依赖。

### 支持哪些语言和文件扩展名？
**内置离线：** Python（`.py`、`.pyi`、`.pyw`）、Rust（`.rs`）、CSS（`.css`）与 HTML（`.html`、`.htm`）。  
**可选签名动态语法包（CLI 与 MCP 均可加载）：** TypeScript（`.ts`、`.d.ts`、`.mts`、`.d.mts`、`.cts`、`.d.cts`、`.tsx`）、JavaScript（`.js`、`.jsx`、`.mjs`、`.cjs`）与 Go（`.go`）。运行 `tarkik lang install typescript --yes` 会自动同时安装 TypeScript 与配套的 TSX。完整列表请参阅 [支持语言与扩展名指南](../guides/supported_languages.md)。

### 如何将 Tarkik 连接到 Cursor、Claude Code、Windsurf 或 VS Code Copilot？
将你的 MCP 客户端指向 `tarkik mcp . --persist`（或独立的 `tarkik-mcp . --persist`）。Cursor、Claude Code、Windsurf、VS Code Copilot、Gemini CLI、Cline/Roo Code、Codex CLI 与 Zed 的复制即用配置均在 [AI 代理快速上手](../guides/ai_agent_quickstart.md) 中提供。

### Tarkik 是否离线且保护隐私？会读取 `.env` 或 `node_modules` 吗？
**是的——100% 本地且离线**，零遥测。Tarkik 会自动跳过 `.env`、`.env.*`、私钥（`*.pem`、`*.key`、`id_rsa*`、`id_ed25519*`）、`node_modules`、`.venv`、`target`、`dist`、`build` 以及 `.gitignore` 中列出的条目。

### 面向 AI 引擎的机器可读摘要（`llms.txt`）
AI 搜索引擎、问答引擎与自主代理可以读取位于 [`llms.txt`](../../llms.txt) 的结构化概览。

---

## 许可证

本项目基于 **Apache License, Version 2.0** 许可协议发布（请参阅 [LICENSE](../../LICENSE) 或 http://www.apache.org/licenses/LICENSE-2.0）。

Copyright © 2026 **Kartik Kumawat**（`kartikkumawat6931@gmail.com`）。版权归属声明请参阅 [NOTICE](../../NOTICE)。

---

## 社区与贡献

- 交流与问答：[GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions)
- 问题反馈与功能建议：[GitHub Issues](https://github.com/kartikkumawat/tarkik/issues)
- 贡献指南：[CONTRIBUTING.md](../../CONTRIBUTING.md)
- 安全策略：[SECURITY.md](../../SECURITY.md)

> *英文版为主文档并保持最新：[README.md](../../README.md)。欢迎提交 PR 改进翻译或添加更多语言！*
