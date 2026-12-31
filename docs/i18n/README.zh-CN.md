# Tarkik (तार्किक)

**高性能代码智能、知识图谱与变更影响分析引擎**

[English](../../README.md) · [हिन्दी](README.hi.md) · [Español](README.es.md) · **简体中文** · [日本語](README.ja.md)

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **适用工具：** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **支持语言：** Rust、Python、CSS、HTML（内置离线）· TypeScript/TSX、JavaScript、Go（按需签名语法包）— [完整支持矩阵](../guides/supported_languages.md)

**Tarkik** 是使用 Rust 构建的高性能代码智能与知识图谱引擎。它让 AI 编程助手无需盲目读取成千上万个源文件，而是通过分层、节省 Token 的渐进式上下文、快速符号检索、CFG/DFG 流分析、死代码分析与传递变更影响分析高效理解大型代码库。

支持 **100% 离线运行**，无需 Node.js 或 Rust 构建环境；所有发布产物均附带 Minisign (Ed25519) 签名。

---

## 核心特性

- **原生 Rust 引擎：** 单个独立可执行文件即可完成高速扫描与静态分析。
- **降低 98.5% LLM Token 消耗：** 5 级渐进式上下文检索（项目 → 模块 → 符号 → 关系 → 证据）。
- **变更影响与 `review-proof`：** 反向调用图、影响范围、风险评分与相关测试定位。
- **死代码与克隆检测：** 作用域限定豁免机制（含 `why` 证据与未解析引用计数）及多语言结构克隆检测。
- **JS/TS/Next.js 原生解析：** 支持 `tsconfig.json` / `jsconfig.json` `paths` 别名、`package.json` `#imports` 与条件 `exports`，以及 Next.js 路由/页面入口识别。
- **MCP 服务与 Python 绑定：** 开箱即用对接 AI 编程代理与 Python 3.10–3.13（PEP 703）。
- **交互式浏览器界面（`tarkik ui`）：** 在本地浏览器中查看调用图、函数详情与数据库模式。

---

## 快速开始

1. 前往 [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) 下载对应平台（Windows / Linux / macOS）的 `tarkik` 二进制文件。
2. 扫描与审计代码库：

```bash
tarkik .
tarkik audit .
tarkik symbols . --limit 50
tarkik impact src/main.rs .
```

3. 安装可选语言语法包（TypeScript、TSX、JavaScript、Go）：

```bash
tarkik lang install typescript --yes
tarkik lang install javascript --yes
tarkik lang install go --yes
tarkik lang list
```

---

## 社区与贡献

- 交流与问答：[GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions)
- 问题反馈与功能建议：[GitHub Issues](https://github.com/kartikkumawat/tarkik/issues)
- 贡献指南：[CONTRIBUTING.md](../../CONTRIBUTING.md)
- 安全策略：[SECURITY.md](../../SECURITY.md)

> *英文版为主文档并保持最新：[README.md](../../README.md)。欢迎提交 PR 改进翻译或添加更多语言！*
