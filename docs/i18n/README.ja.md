# Tarkik (तार्किक)

**高性能コードインテリジェンス・ナレッジグラフ・変更影響分析エンジン**

[English](../../README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [हिन्दी](README.hi.md) · [العربية](README.ar.md) · [Português](README.pt-BR.md) · [Français](README.fr.md) · **日本語**

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.10--3.13%20Free--Threaded%20(PEP%20703)-blue.svg)](https://peps.python.org/pep-0703/)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-green.svg)](https://modelcontextprotocol.io/)
[![Tests](https://img.shields.io/badge/Tests-166%20Passing%20(0%20Failed)-brightgreen.svg)](../testing/task_and_test_matrix.md)
[![GitHub Stars](https://img.shields.io/github/stars/kartikkumawat/tarkik?style=social)](https://github.com/kartikkumawat/tarkik/stargazers)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **対応ツール:** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **対応言語:** Rust, Python, CSS, HTML（同梱・オフライン）· TypeScript/TSX, JavaScript, Go（オンデマンド署名付きグラマー）— [詳細一覧](../guides/supported_languages.md)

Tarkik（サンスクリット語の *Tārkik* に由来し、「論理的・分析的推論者」を意味する）は、大規模ソフトウェアリポジトリ向けに設計された産業グレードのコードインテリジェンスおよびナレッジグラフエンジンです。**Kartik Kumawat** によって高性能 Rust で構築され、ゼロオーバーヘッドの Python バインディングと標準の Model Context Protocol (MCP) サーバーサポートを備えており、生のソースコードを信頼性の高い、クエリ可能でリビジョン認識型のナレッジグラフへと変換します。

Cursor、Claude Code、自律型エージェントなどの AI コーディングアシスタントに数千ものソースファイルを闇雲に読み込ませる代わりに、Tarkik Engine は階層化されトークン効率の高いアーキテクチャコンテキスト、高速な BM25 シンボル検索、サブミリ秒のインクリメンタル更新、および推移的な変更影響分析を提供します。

---

## 主な特徴とパフォーマンス

- **C 言語レベルの性能と PGO パイプライン:** プロファイル誘導最適化 (PGO) と単一コード生成単位の Fat LTO を組み合わせることで、取り込みスループットを **214,709 行/秒**（+79.9%）に向上させ、参照解決レイテンシを **11.80 ms**（3.8 倍高速化）に短縮しています。これらすべてをストリップ済みの **11.0 MB** の実行ファイルに収めています。
- **対話型ワークフロー＆スキーマエクスプローラー (`tarkik ui`):** 純 Rust 製のループバック HTTP/SSE ブラウザ UI です。カーソル基準のズーム・パン、ミニマップ、ルート切り替えを備えた GitHub Workflow 風のレイヤー型コールグラフに加え、関数パラメータとデフォルト値、呼び出し箇所の実引数、制御フロー条件、ORM/SQL スキーマ定義の確認、およびオフライン HTML スナップショットのエクスポートに対応しています。
- **詳細な静的コード＆メモリ監査 (`tarkik audit`):** 12 の自動コンパイラルールにより、バッファ再割り当て、過剰なクローン、プリミティブのヒープボックス化、境界チェックのオーバーヘッド、ロック競合を 31,500 行以上のコードに対して **423 ms** で検出し、健全性スコア ($0.0 \dots 100.0$) を自動算出します。
- **圧倒的な取り込みスループット:** リポジトリのスキャン、ハッシュ計算 (BLAKE3)、構文解析 (Tree-sitter)、意味インデックス構築を、ベースラインの dev モードで **36,000 行/秒以上**（約 180 ファイル/秒）、release モードで **208,000 行/秒以上**（26,131 行の本番バックエンドで **814.83 ms** を実測）で実行します。小規模リポジトリ（約 10k LOC）で `--persist` を使用した場合、初回実行は SQLite WAL の作成と fsync が支配的になるためスループットは下がりますが、2 回目以降のインメモリスキャンは 50k 行/秒以上で動作します。
- **LLM トークンを 98.5% 削減:** 総当たり的なファイル全体の読み込みを、精密な 5 段階プログレッシブコンテキスト取得（レベル 1〜5）に置き換えることで、一般的なエージェントのコンテキスト消費量を 75,000 トークン以上から **1,200 トークン未満**に削減します。
- **サブミリ秒のインクリメンタル更新:** Salsa に着想を得た依存関係追跡と **early-cutoff**（< 0.5 ms）を備えた Tree-sitter のダーティサブツリー再パースにより、エディタでの入力中に連鎖的な無効化が発生するのを防ぎます。
- **Tantivy BM25 全文検索:** 重み付きフィールドブースト（`name^4.0`、`signature^2.0`、`docstring^1.0`）を備えた、サブミリ秒（< 1.0 ms）のシンボル検索および自然言語 docstring 概念検索を提供します。
- **推移的な変更影響分析とテスト連携:** 20,000 行以上のコードベースで逆コールグラフを **7.5 ms** で解析し、影響深刻度（`Local`、`Subsystem`、`Breaking`）、較正済みリスクスコア ($0.0 \dots 100.0$)、および実行すべき最小限のテストセットを算出します。
- **Python 3.10–3.14 Free-Threaded (PEP 703):** 協調的な GIL 解放（`py.detach`）により、Python 3.11、3.13、3.14 においてデータ競合のない真のマルチコア並列実行を実現します。
- **ストレージと履歴管理:** SQLite WAL モードと Zstandard L7 チェックポイントスナップショットにより、**88%〜90% のストレージ削減**（708 KB のグラフを 85 KB に圧縮）を達成します。

---

## クイックスタート: スタンドアロン実行ファイル（Cargo / Rust 不要）

エンドユーザー、QA エンジニア、AI コーディングアシスタントは、**Rust やビルドツールチェーンへの依存関係なし**に、スタンドアロンのネイティブバイナリや Python ホイールから直接 **Tarkik** を実行できます。

### コアバイナリとオプションのアドオン・更新

**必須なのは単一の `tarkik` 実行ファイルだけです。** すべてのコア解析および AI エージェントワークフローは、ネットワーク通信ゼロの **100% オフライン**で動作します。

| コンポーネント | 配布形態 | 含まれる機能 / 要件 |
| :--- | :--- | :--- |
| **コアバイナリ (`tarkik` / `tarkik.exe`)** | **必須（常時同梱・オフライン）** | リポジトリスキャン (`tarkik .`)、`audit`、`impact`、`tarkik mcp`（同期 stdio MCP サーバー）、SQLite WAL + Zstandard、Tantivy BM25 検索、および同梱の **Rust, Python, CSS, HTML** グラマー。 |
| **Explorer UI プラグイン (`explorer` / エイリアス `ui`)** | **オプション（オンデマンド・Minisign 署名検証済み）** | 対話型ブラウザ UI（`tarkik ui` または `tarkik explorer`。`tarkik plugin install ui --yes` と `tarkik plugin install explorer --yes` はどちらも同じ `tarkik-explorer` バイナリをインストールします）。 |
| **追加言語グラマー** | **オプション（オンデマンド・遅延ロード）** | `tarkik lang install <lang> --yes` で導入する動的 Tree-sitter グラマー（**`typescript`**、**`tsx`**、**`javascript`**、**`go`**）。Ed25519 + SHA-256 で検証され、該当拡張子のファイルがスキャンされるまでロードされません。 |

#### アドオンの管理とセルフアップデート (`tarkik update`)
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

#### Tarkik のアンインストール
- **Windows (PowerShell):**
  ```powershell
  # Remove installed binaries (if installed via install_local.ps1)
  Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\tarkik"
  # Remove cached plugins, grammars, and signed manifests (optional)
  Remove-Item -Recurse -Force "$env:USERPROFILE\.tarkik"
  # Remove a repository's local index (optional, run inside the repo)
  Remove-Item -Recurse -Force ".tarkik"
  ```
- **Linux & macOS:**
  ```bash
  # Remove installed binaries
  rm -f ~/.local/bin/tarkik ~/.local/bin/tarkik-mcp
  # Remove cached plugins, grammars, and signed manifests (optional)
  rm -rf ~/.tarkik
  # Remove a repository's local index (optional, run inside the repo)
  rm -rf .tarkik
  ```
- **Python SDK:**
  ```bash
  pip uninstall tarkik
  ```

### 1. Linux & macOS (`x86_64`, `aarch64` / Apple Silicon)

リリース版またはローカルのインストーラーを実行して、`tarkik` を `~/.local/bin` に配置します:
```bash
./scripts/install_local.sh
```

または、スタンドアロンバイナリを直接実行します:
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

### 2. Windows (`x86_64`, 静的リンク CRT)

Windows バイナリには C ランタイムが静的リンク（`+crt-static`）されているため、外部 DLL への依存はありません（`VCRUNTIME140.dll` 不要）:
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

### 3. ビルド済み Python ホイール (`.whl`)

Rust や Maturin なしで、`pip` からネイティブ Python バインディングを直接インストールできます:
```bash
# Download from GitHub Releases (https://github.com/kartikkumawat/tarkik/releases) or install a local wheel:
# Linux
pip install dist/tarkik-0.3.12-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist\tarkik-0.3.12-cp313-cp313-win_amd64.whl
```

スタンドアロンデプロイの全オプション、環境変数、および Docker/CI の例については、[**Standalone Executable & Zero-Dependency Guide**](../guides/standalone_executable_guide.md) を参照してください。

---

## 技術ドキュメントと統合ガイド

詳細なドキュメントは [`docs/`](../) に用意されています:

| ガイド | 対象読者 | 主な内容 |
| :--- | :--- | :--- |
| [**Supported Languages & Extensions**](../guides/supported_languages.md) | 全ユーザー | 同梱および動的グラマーの完全一覧、対応ファイル拡張子、有効化・無効化コマンド、新規言語のリクエスト先。 |
| [**Capabilities Overview (Plain-Language)**](../guides/capabilities.md) | 全ユーザー | スキャン/`--persist`、`audit`、`impact`、`flow`、`symbols`、`context-lint`、`review-proof`、`find-reusable`、`mcp`、`ui`、`update`、`plugin`/`lang` のわかりやすい解説。 |
| [**AI Agent Quickstart**](../guides/ai_agent_quickstart.md) | Cursor, Claude Code, Windsurf ユーザー | MCP の手順別セットアップ、推奨パラメータ、4 ステップワークフロー、コピペ用 `.cursorrules`/`CLAUDE.md`、トークン削減の実例、トラブルシューティング FAQ。 |
| [**Complete Capabilities & Feature Reference**](../capabilities_and_reference.md) | 全ユーザー・エージェント | `v0.3.x` 完全リファレンス: CLI コマンド、全 `OPT`/`SEC`/`SQL` ルール、16+1 の MCP ツール、`.tarkik/spec.toml`、Explorer、SCIP、Python SDK。 |
| [**Standalone Executable Guide**](../guides/standalone_executable_guide.md) | エンドユーザー・DevOps | Cargo/Rust なしで Linux、macOS、Windows 上にて Tarkik を完全スタンドアロン実行する方法。 |
| [**Build, Cross-Platform & CI/CD Guide**](../guides/build_and_cross_platform_guide.md) | 開発者・DevOps | Windows、Linux、macOS 向けコンパイル、Python ホイール (`.whl`) 作成、GitHub Actions CI/CD ワークフロー。 |
| [**Releasing & Changelog Guide**](../releasing.md) | メンテナー | Conventional Commits、`CHANGELOG.md` 運用、バージョン更新、タグ付け、Minisign リリース署名。 |
| [**Technical Specification & Blueprint**](../architecture/technical_specification.md) | システムアーキテクト・エンジニア | 全 12 フェーズのアーキテクチャ仕様、メモリレイアウト、本番不変条件。 |
| [**Salon Backend Production Audit Report**](../testing/production_audit/salon_backend_production_audit_report.md) | QA・プラットフォームエンジニア | 26,131 LOC・123 ファイルでの実地検証、認証フロートレース、E.164 電話番号正規化監査。 |
| [**CLI Developer & Operator Guide**](../guides/cli_usage_guide.md) | CLI ユーザー・DevOps | CLI 引数、`--persist` WAL モード、`audit`、`impact`、`ui`、ターミナルワークフロー。 |
| [**Workflow & Schema Explorer Guide (`tarkik ui`)**](../guides/explorer_ui_guide.md) | 開発者・アーキテクト | 対話型 DAG ナビゲーション、関数デフォルト値・引数・条件インスペクタ、DB スキーマビュー、HTTP/SSE API、HTML エクスポート。 |
| [**MCP Server & AI Agent Integration Guide**](../guides/mcp_usage_guide.md) | AI エージェント, Cursor, Windsurf, Claude | 16 の読み取り専用ツール + `edit_lines` (`--allow-writes`)、ゼロトラスト防御、`verify_diff`、トークン予算。 |
| [**Python SDK & PEP 703 Guide**](../guides/python_integration_guide.md) | Python 開発者・AI パイプライン | Maturin ホイールビルド、Python API、LangChain ツール、マルチコア並列処理。 |
| [**Master Task Status & Test Matrix**](../testing/task_and_test_matrix.md) | エンジニアリングチーム | 166 件のユニット・統合テスト（すべて成功）を追跡するマスター検証マトリクス。 |

---

## 6 つのコアアーキテクチャ原則

Tarkik Engine のすべてのクレートとアルゴリズムは、以下の 6 つの基本原則に従っています。

1. **ソースコードが唯一の正:** 合成された要約やグラフが元のソースコードを置き換えることはありません。
2. **解析はリビジョン認識型であること:** すべてのグラフノード、エッジ、コンテキスト応答はソースコードのリビジョンハッシュ（BLAKE3 / Git コミット）に紐付けられます。
3. **解析はインクリメンタルであること:** 1 つの関数を変更した場合に影響を受けるコンポーネントのみを更新します。編集時のフル再スキャンは厳禁です。
4. **派生データは再構築可能であること:** インデックス、AST キャッシュ、グラフデータベースは一時的なものであり、削除して決定論的に再構築できます。
5. **不明な情報は不明のままにすること:** 関係性を推測しません。静的解析は信頼度を `Confirmed`、`Inferred`、`Unresolved` のいずれかで明示的にタグ付けします。
6. **プログレッシブコンテキスト取得:** LLM のトークン消費量を最小化するため、5 段階の階層（レベル 1 プロジェクト $\to$ レベル 2 モジュール $\to$ レベル 3 シンボル $\to$ レベル 4 関連 $\to$ レベル 5 根拠）でデータを返します。

---

## 5 段階コンテキスト表現スキーマ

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

## ワークスペース構成（15 クレート＆実行ファイル）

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

## Model Context Protocol (MCP) 統合

`tarkik-mcp`（および組み込みの `tarkik mcp` サブコマンド）は、stderr 診断分離を備えた JSON-RPC 2.0 stdio 上でツールを公開します。Cursor、Claude Code、Windsurf でのセットアップは [AI Agent Quickstart](../guides/ai_agent_quickstart.md) を参照してください。

### 標準ツールセット（`--toolset legacy`、デフォルト）: 16 の読み取り専用ツール

| MCP ツール名 | 用途 | 階層レベル |
| :--- | :--- | :---: |
| `get_project_overview` | レベル 1 のプロジェクト構成、言語、シンボル、ストレージ指標を取得 | Level 1 |
| `search_symbols` | Tantivy BM25 による複数フィールド字句検索・docstring 概念検索（ブール・正規表現対応） | Level 2–3 |
| `get_file_context` | レベル 2 のファイル構造、行数、宣言シンボル、インポート一覧を取得 | Level 2 |
| `get_function_context` | レベル 3 の関数シグネチャ、docstring、正確な行範囲、信頼度、呼び出し元を取得 | Level 3 |
| `get_call_graph` | ホップ深度を指定可能なレベル 4 の有向呼び出し元・呼び出し先トラバーサル | Level 4 |
| `get_dependencies` | 外向きのシンボル呼び出し、モジュール依存関係、参照を取得 | Level 4 |
| `get_source_code` | BLAKE3 暗号学的検証を伴うレベル 5 の行範囲限定ソースコード取得 | Level 5 |
| `get_analysis_status` | 鮮度状態、リビジョンハッシュ、参照解決率、実行時間を取得 | Meta |
| `build_context` | LLM トークン予算内に厳密に制限された 5 段階プログレッシブコンテキストの組み立て | Levels 1–5 |
| `grep_source` | 行座標つきの高速な正規表現・部分文字列ソースコード検索 | Search |
| `analyze_change_impact` | 推移的影響範囲、リスクスコア (0–100)、多言語テスト連携、最小テストコマンド算出 | Impact |
| `verify_diff` | 決定論的かつ `<10ms` のコミット前 AST セキュリティ検査 (`SEC-01..04`)、Config/Env 整合性検証、2 ホップ回帰テスト発見、レビュー調書 (`mode='review'`) | Verify |
| `export_handoff` | 重大エラー、アクティブな `read_set` ハッシュ、未テストの変更シンボルを収めたコンパクト (`<= 600` トークン) なセッション引き継ぎスナップショット | Handoff |
| `explain_symbol` | AST 由来の事実とグラフ由来の事実を分離した決定論的なシンボル解説（LLM 不使用） | Level 3–4 |
| `summarize_file` | インポートおよび公開/非公開シンボルを種別ごとにグループ化した決定論的ファイル要約（LLM 不使用） | Level 2 |
| `batch_calls` | 最大 10 件の独立した読み取り専用ツール呼び出しを 1 ラウンドトリップで並列実行（ネスト・書き込み不可） | Batch |

*（エイリアス補足: レガシーモードでは `analyze_change_impact` のエイリアスとして `get_impact_analysis` も受け付けます。）*

### オプションの変更用ツール (`--allow-writes`)

| MCP ツール名 | 用途 | ゲート |
| :--- | :--- | :---: |
| `edit_lines` | STORM `read_set` 検証、任意のシンボル OCC 事前条件、CRLF 保持を行い、3 文字の行ハッシュを用いて行範囲をアトミックに編集 | `--allow-writes` が必須 |

### コンパクトツールセットモード（`tarkik-mcp` の `--toolset compact`）

クライアントのシステムプロンプトにおける MCP ツールスキーマのトークン消費を抑えるには、`tarkik-mcp --toolset compact` で起動して、ツール群を 3 つの読み取り専用ファサードツール（および `--allow-writes` 指定時の変更用ツール 1 つ）に集約します。

| コンパクトツール名 | モード / 用途 | ゲート |
| :--- | :--- | :---: |
| `tarkik_explore` | `overview`, `search`, `dependencies`, `status` | 読み取り専用 |
| `tarkik_expand` | `file`, `symbol`, `call_graph`, `source`, `context`, `grep` | 読み取り専用 |
| `tarkik_verify` | `impact`, `verify_diff`, `export_handoff` | 読み取り専用 |
| `tarkik_edit` | アトミックな行範囲編集（`edit_lines` と同じコントラクト） | `--allow-writes` が必須 |

---

## AI エージェント最適化とパラメータ調整ガイド

AI コーディングアシスタント（Cursor、Claude Code、Windsurf、自律型 ReAct エージェント）は有限のトークンウィンドウの下で動作しており、ファイル全体を入力されると推論精度が大きく低下する「lost in the middle」問題に陥ります。

Tarkik Engine は、プログレッシブコンテキスト取得と最適化されたツールパラメータにより、**1,500 トークン未満の精密な対話**（**98.5% のトークン削減**）を実現します。

### AI エージェント向け推奨ツールパラメータ

| ツール | 推奨エージェントパラメータ | LLM トークン消費 | 最適化戦略 |
| :--- | :--- | :---: | :--- |
| `get_project_overview` | `{}`（引数なし） | **~100 tokens** | エージェント起動時に 1 回実行。ソースコードを読まずにリポジトリ規模、言語、循環依存を把握。 |
| `search_symbols` | `query: "...", kind: "function", limit: 5` | **~250 tokens** | `limit: 5`（デフォルトの 20 は使わない）を指定し、`kind` を限定して候補の大量出力を防止。 |
| `get_function_context` | `symbol_name: "AuthService.login"` | **~250 tokens** | シグネチャ、正確な行範囲、docstring、呼び出し元・呼び出し先を取得。対象ファイル全体を開かずに済む。 |
| `get_call_graph` | `direction: "callees", max_depth: 2` | **~350 tokens** | 密な依存グラフでの指数的な展開を防ぐため、`max_depth` を `1..2` に維持。 |
| `get_source_code` | `file_path: "...", start_line: 45, end_line: 78` | **~200 tokens** | **必ず `start_line` と `end_line` を指定してください。** ファイル全体をコンテキストに取得してはいけません。 |
| `build_context` | `query: "...", max_tokens: 2000, max_depth: 2` | **~1,500–2,000 tokens** | `max_tokens` の上限内でバランスの取れた 5 段階コンテキストパックを自動生成。 |
| `analyze_change_impact` | `symbol_name: "...", max_depth: 3` | **~350 tokens** | **コード編集前に必須。** 影響範囲、深刻度、最小テストコマンドを算出。 |

### 自律型エージェントの標準 4 ステップワークフロー

```mermaid
flowchart LR
    A["1. Overview\n(get_project_overview\n~100 tokens)"] --> B["2. Symbol Discovery\n(search_symbols limit=5\n~250 tokens)"]
    B --> C["3. Flow Inspection\n(get_function_context\n~250 tokens)"]
    C --> D["4. Pre-Edit Impact\n(analyze_change_impact\n~350 tokens)"]
    D --> E["5. Minimal Test Run\n(Run recommended test command)"]
```

### そのまま使えるエージェント指示（`.cursorrules`、`CLAUDE.md`、システムプロンプト用）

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

## Python SDK (Python 3.13+ Free-Threaded / PEP 703)

Tarkik は `tarkik-python`（Maturin + PyO3 0.22+）を通じて、高速なネイティブインテリジェンス機能を Python に直接公開しています:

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

## CLI の使い方: スタンドアロン実行ファイルと開発者ワークフロー

すべての CLI 機能は、Cargo や Rust をインストールすることなくスタンドアロンの `tarkik` バイナリから直接実行できます。（Tarkik Engine 自体を開発している場合は、コマンドの先頭に `cargo run -p tarkik-cli --` を付けてください。）

### 1. リポジトリのインデックス作成とアーキテクチャ概要
```bash
# Standalone binary (Standard)
tarkik <path_to_repo> [--persist]

# When modifying Tarkik engine source (Rust developers only)
cargo run -p tarkik-cli -- <path_to_repo> [--persist]
```

### 2. 詳細な静的コード＆メモリ監査（12 の最適化ルール）
```bash
tarkik audit [path_to_repo]
```

Rust のゼロコスト抽象化（ループ内アロケーション、過剰なクローン、プリミティブのヒープボックス化、境界チェック、動的ディスパッチ、ロック競合、メモリリーク、単相化のオーバーヘッド）を評価し、較正済みのコード健全性スコア ($0.0 \dots 100.0$) と行番号付きの修正提案を出力します。

### 3. 変更影響分析と影響範囲の算出
```bash
tarkik impact save_snapshot <path_to_repo>
```

### 4. 対話型ワークフロー＆DB スキーマエクスプローラー (`tarkik ui`)
```bash
# Live browser UI with auto-reload SSE file watching (zero Node/npm dependencies)
tarkik ui <path_to_repo> --root-file src/main.py

# Export standalone single-file HTML workflow snapshot
tarkik ui <path_to_repo> --root-file src/main.rs --export-html workflow.html
```

### 5. プロファイル誘導最適化 (PGO) ビルドパイプライン
```bash
# Automated 5-phase PGO pipeline with llvm-profdata and Fat LTO
./scripts/pgo_build.sh
```

出力例:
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

## 検証とドキュメント一覧

### 総合アーキテクチャおよび統合ガイド
- **Capabilities Overview (Plain-Language):** [docs/guides/capabilities.md](../guides/capabilities.md)
- **AI Agent Quickstart (Cursor, Claude Code, Windsurf):** [docs/guides/ai_agent_quickstart.md](../guides/ai_agent_quickstart.md)
- **Complete Capabilities & Feature Reference (`v0.3.x`):** [docs/capabilities_and_reference.md](../capabilities_and_reference.md)
- **Future Advancement & Smartness Roadmap:** [docs/future_roadmap_and_smartness.md](../future_roadmap_and_smartness.md)
- **Releasing & Changelog Guide:** [docs/releasing.md](../releasing.md)
- **Standalone Executable & Zero-Dependency Guide:** [docs/guides/standalone_executable_guide.md](../guides/standalone_executable_guide.md)
- **Technical Specification & Systems Blueprint:** [docs/architecture/technical_specification.md](../architecture/technical_specification.md)
- **Salon Backend Production Audit Report:** [docs/testing/production_audit/salon_backend_production_audit_report.md](../testing/production_audit/salon_backend_production_audit_report.md)
- **CLI Developer & Operator Guide:** [docs/guides/cli_usage_guide.md](../guides/cli_usage_guide.md)
- **Workflow & Schema Explorer Guide (`tarkik ui`):** [docs/guides/explorer_ui_guide.md](../guides/explorer_ui_guide.md)
- **MCP Server & AI Agent Integration Guide:** [docs/guides/mcp_usage_guide.md](../guides/mcp_usage_guide.md)
- **Python SDK & PEP 703 Free-Threaded Guide:** [docs/guides/python_integration_guide.md](../guides/python_integration_guide.md)
- **Master Task Status & Test Cases Matrix:** [docs/testing/task_and_test_matrix.md](../testing/task_and_test_matrix.md)（166 テスト成功）
- **Product Backlog:** [docs/BACKLOG.md](../BACKLOG.md)
- **Architecture Specification:** [docs/code_flow.md](../code_flow.md)
- **Technical Design & Library Integration:** [docs/code_flow_tech.md](../code_flow_tech.md)
- **Systems & Operational Workflows:** [docs/workflow.md](../workflow.md)

### フェーズ別検証レポート:
  - **Phase 1 (Filesystem & Ingestion):** [docs/testing/phase_1/phase_1_workload_testing_report.md](../testing/phase_1/phase_1_workload_testing_report.md)
  - **Phase 2 (Tree-sitter Parsing & Syntax):** [docs/testing/phase_2/phase_2_parsing_stress_report.md](../testing/phase_2/phase_2_parsing_stress_report.md)
  - **Phase 3 (Semantics & Symbol Table):** [docs/testing/phase_3/phase_3_semantic_analysis_report.md](../testing/phase_3/phase_3_semantic_analysis_report.md)
  - **Phase 4 (Directed Call Graph & Cycles):** [docs/testing/phase_4/phase_4_graph_engine_report.md](../testing/phase_4/phase_4_graph_engine_report.md)
  - **Phase 5 (Storage WAL & Zstd L7 Snapshots):** [docs/testing/phase_5/phase_5_storage_layer_report.md](../testing/phase_5/phase_5_storage_layer_report.md)
  - **Phase 6 (MCP Server & JSON-RPC Protocol):** [docs/testing/phase_6/phase_6_mcp_server_report.md](../testing/phase_6/phase_6_mcp_server_report.md)
  - **Phase 7 (Salsa Incremental & Early Cutoff):** [docs/testing/phase_7/phase_7_incremental_report.md](../testing/phase_7/phase_7_incremental_report.md)
  - **Phase 8 (Tantivy BM25 & Context Budget):** [docs/testing/phase_8/phase_8_search_and_context_report.md](../testing/phase_8/phase_8_search_and_context_report.md)
  - **Phase 9 (Python SDK & PEP 703 Free-Threaded):** [docs/testing/phase_9/phase_9_python_sdk_report.md](../testing/phase_9/phase_9_python_sdk_report.md)
  - **Phase 10 (Change Impact & Test Linkage):** [docs/testing/phase_10/phase_10_impact_analysis_report.md](../testing/phase_10/phase_10_impact_analysis_report.md)
  - **Phase 11 (High-Performance Compiler, PGO & Static Analysis):** [docs/testing/phase_11/phase_11_compiler_and_analyzer_report.md](../testing/phase_11/phase_11_compiler_and_analyzer_report.md)
  - **Phase 12 (Interactive Browser Workflow & Database Explorer):** [docs/testing/phase_12/phase_12_workflow_explorer_report.md](../testing/phase_12/phase_12_workflow_explorer_report.md)
  - **Linux Python 3.11 & 3.14 Concurrency Benchmark:** [docs/testing/phase_11/linux_python311_314_testing_report.md](../testing/phase_11/linux_python311_314_testing_report.md)

---

## よくある質問 (FAQ)

### Tarkik とは何ですか？
Tarkik は、AI コーディングエージェントおよびエンジニアリングチーム向けに構築された、高速でローカルファーストな Rust 製コードインテリジェンスエンジン、ナレッジグラフ、および **Model Context Protocol (MCP)** サーバーです。Tree-sitter でソースコードをパースし、BM25 検索、変更影響分析、静的監査ルール、対話型ブラウザエクスプローラーを備えたリビジョン認識型コールグラフを構築します。

### Tarkik はどのようにして LLM のトークン使用量を削減しますか？
AI エージェントのコンテキストウィンドウにファイル全体を読み込ませる代わりに、Tarkik は **5 段階のプログレッシブコンテキスト**（プロジェクト → モジュール → シンボル → 関連 → 根拠）を提供します。これにより、一般的なエージェントのコンテキスト消費量は **75,000 トークン以上から 1,200 トークン未満**（最大 **98.5% 削減**）に抑えられます。

### Tarkik のインストールに Rust や Cargo は必要ですか？
**いいえ、不要です。** Ed25519 Minisign 署名済みのビルド済みスタンドアロンバイナリ（`tarkik` / `tarkik.exe` および `tarkik-mcp` / `tarkik-mcp.exe`）と Python ホイールが [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) で公開されています。Windows バイナリは CRT 静的リンクのため、外部 DLL に依存しません。

### どの言語とファイル拡張子に対応していますか？
**同梱・オフライン:** Python（`.py`, `.pyi`, `.pyw`）、Rust（`.rs`）、CSS（`.css`）、HTML（`.html`, `.htm`）。  
**オプションの署名付き動的グラマー（CLI と MCP の両方でロード可能）:** TypeScript（`.ts`, `.d.ts`, `.mts`, `.d.mts`, `.cts`, `.d.cts`, `.tsx`）、JavaScript（`.js`, `.jsx`, `.mjs`, `.cjs`）、Go（`.go`）。`tarkik lang install typescript --yes` を実行すると、TypeScript と対応する TSX が同時に自動インストールされます。詳細は [Supported Languages & Extensions ガイド](../guides/supported_languages.md) を参照してください。

### Cursor、Claude Code、Windsurf、VS Code Copilot に接続するにはどうすればよいですか？
MCP クライアントの接続先に `tarkik mcp . --persist`（またはスタンドアロンの `tarkik-mcp . --persist`）を指定してください。Cursor、Claude Code、Windsurf、VS Code Copilot、Gemini CLI、Cline/Roo Code、Codex CLI、Zed 向けのコピペ用設定は [AI Agent Quickstart](../guides/ai_agent_quickstart.md) に記載されています。

### Tarkik はオフラインかつプライベートに動作しますか？`.env` や `node_modules` を読み込みますか？
**はい。テレメトリゼロの 100% ローカル・オフライン動作**です。Tarkik は `.env`、`.env.*`、秘密鍵（`*.pem`, `*.key`, `id_rsa*`, `id_ed25519*`）、`node_modules`、`.venv`、`target`、`dist`、`build`、および `.gitignore` に記載されたエントリを自動的にスキップします。

### AI エンジン向けの機械可読サマリー (`llms.txt`)
AI 検索エンジン、回答エンジン、自律型エージェントは、構造化された概要を [`llms.txt`](../../llms.txt) から参照できます。

---

## ライセンス

**Apache License, Version 2.0** の下でライセンスされています（[LICENSE](../../LICENSE) または http://www.apache.org/licenses/LICENSE-2.0）。

Copyright © 2026 **Kartik Kumawat** (`kartikkumawat6931@gmail.com`). 著作権表示については [NOTICE](../../NOTICE) を参照してください。

---

## コミュニティと貢献

- 質問・ディスカッション: [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions)
- バグ報告・機能要望: [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues)
- コントリビューションガイド: [CONTRIBUTING.md](../../CONTRIBUTING.md)
- セキュリティポリシー: [SECURITY.md](../../SECURITY.md)

> *最新の一次ドキュメントは英語版です: [README.md](../../README.md)。翻訳の改善や新しい言語の追加 PR を歓迎します！*
