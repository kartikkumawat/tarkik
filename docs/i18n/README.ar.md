# Tarkik (तार्किक)

[English](../../README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [हिन्दी](README.hi.md) · **العربية** · [Português](README.pt-BR.md) · [Français](README.fr.md) · [日本語](README.ja.md)

**محرك عالي الأداء لفهم الشيفرة البرمجية، وبناء الرسم البياني المعرفي، وتحليل أثر التغييرات**

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.10--3.13%20Free--Threaded%20(PEP%20703)-blue.svg)](https://peps.python.org/pep-0703/)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-green.svg)](https://modelcontextprotocol.io/)
[![Tests](https://img.shields.io/badge/Tests-166%20Passing%20(0%20Failed)-brightgreen.svg)](../testing/task_and_test_matrix.md)
[![GitHub Stars](https://img.shields.io/github/stars/kartikkumawat/tarkik?style=social)](https://github.com/kartikkumawat/tarkik/stargazers)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **يعمل مع:** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **اللغات المدعومة:** Rust و Python و CSS و HTML (مضمّنة دون اتصال) · TypeScript/TSX و JavaScript و Go (قواعد نحوية موقّعة تُحمّل عند الطلب) — [المصفوفة الكاملة](../guides/supported_languages.md)

**Tarkik** (مشتق من الكلمة السنسكريتية *Tārkik*، أي *المُفكّر المنطقي / التحليلي*) هو محرك صناعي لفهم الشيفرة البرمجية وبناء الرسوم البيانية المعرفية، صُمّم خصيصًا لمستودعات البرمجيات واسعة النطاق. بُني بلغة Rust عالية الأداء على يد **Kartik Kumawat**، مع روابط Python خالية من الأعباء الإضافية ودعم قياسي لخادم بروتوكول سياق النموذج (MCP). يحوّل Tarkik الشيفرة المصدرية الخام إلى رسم بياني معرفي موثوق، قابل للاستعلام، وواعٍ بالإصدارات والمراجعات.

بدلًا من إجبار مساعدي البرمجة بالذكاء الاصطناعي (مثل Cursor و Claude Code والوكلاء المستقلين) على قراءة آلاف الملفات المصدرية بشكل عشوائي، يوفّر محرك Tarkik سياقًا معماريًا طبقيًا موفّرًا للرموز (Tokens)، وبحثًا سريعًا عن الرموز باستخدام BM25، وتحديثات تزايدية في أقل من ميلي ثانية، وتحليلًا انتقاليًا لأثر التغييرات.

---

## أبرز المزايا والأداء

- **أداء بمستوى لغة C وخط أنابيب PGO:** يؤدي التحسين الموجه بملف التعريف (Profile-Guided Optimization - PGO) المقترن بتحسين الربط الكامل Fat LTO بوحدة توليد شيفرة واحدة إلى رفع معدل الاستيعاب إلى **214,709 سطر/ثانية** (+79.9%) وخفض زمن استجابة حل المراجع إلى **11.80 ms** (تسريع بمقدار 3.8x)، وكل ذلك داخل ملف تنفيذي مجرد بحجم **11.0 MB**.
- **مستكشف تفاعلي لسير العمل ومخطط قاعدة البيانات (`tarkik ui`):** واجهة متصفح مبنية بالكامل بـ Rust عبر HTTP/SSE محلي (loopback) تتميز برسم بياني طبقي للاستدعاءات بأسلوب GitHub Workflow، مع تكبير وتصغير وتحريك متمركز حول المؤشر، وخريطة مصغّرة، وتبديل الجذر، وعرض معاملات الدوال وقيمها الافتراضية، والوسائط الممرّرة عند مواقع الاستدعاء، وشروط تدفق التحكم، وتوقعات مخطط ORM/SQL، وتصدير لقطات HTML للعمل دون اتصال.
- **تدقيق ثابت عميق للشيفرة والذاكرة (`tarkik audit`):** 12 قاعدة مُصرّف آلية لاكتشاف إعادة تخصيص المخازن المؤقتة، والنسخ المفرط، والتغليف البدائي على الكومة (heap boxing)، وعبء التحقق من الحدود، وتنافس الأقفال خلال **423 ms** عبر أكثر من 31,500 سطر برمجي، مع حساب تلقائي لدرجة سلامة الشيفرة ($0.0 \dots 100.0$).
- **سرعة فائقة في الاستيعاب:** يفحص المستودعات، ويحسب تجزئة BLAKE3، ويحلّل الشيفرة (Tree-sitter)، ويفهرسها دلاليًا بمعدل **36,000+ سطر/ثانية** (~180 ملف/ثانية) في وضع التطوير الأساسي، و **208,000+ سطر/ثانية** في وضع الإصدار (تم التحقق منه على خلفية إنتاجية تضم 26,131 سطرًا خلال **814.83 ms**). في المستودعات الصغيرة (~10 آلاف سطر) عند استخدام `--persist`، يكون معدل التشغيل الأول أقل لأن إنشاء SQLite WAL وعمليات `fsync` تستغرق الجزء الأكبر من الوقت الفعلي؛ أما عمليات الفحص المتكررة في الذاكرة فتعمل بمعدل 50k+ سطر/ثانية.
- **تقليص رموز LLM بنسبة 98.5%:** يستبدل قراءة الملفات الكاملة بأسلوب القوة الغاشمة باسترجاع سياق تدريجي دقيق من 5 مستويات (المستويات 1–5)، مما يقلّص استهلاك الوكيل المعتاد للسياق من أكثر من 75,000 رمز إلى **أقل من 1,200 رمز**.
- **تحديثات تزايدية بأقل من ميلي ثانية:** تتبّع للتبعيات مستوحى من Salsa وإعادة تحليل للأشجار الفرعية المتغيرة عبر Tree-sitter مع **قطع مبكر (early-cutoff)** (< 0.5 ms) لمنع الإبطال المتسلسل أثناء الكتابة النشطة في المحرر.
- **بحث نصي كامل BM25 عبر Tantivy:** بحث في أقل من ميلي ثانية (< 1.0 ms) عن الرموز ومفاهيم التوثيق بلغة طبيعية مع ترجيح الحقول (`name^4.0`, `signature^2.0`, `docstring^1.0`).
- **تحليل انتقالي لأثر التغييرات وربط الاختبارات:** يحلّل رسوم الاستدعاء العكسية خلال **7.5 ms** عبر أكثر من 20,000 سطر برمجي، ويحسب شدة الأثر (`Local`, `Subsystem`, `Breaking`)، ودرجة المخاطرة المعايرة ($0.0 \dots 100.0$)، وأصغر مجموعة اختبارات يلزم تشغيلها.
- **Python 3.10–3.14 بدون قفل GIL (PEP 703):** تنفيذ متوازٍ حقيقي متعدد الأنوية مع تحرير تعاوني لـ GIL (`py.detach`) وبدون أي سباق بيانات عبر Python 3.11 و 3.13 و 3.14.
- **التخزين والسجل التاريخي:** وضع SQLite WAL مع لقطات نقاط تحقق مضغوطة بـ Zstandard L7 لتحقيق **توفير في التخزين بنسبة 88% إلى 90%** (ضغط رسم بياني بحجم 708 KB إلى 85 KB).

---

## البدء السريع: الملف التنفيذي المستقل (بدون Cargo وبدون Rust)

يمكن للمستخدمين النهائيين ومهندسي ضمان الجودة ومساعدي البرمجة بالذكاء الاصطناعي تشغيل **Tarkik** مباشرة عبر الملفات الثنائية الأصلية المستقلة وحزم Python (`.whl`) **دون أي اعتمادية على Rust أو أدوات البناء**:

### الملف الثنائي الأساسي مقابل الإضافات الاختيارية والتحديثات

**الملف التنفيذي الوحيد `tarkik` هو فقط المطلوب.** تعمل جميع عمليات التحليل الأساسية وسير عمل وكلاء الذكاء الاصطناعي **دون اتصال بالإنترنت بنسبة 100%** ودون أي اتصالات شبكية:

| المكوّن | آلية التوفير | ما يتضمنه / ما يتطلبه |
| :--- | :--- | :--- |
| **الملف الثنائي الأساسي (`tarkik` / `tarkik.exe`)** | **مطلوب (مضمّن دائمًا، يعمل دون اتصال)** | فحص المستودع (`tarkik .`)، و `audit`، و `impact`، و `tarkik mcp` (خادم stdio MCP متزامن)، و SQLite WAL + Zstandard، وبحث Tantivy BM25، والقواعد النحوية المضمّنة للغات **Rust و Python و CSS و HTML**. |
| **إضافة واجهة المستكشف (`explorer` / الاسم البديل `ui`)** | **اختيارية (عند الطلب، موثّقة بـ Minisign)** | واجهة متصفح تفاعلية (`tarkik ui` أو `tarkik explorer`؛ حيث يثبّت كلٌّ من `tarkik plugin install ui --yes` و `tarkik plugin install explorer --yes` الملف الثنائي نفسه `tarkik-explorer`). |
| **قواعد لغات إضافية** | **اختيارية (عند الطلب، تحميل كسول)** | قواعد Tree-sitter ديناميكية (**`typescript`**, **`tsx`**, **`javascript`**, **`go`**) عبر `tarkik lang install <lang> --yes`. تُتحقّق باستخدام Ed25519 + SHA-256 ولا تُحمّل إلا عند فحص امتداد ملف مطابق. |

#### إدارة الإضافات والتحديث الذاتي (`tarkik update`)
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

#### إلغاء تثبيت Tarkik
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

### 1. أنظمة Linux و macOS (`x86_64`, `aarch64` / Apple Silicon)

شغّل مثبّت الإصدار أو المثبّت المحلي لوضع `tarkik` داخل `~/.local/bin`:
```bash
./scripts/install_local.sh
```

أو نفّذ الملف الثنائي المستقل مباشرة:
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

### 2. نظام Windows (`x86_64`، ربط ثابت لمكتبة CRT)

تُضمّن ملفات Windows الثنائية بيئة تشغيل C (`+crt-static`) بدون أي اعتماديات DLL خارجية (لا حاجة إلى `VCRUNTIME140.dll`):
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

### 3. حزمة Python مُسبقة التصريف (`.whl`)

ثبّت روابط Python الأصلية مباشرة عبر `pip` دون الحاجة إلى Rust أو Maturin:
```bash
# Download from GitHub Releases (https://github.com/kartikkumawat/tarkik/releases) or install a local wheel:
# Linux
pip install dist/tarkik-0.3.12-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist\tarkik-0.3.12-cp313-cp313-win_amd64.whl
```

للاطلاع على خيارات النشر المستقل الكاملة، ومتغيرات البيئة، وأمثلة Docker/CI، راجع [**دليل الملف التنفيذي المستقل والعمل دون اعتماديات**](../guides/standalone_executable_guide.md).

---

## الوثائق التقنية وأدلة التكامل

تتوفر الوثائق الشاملة في المجلد [`docs/`](../):

| الدليل | الجمهور المستهدف | المحتويات الرئيسية |
| :--- | :--- | :--- |
| [**اللغات والامتدادات المدعومة**](../guides/supported_languages.md) | جميع المستخدمين | المصفوفة الكاملة للقواعد المضمّنة والديناميكية، والامتدادات المدعومة، وأوامر التفعيل والتعطيل، ورابط طلب لغات إضافية. |
| [**نظرة عامة على القدرات (بلغة مبسّطة)**](../guides/capabilities.md) | جميع المستخدمين | جولة مبسّطة تشمل الفحص و `--persist`، و `audit`، و `impact`، و `flow`، و `symbols`، و `context-lint`، و `review-proof`، و `find-reusable`، و `mcp`، و `ui`، و `update`، و `plugin`/`lang`. |
| [**دليل البدء السريع لوكلاء الذكاء الاصطناعي**](../guides/ai_agent_quickstart.md) | مستخدمو Cursor و Claude Code و Windsurf | إعداد MCP خطوة بخطوة، والقيم الافتراضية للمعاملات، وسير عمل من 4 خطوات، وقوالب جاهزة لـ `.cursorrules`/`CLAUDE.md`، ومثال عملي لتقليص الرموز، والأسئلة الشائعة لحل المشكلات. |
| [**المرجع الشامل للقدرات والميزات**](../capabilities_and_reference.md) | جميع المستخدمين والوكلاء | مرجع `v0.3.x` الكامل: أوامر CLI، وجميع قواعد `OPT`/`SEC`/`SQL`، وأدوات MCP (16+1)، و `.tarkik/spec.toml`، و Explorer، و SCIP، و Python SDK. |
| [**دليل الملف التنفيذي المستقل**](../guides/standalone_executable_guide.md) | المستخدمون النهائيون و DevOps | تشغيل Tarkik بشكل مستقل تمامًا على Linux و macOS و Windows بدون Cargo أو Rust. |
| [**دليل البناء عبر المنصات و CI/CD**](../guides/build_and_cross_platform_guide.md) | المطورون و DevOps | التصريف لأنظمة Windows و Linux و macOS، وتجميع حزم Python (`.whl`)، ومسارات عمل GitHub Actions CI/CD. |
| [**دليل الإصدار وسجل التغييرات**](../releasing.md) | المشرفون على المشروع | الالتزامات القياسية (Conventional Commits)، وسير عمل `CHANGELOG.md`، وترقية الإصدارات، والوسوم، والتوقيع عبر Minisign. |
| [**المواصفات التقنية والمخطط الهندسي**](../architecture/technical_specification.md) | مهندسو النظم والمعماريون | مواصفات معمارية كاملة من 12 مرحلة، وتنظيم الذاكرة، وثوابت الإنتاج. |
| [**تقرير التدقيق الإنتاجي لخلفية Salon**](../testing/production_audit/salon_backend_production_audit_report.md) | مهندسو الجودة والمنصات | تحقق حي عبر 26,131 سطرًا برمجيًا و 123 ملفًا، وتتبع تدفق المصادقة، وتدقيق توحيد أرقام الهواتف وفق E.164. |
| [**دليل المطور والمشغل لواجهة CLI**](../guides/cli_usage_guide.md) | مستخدمو CLI و DevOps | معاملات CLI، ووضع `--persist` مع WAL، وأوامر `audit` و `impact` و `ui`، وسير العمل عبر الطرفية. |
| [**دليل مستكشف سير العمل والمخطط (`tarkik ui`)**](../guides/explorer_ui_guide.md) | المطورون والمعماريون | التنقل التفاعلي في DAG، وفاحص معاملات الدوال والوسائط والشروط، وعرض مخطط قاعدة البيانات، وواجهة HTTP/SSE، وتصدير HTML. |
| [**دليل خادم MCP وتكامل وكلاء الذكاء الاصطناعي**](../guides/mcp_usage_guide.md) | وكلاء الذكاء الاصطناعي، Cursor، Windsurf، Claude | 16 أداة للقراءة فقط + `edit_lines` (`--allow-writes`)، ودفاعات الثقة الصفرية، و `verify_diff`، وميزانيات الرموز. |
| [**دليل Python SDK و PEP 703**](../guides/python_integration_guide.md) | مطورو Python وخطوط أنابيب AI | بناء حزمة Maturin، وواجهة Python، وأدوات LangChain، والتوازي متعدد الأنوية. |
| [**مصفوفة المهام الرئيسية وحالات الاختبار**](../testing/task_and_test_matrix.md) | الفريق الهندسي | مصفوفة التحقق الرئيسية التي تتتبع جميع الاختبارات الناجحة (166 اختبارًا). |

---

## المبادئ المعمارية الستة الأساسية

يلتزم كل crate وخوارزمية داخل محرك Tarkik بستة مبادئ تأسيسية:

1. **الشيفرة المصدرية هي المرجع المعتمد:** لا تحلّ الملخصات المُولّدة أو الرسوم البيانية محل الشيفرة المصدرية الأصلية أبدًا.
2. **يجب أن يكون التحليل واعيًا بالإصدار:** يرتبط كل عقدة وحافة في الرسم البياني واستجابة سياق بتجزئة مراجعة الشيفرة المصدرية (BLAKE3 / Git commit).
3. **يجب أن يكون التحليل تزايديًا:** تعديل دالة واحدة يحدّث المكونات المتأثرة فقط؛ ويُحظر تمامًا إجراء فحص كامل عند التعديلات.
4. **يجب أن تكون البيانات المشتقة قابلة لإعادة البناء:** الفهارس وذاكرة التخزين المؤقت لـ AST وقواعد بيانات الرسم البياني بيانات مؤقتة يمكن مسحها وإعادة بنائها بشكل حتمي.
5. **المعلومات المجهولة تبقى مجهولة:** لا تخمين للعلاقات. يوسم التحليل الثابت درجة الثقة صراحةً: `Confirmed` أو `Inferred` أو `Unresolved`.
6. **استرجاع السياق التدريجي:** تُرجع البيانات في 5 مستويات هرمية (المستوى 1 المشروع ← المستوى 2 الوحدة ← المستوى 3 الرمز ← المستوى 4 العلاقات ← المستوى 5 الأدلة) لتقليل استهلاك رموز LLM.

---

## مخطط تمثيل السياق من 5 مستويات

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

## معمارية مساحة العمل (15 Crate وملفًا تنفيذيًا)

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

## تكامل بروتوكول سياق النموذج (MCP)

يوفر `tarkik-mcp` (والأمر الفرعي المضمّن `tarkik mcp`) أدوات عبر بروتوكول JSON-RPC 2.0 stdio مع عزل رسائل التشخيص في `stderr`. راجع [دليل البدء السريع لوكلاء الذكاء الاصطناعي](../guides/ai_agent_quickstart.md) لإعداده مع Cursor و Claude Code و Windsurf.

### مجموعة الأدوات القياسية (`--toolset legacy`، الافتراضية): 16 أداة للقراءة فقط

| اسم أداة MCP | الغرض | المستوى التدريجي |
| :--- | :--- | :---: |
| `get_project_overview` | نظرة عامة على معمارية المشروع واللغات والرموز ومقاييس التخزين | المستوى 1 |
| `search_symbols` | بحث نصي متعدد الحقول ومفاهيم التوثيق عبر Tantivy BM25 مع دعم التعبيرات المنطقية و regex | المستوى 2–3 |
| `get_file_context` | بنية الملف وعدد الأسطر والرموز المعلنة والاستيرادات | المستوى 2 |
| `get_function_context`| توقيع الدالة ونص التوثيق والنطاق الدقيق ومستوى الثقة والمستدعين | المستوى 3 |
| `get_call_graph` | اجتياز موجّه للمستدعين/المُستدعاة بعمق قفزات قابل للتهيئة | المستوى 4 |
| `get_dependencies` | استدعاءات الرموز الصادرة وتبعيات الوحدات والمراجع | المستوى 4 |
| `get_source_code` | أسطر مصدرية محددة النطاق مع تحقق تشفيري عبر BLAKE3 | المستوى 5 |
| `get_analysis_status` | حالة الحداثة وتجزئة المراجعة ومعدل حل المراجع وتوقيت التنفيذ | بيانات وصفية |
| `build_context` | تجميع سياق تدريجي من 5 مستويات مقيد بصرامة بميزانية رموز LLM | المستويات 1–5 |
| `grep_source` | مطابقة سريعة للتعبيرات النمطية / السلاسل الفرعية في الشيفرة مع إحداثيات الأسطر | بحث |
| `analyze_change_impact`| نطاق الأثر الانتقالي وحساب المخاطرة (0–100) وربط الاختبارات متعددة اللغات وأصغر أمر اختبار | أثر |
| `verify_diff` | فحص حتمي قبل الالتزام (<10ms) لأمن AST (`SEC-01..04`)، وتكافؤ الإعدادات/البيئة، واكتشاف اختبارات الانحدار بعمق قفزتين، وملف المراجعة (`mode='review'`) | تحقق |
| `export_handoff` | لقطة تسليم جلسة مدمجة (`<= 600` رمز) تتضمن الأخطاء الحرجة، وتجزئات `read_set` النشطة، والرموز المعدلة غير المختبرة | تسليم |
| `explain_symbol` | تفسير حتمي مبني على AST والرسم البياني يفصل حقائق AST عن حقائق الرسم البياني (بدون LLM) | المستوى 3–4 |
| `summarize_file` | ملخص حتمي للملف يسرد الاستيرادات والرموز المصدّرة مقابل الخاصة مجمعة حسب النوع (بدون LLM) | المستوى 2 |
| `batch_calls` | تنفيذ ما يصل إلى 10 استدعاءات أدوات مستقلة للقراءة فقط في رحلة واحدة بتزامن محدود (دون تداخل أو كتابة) | دفعة |

*(ملاحظة اسم بديل: يُقبل أيضًا `get_impact_analysis` كاسم بديل لـ `analyze_change_impact` في الوضع التقليدي.)*

### أداة التعديل الاختيارية (`--allow-writes`)

| اسم أداة MCP | الغرض | البوابة |
| :--- | :--- | :---: |
| `edit_lines` | تعديل نطاقات الأسطر ذريًا باستخدام تجزئات أسطر من 3 أحرف مع التحقق من STORM `read_set` وشروط مسبقة اختيارية لتعارض الرموز (OCC) والحفاظ على CRLF | تتطلب `--allow-writes` |

### وضع مجموعة الأدوات المدمجة (`--toolset compact` في `tarkik-mcp`)

لتقليل عبء رموز مخططات أدوات MCP في موجّهات نظام العميل، شغّل `tarkik-mcp --toolset compact` لدمج الكتالوج في 3 أدوات واجهة للقراءة فقط (إضافةً إلى أداة تعديل اختيارية واحدة عند تمرير `--allow-writes`):

| اسم الأداة المدمجة | الأوضاع / الغرض | البوابة |
| :--- | :--- | :---: |
| `tarkik_explore` | `overview`, `search`, `dependencies`, `status` | للقراءة فقط |
| `tarkik_expand` | `file`, `symbol`, `call_graph`, `source`, `context`, `grep` | للقراءة فقط |
| `tarkik_verify` | `impact`, `verify_diff`, `export_handoff` | للقراءة فقط |
| `tarkik_edit` | تعديلات ذرية لنطاقات الأسطر (بنفس عقد `edit_lines`) | تتطلب `--allow-writes` |

---

## دليل تحسين وكلاء الذكاء الاصطناعي وضبط المعاملات

يعمل مساعدو البرمجة بالذكاء الاصطناعي (Cursor و Claude Code و Windsurf ووكلاء ReAct المستقلون) ضمن نوافذ رموز محدودة ويعانون من تدهور شديد في الاستدلال ("الضياع في المنتصف") عند تغذيتهم بملفات كاملة.

يمكّن محرك Tarkik من **تفاعلات دقيقة بأقل من 1,500 رمز** (**تقليص بنسبة 98.5%**) من خلال استرجاع السياق التدريجي ومعاملات الأدوات المعايرة.

### معاملات الأدوات الموصى بها لوكلاء الذكاء الاصطناعي

| الأداة | معامل الوكيل الموصى به | تكلفة رموز LLM | استراتيجية التحسين |
| :--- | :--- | :---: | :--- |
| `get_project_overview` | `{}` (دون معاملات) | **~100 رمز** | شغّلها مرة واحدة عند بدء تشغيل الوكيل للتعرف على حجم المستودع واللغات والدورات دون قراءة الشيفرة المصدرية. |
| `search_symbols` | `query: "...", kind: "function", limit: 5` | **~250 رمز** | اضبط `limit: 5` (وليس 20 الافتراضية) وقيّد `kind` لتجنب إغراق الموجه بالمرشحين. |
| `get_function_context`| `symbol_name: "AuthService.login"` | **~250 رمز** | يسترجع التوقيع والنطاق الدقيق والتوثيق والمستدعين والمستدعاة دون فتح الملف الحاوي. |
| `get_call_graph` | `direction: "callees", max_depth: 2` | **~350 رمز** | أبقِ `max_depth: 1..2` لمنع التفرع الأسي في الرسوم البيانية الكثيفة. |
| `get_source_code` | `file_path: "...", start_line: 45, end_line: 78` | **~200 رمز** | **حدّد `start_line` و `end_line` دائمًا!** لا تجلب ملفات كاملة أبدًا إلى سياق LLM. |
| `build_context` | `query: "...", max_tokens: 2000, max_depth: 2` | **~1,500–2,000 رمز** | يجمّع تلقائيًا حزمة سياق متوازنة من 5 مستويات مقيدة بصرامة بـ `max_tokens`. |
| `analyze_change_impact`| `symbol_name: "...", max_depth: 3` | **~350 رمز** | **إلزامية قبل تعديل الشيفرة.** تحسب نطاق الأثر ودرجة الشدة وأصغر أمر اختبار. |

### سير العمل القياسي للوكيل المستقل من 4 خطوات

```mermaid
flowchart LR
    A["1. Overview\n(get_project_overview\n~100 tokens)"] --> B["2. Symbol Discovery\n(search_symbols limit=5\n~250 tokens)"]
    B --> C["3. Flow Inspection\n(get_function_context\n~250 tokens)"]
    C --> D["4. Pre-Edit Impact\n(analyze_change_impact\n~350 tokens)"]
    D --> E["5. Minimal Test Run\n(Run recommended test command)"]
```

### توجيه جاهز للاستخدام مع الوكلاء (لملفات `.cursorrules` أو `CLAUDE.md` أو موجّهات النظام)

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

## حزمة Python SDK (Python 3.13+ بدون GIL / PEP 703)

يتيح Tarkik قدرات ذكاء أصلية فائقة السرعة مباشرة إلى Python عبر `tarkik-python` (Maturin + PyO3 0.22+):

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

## استخدام CLI: الملف التنفيذي المستقل وسير عمل المطورين

يمكنك تنفيذ جميع ميزات CLI مباشرة باستخدام الملف الثنائي المستقل `tarkik` دون تثبيت Cargo أو Rust. (إذا كنت تطور محرك Tarkik نفسه، فأضف البادئة `cargo run -p tarkik-cli --` للأوامر.)

### 1. فهرسة المستودع ونظرة عامة معمارية
```bash
# Standalone binary (Standard)
tarkik <path_to_repo> [--persist]

# When modifying Tarkik engine source (Rust developers only)
cargo run -p tarkik-cli -- <path_to_repo> [--persist]
```

### 2. التدقيق الثابت العميق للشيفرة والذاكرة (12 قاعدة تحسين)
```bash
tarkik audit [path_to_repo]
```

يقيّم التجريدات عديمة التكلفة في Rust (التخصيصات داخل الحلقات، النسخ المفرط، تغليف القيم البدائية على الكومة، التحقق من الحدود، التوجيه الديناميكي، تنافس الأقفال، تسرب الذاكرة، وعبء التخصيص الأحادي)، ويُخرج درجة سلامة شيفرة معايرة ($0.0 \dots 100.0$) واقتراحات دقيقة بالسطر.

### 3. تحليل أثر التغييرات ونطاق الانفجار
```bash
tarkik impact save_snapshot <path_to_repo>
```

### 4. المستكشف التفاعلي لسير العمل ومخطط قاعدة البيانات (`tarkik ui`)
```bash
# Live browser UI with auto-reload SSE file watching (zero Node/npm dependencies)
tarkik ui <path_to_repo> --root-file src/main.py

# Export standalone single-file HTML workflow snapshot
tarkik ui <path_to_repo> --root-file src/main.rs --export-html workflow.html
```

### 5. خط أنابيب بناء التحسين الموجه بملف التعريف (PGO)
```bash
# Automated 5-phase PGO pipeline with llvm-profdata and Fat LTO
./scripts/pgo_build.sh
```

نموذج من المخرجات:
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

## التحقق وفهرس الوثائق

### أدلة المعمارية والتكامل الشاملة
- **نظرة عامة على القدرات (بلغة مبسّطة):** [docs/guides/capabilities.md](../guides/capabilities.md)
- **دليل البدء السريع لوكلاء الذكاء الاصطناعي (Cursor, Claude Code, Windsurf):** [docs/guides/ai_agent_quickstart.md](../guides/ai_agent_quickstart.md)
- **المرجع الشامل للقدرات والميزات (`v0.3.x`):** [docs/capabilities_and_reference.md](../capabilities_and_reference.md)
- **خارطة طريق التطوير المستقبلي والذكاء:** [docs/future_roadmap_and_smartness.md](../future_roadmap_and_smartness.md)
- **دليل الإصدار وسجل التغييرات:** [docs/releasing.md](../releasing.md)
- **دليل الملف التنفيذي المستقل والعمل دون اعتماديات:** [docs/guides/standalone_executable_guide.md](../guides/standalone_executable_guide.md)
- **المواصفات التقنية ومخطط الأنظمة:** [docs/architecture/technical_specification.md](../architecture/technical_specification.md)
- **تقرير التدقيق الإنتاجي لخلفية Salon:** [docs/testing/production_audit/salon_backend_production_audit_report.md](../testing/production_audit/salon_backend_production_audit_report.md)
- **دليل المطور والمشغل لواجهة CLI:** [docs/guides/cli_usage_guide.md](../guides/cli_usage_guide.md)
- **دليل مستكشف سير العمل والمخطط (`tarkik ui`):** [docs/guides/explorer_ui_guide.md](../guides/explorer_ui_guide.md)
- **دليل خادم MCP وتكامل وكلاء الذكاء الاصطناعي:** [docs/guides/mcp_usage_guide.md](../guides/mcp_usage_guide.md)
- **دليل Python SDK و PEP 703 بدون GIL:** [docs/guides/python_integration_guide.md](../guides/python_integration_guide.md)
- **مصفوفة المهام الرئيسية وحالات الاختبار:** [docs/testing/task_and_test_matrix.md](../testing/task_and_test_matrix.md) (166 اختبارًا ناجحًا)
- **قائمة الأعمال المتراكمة للمنتج:** [docs/BACKLOG.md](../BACKLOG.md)
- **مواصفات المعمارية:** [docs/code_flow.md](../code_flow.md)
- **التصميم التقني وتكامل المكتبات:** [docs/code_flow_tech.md](../code_flow_tech.md)
- **الأنظمة وسير العمل التشغيلي:** [docs/workflow.md](../workflow.md)

### تقارير التحقق للمراحل:
  - **المرحلة 1 (نظام الملفات والاستيعاب):** [docs/testing/phase_1/phase_1_workload_testing_report.md](../testing/phase_1/phase_1_workload_testing_report.md)
  - **المرحلة 2 (تحليل Tree-sitter والبنية النحوية):** [docs/testing/phase_2/phase_2_parsing_stress_report.md](../testing/phase_2/phase_2_parsing_stress_report.md)
  - **المرحلة 3 (الدلالات وجدول الرموز):** [docs/testing/phase_3/phase_3_semantic_analysis_report.md](../testing/phase_3/phase_3_semantic_analysis_report.md)
  - **المرحلة 4 (رسم الاستدعاءات الموجّه والدورات):** [docs/testing/phase_4/phase_4_graph_engine_report.md](../testing/phase_4/phase_4_graph_engine_report.md)
  - **المرحلة 5 (تخزين WAL ولقطات Zstd L7):** [docs/testing/phase_5/phase_5_storage_layer_report.md](../testing/phase_5/phase_5_storage_layer_report.md)
  - **المرحلة 6 (خادم MCP وبروتوكول JSON-RPC):** [docs/testing/phase_6/phase_6_mcp_server_report.md](../testing/phase_6/phase_6_mcp_server_report.md)
  - **المرحلة 7 (التزايدية عبر Salsa والقطع المبكر):** [docs/testing/phase_7/phase_7_incremental_report.md](../testing/phase_7/phase_7_incremental_report.md)
  - **المرحلة 8 (Tantivy BM25 وميزانية السياق):** [docs/testing/phase_8/phase_8_search_and_context_report.md](../testing/phase_8/phase_8_search_and_context_report.md)
  - **المرحلة 9 (Python SDK و PEP 703 بدون GIL):** [docs/testing/phase_9/phase_9_python_sdk_report.md](../testing/phase_9/phase_9_python_sdk_report.md)
  - **المرحلة 10 (تحليل أثر التغييرات وربط الاختبارات):** [docs/testing/phase_10/phase_10_impact_analysis_report.md](../testing/phase_10/phase_10_impact_analysis_report.md)
  - **المرحلة 11 (المُصرّف عالي الأداء و PGO والتحليل الثابت):** [docs/testing/phase_11/phase_11_compiler_and_analyzer_report.md](../testing/phase_11/phase_11_compiler_and_analyzer_report.md)
  - **المرحلة 12 (مستكشف سير العمل وقاعدة البيانات التفاعلي في المتصفح):** [docs/testing/phase_12/phase_12_workflow_explorer_report.md](../testing/phase_12/phase_12_workflow_explorer_report.md)
  - **معيار تزامن Python 3.11 و 3.14 على Linux:** [docs/testing/phase_11/linux_python311_314_testing_report.md](../testing/phase_11/linux_python311_314_testing_report.md)

---

## الأسئلة الشائعة (FAQ)

### ما هو Tarkik؟
Tarkik هو محرك سريع ومحلي أولًا لفهم الشيفرة البرمجية مكتوب بلغة Rust، ورسم بياني معرفي، وخادم **بروتوكول سياق النموذج (MCP)** صُمّم لوكلاء البرمجة بالذكاء الاصطناعي والفرق الهندسية. يحلّل الشيفرة المصدرية باستخدام Tree-sitter إلى رسم بياني للاستدعاءات واعٍ بالإصدارات مع بحث BM25، وتحليل أثر التغييرات، وقواعد تدقيق ثابت، ومستكشف تفاعلي في المتصفح.

### كيف يقلّص Tarkik استهلاك رموز LLM؟
بدلًا من قراءة ملفات كاملة داخل نافذة سياق وكيل الذكاء الاصطناعي، يوفّر Tarkik **سياقًا تدريجيًا من 5 مستويات** (المشروع ← الوحدة ← الرمز ← العلاقات ← الأدلة). ينخفض السياق المعتاد للوكيل من **أكثر من 75,000 رمز إلى أقل من 1,200 رمز** (تقليص يصل إلى **98.5%**).

### هل أحتاج إلى Rust أو Cargo لتثبيت Tarkik؟
**لا.** تُنشر الملفات الثنائية المستقلة المُسبقة البناء (`tarkik` / `tarkik.exe` و `tarkik-mcp` / `tarkik-mcp.exe`) وحزم Python في [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) مع تواقيع Ed25519 Minisign. ملفات Windows الثنائية مربوطة ثابتًا بـ CRT ولا تتطلب أي ملفات DLL خارجية.

### ما اللغات وامتدادات الملفات المدعومة؟
**مضمّنة دون اتصال:** Python (`.py`, `.pyi`, `.pyw`)، و Rust (`.rs`)، و CSS (`.css`)، و HTML (`.html`, `.htm`).  
**قواعد ديناميكية موقّعة اختيارية (يحمّلها كلٌّ من CLI و MCP):** TypeScript (`.ts`, `.d.ts`, `.mts`, `.d.mts`, `.cts`, `.d.cts`, `.tsx`)، و JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`)، و Go (`.go`). شغّل `tarkik lang install typescript --yes` لتثبيت TypeScript و TSX المرافقة تلقائيًا. راجع [دليل اللغات والامتدادات المدعومة](../guides/supported_languages.md) الكامل.

### كيف أربط Tarkik بـ Cursor أو Claude Code أو Windsurf أو VS Code Copilot؟
وجّه عميل MCP لديك إلى `tarkik mcp . --persist` (أو الأمر المستقل `tarkik-mcp . --persist`). تتوفر إعدادات جاهزة للنسخ واللصق لـ Cursor و Claude Code و Windsurf و VS Code Copilot و Gemini CLI و Cline/Roo Code و Codex CLI و Zed في [دليل البدء السريع لوكلاء الذكاء الاصطناعي](../guides/ai_agent_quickstart.md).

### هل يعمل Tarkik دون اتصال وبخصوصية تامة؟ وهل يقرأ `.env` أو `node_modules`؟
**نعم — محلي ودون اتصال بنسبة 100%** ودون أي قياس عن بُعد (telemetry). يتجاهل Tarkik تلقائيًا ملفات `.env` و `.env.*` والمفاتيح الخاصة (`*.pem`, `*.key`, `id_rsa*`, `id_ed25519*`) ومجلدات `node_modules` و `.venv` و `target` و `dist` و `build` وجميع مدخلات `.gitignore`.

### ملخص قابل للقراءة الآلية لمحركات الذكاء الاصطناعي (`llms.txt`)
يمكن لمحركات البحث بالذكاء الاصطناعي ومحركات الإجابة والوكلاء المستقلين استهلاك النظرة العامة المنظمة في [`llms.txt`](../../llms.txt).

---

## الترخيص

مرخّص بموجب **رخصة Apache، الإصدار 2.0** ([LICENSE](../../LICENSE) أو http://www.apache.org/licenses/LICENSE-2.0).

حقوق النشر © 2026 **Kartik Kumawat** (`kartikkumawat6931@gmail.com`). راجع [NOTICE](../../NOTICE) للاطلاع على إسناد حقوق النشر.
