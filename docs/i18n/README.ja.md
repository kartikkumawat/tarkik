# Tarkik (तार्किक)

**高速コードインテリジェンス・ナレッジグラフ・変更影響分析エンジン**

[English](../../README.md) · [हिन्दी](README.hi.md) · [Español](README.es.md) · [简体中文](README.zh-CN.md) · **日本語**

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **対応ツール:** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **対応言語:** Rust, Python, CSS, HTML（同梱・オフライン）· TypeScript/TSX, JavaScript, Go（オンデマンド署名付きグラマー）— [詳細一覧](../guides/supported_languages.md)

**Tarkik** は大規模リポジトリ向けに Rust で構築されたコードインテリジェンスおよびナレッジグラフエンジンです。AI コーディングエージェントに大量のファイルをそのまま読ませる代わりに、トークン効率の高い段階的コンテキスト、高速シンボル検索、CFG/DFG 解析、デッドコード解析、変更影響分析を提供します。

**100% オフライン**で動作し、Node.js や Rust ツールチェーンは不要です。すべてのリリースバイナリは Minisign (Ed25519) で署名されています。

---

## 主な特徴

- **ネイティブ Rust エンジン:** 単一のスタンドアロンバイナリで高速にスキャン・解析。
- **LLM トークンを最大 98.5% 削減:** 5 段階のプログレッシブコンテキスト（プロジェクト → モジュール → シンボル → 関連 → 根拠）。
- **変更影響分析・`review-proof`:** 逆コールグラフ、影響範囲、リスクスコア、関連テストの特定。
- **デッドコード・クローン検出:** スコープ限定の除外判定（`why` 根拠と未解決参照数つき）と構造的クローン検出。
- **JS/TS/Next.js 対応:** `tsconfig.json` / `jsconfig.json` の `paths` エイリアス、`package.json` の `#imports`・条件付き `exports`、Next.js のルート/ページ検出。
- **MCP サーバー & Python バインディング:** AI エージェントや Python 3.10–3.13（PEP 703）と直接連携。
- **対話型エクスプローラー (`tarkik ui`):** ブラウザ上でコールグラフや関数詳細を確認。

---

## クイックスタート

1. [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) からお使いの OS（Windows / Linux / macOS）向けの `tarkik` バイナリをダウンロードします。
2. リポジトリをスキャン・監査します:

```bash
tarkik .
tarkik audit .
tarkik symbols . --limit 50
tarkik impact src/main.rs .
```

3. オプションの言語グラマー（TypeScript, TSX, JavaScript, Go）をインストールします:

```bash
tarkik lang install typescript --yes
tarkik lang install javascript --yes
tarkik lang install go --yes
tarkik lang list
```

---

## コミュニティと貢献

- 質問・ディスカッション: [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions)
- バグ報告・機能要望: [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues)
- コントリビューションガイド: [CONTRIBUTING.md](../../CONTRIBUTING.md)
- セキュリティポリシー: [SECURITY.md](../../SECURITY.md)

> *最新の一次ドキュメントは英語版です: [README.md](../../README.md)。翻訳の改善や新しい言語の追加 PR を歓迎します！*
