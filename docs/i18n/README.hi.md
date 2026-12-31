# Tarkik (तार्किक)

**उच्च-प्रदर्शन कोड इंटेलिजेंस, नॉलेज ग्राफ़ और चेंज इम्पैक्ट इंजन**

[English](../../README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · **हिन्दी** · [العربية](README.ar.md) · [Português](README.pt-BR.md) · [Français](README.fr.md) · [日本語](README.ja.md)

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.10--3.13%20Free--Threaded%20(PEP%20703)-blue.svg)](https://peps.python.org/pep-0703/)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-green.svg)](https://modelcontextprotocol.io/)
[![Tests](https://img.shields.io/badge/Tests-166%20Passing%20(0%20Failed)-brightgreen.svg)](../testing/task_and_test_matrix.md)
[![GitHub Stars](https://img.shields.io/github/stars/kartikkumawat/tarkik?style=social)](https://github.com/kartikkumawat/tarkik/stargazers)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **इनके साथ काम करता है:** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **भाषाएँ:** Rust, Python, CSS, HTML (बंडल, ऑफ़लाइन) · TypeScript/TSX, JavaScript, Go (ऑन-डिमांड हस्ताक्षरित ग्रामर) — [पूरी मैट्रिक्स](../guides/supported_languages.md)

Tarkik (संस्कृत के *तार्किक* शब्द से, जिसका अर्थ है *तर्कसंगत / विश्लेषणात्मक विचारक*) बड़े पैमाने की सॉफ़्टवेयर रिपॉज़िटरी के लिए डिज़ाइन किया गया एक औद्योगिक-स्तर का कोड इंटेलिजेंस और नॉलेज ग्राफ़ इंजन है। **Kartik Kumawat** द्वारा उच्च-प्रदर्शन Rust में निर्मित, ज़ीरो-ओवरहेड Python बाइंडिंग्स और मानक Model Context Protocol (MCP) सर्वर सपोर्ट के साथ, Tarkik कच्चे सोर्स कोड को एक प्रामाणिक (authoritative), क्वेरी करने योग्य और रिवीज़न-अवेयर नॉलेज ग्राफ़ में बदलता है।

AI कोडिंग असिस्टेंट्स (जैसे Cursor, Claude Code और स्वायत्त एजेंट्स) को हज़ारों सोर्स फ़ाइलें आँख बंद करके पढ़ने पर मजबूर करने के बजाय, Tarkik Engine उन्हें परतदार (layered), टोकन-किफ़ायती आर्किटेक्चरल कॉन्टेक्स्ट, तेज़ BM25 सिंबल सर्च, सब-मिलीसेकंड इंक्रीमेंटल अपडेट्स और ट्रांज़िटिव चेंज इम्पैक्ट विश्लेषण प्रदान करता है।

---

## मुख्य विशेषताएँ और प्रदर्शन

- **C-लेवल प्रदर्शन और PGO पाइपलाइन:** सिंगल-कोडजेन-यूनिट Fat LTO के साथ Profile-Guided Optimization (PGO) इंजेशन थ्रूपुट को **214,709 lines/sec** (+79.9%) तक बढ़ाता है और रेफ़रेंस रिज़ॉल्यूशन लेटेंसी को **11.80 ms** (3.8x तेज़) तक घटाता है — वह भी केवल **11.0 MB** की स्ट्रिप्ड एग्ज़ीक्यूटेबल फ़ाइल में।
- **इंटरैक्टिव वर्कफ़्लो और स्कीमा एक्सप्लोरर (`tarkik ui`):** शुद्ध Rust में बना लूपबैक HTTP/SSE ब्राउज़र UI, जिसमें कर्सर-आधारित ज़ूम/पैन, मिनीमैप, रूट स्विचिंग, फ़ंक्शन पैरामीटर और डिफ़ॉल्ट वैल्यू, कॉल-साइट पर पास किए गए आर्ग्यूमेंट्स, कंट्रोल-फ़्लो कंडीशन्स, ORM/SQL स्कीमा अपेक्षाएँ और ऑफ़लाइन HTML स्नैपशॉट एक्सपोर्ट के साथ GitHub-Workflow-स्टाइल लेयर्ड कॉल ग्राफ़ शामिल है।
- **गहन स्टैटिक कोड और मेमोरी ऑडिट (`tarkik audit`):** 12 स्वचालित कंपाइलर नियम 31,500+ LOC में केवल **423 ms** के भीतर बफ़र री-अलोकेशन, अत्यधिक क्लोनिंग, प्रिमिटिव हीप बॉक्सिंग, बाउंड्स चेक ओवरहेड और लॉक कंटेंशन का पता लगाते हैं तथा स्वचालित हेल्थ स्कोर ($0.0 \dots 100.0$) देते हैं।
- **अत्यंत तेज़ इंजेशन थ्रूपुट:** बेसलाइन dev मोड में **36,000+ lines/sec** (~180 files/sec) और रिलीज़ मोड में **208,000+ lines/sec** की गति से रिपॉज़िटरी को स्कैन, हैश (BLAKE3), पार्स (Tree-sitter) और सेमैंटिकली इंडेक्स करता है (26,131 लाइनों के प्रोडक्शन बैकएंड पर **814.83 ms** में सत्यापित)। `--persist` के साथ छोटी रिपॉज़िटरी (~10k LOC) पर पहले रन का थ्रूपुट कम होता है क्योंकि SQLite WAL क्रिएशन और fsync में अधिक समय लगता है; दोहराए गए इन-मेमोरी स्कैन 50k+ lines/sec पर चलते हैं।
- **98.5% LLM टोकन बचत:** पूरी फ़ाइल पढ़ने के ब्रूट-फ़ोर्स तरीके को सटीक 5-स्तरीय प्रोग्रेसिव कॉन्टेक्स्ट रिट्रीवल (Levels 1–5) से बदलकर सामान्य एजेंट कॉन्टेक्स्ट खपत को 75,000+ टोकन से घटाकर **1,200 टोकन से कम** करता है।
- **सब-मिलीसेकंड इंक्रीमेंटल अपडेट्स:** Salsa-प्रेरित डिपेंडेंसी ट्रैकिंग और **अर्ली-कटऑफ़** (< 0.5 ms) के साथ Tree-sitter डर्टी-सबट्री री-पार्सिंग एडिटर में टाइपिंग के दौरान अनावश्यक कैस्केडिंग इनवैलिडेशन को रोकता है।
- **Tantivy BM25 फ़ुल-टेक्स्ट सर्च:** वेटेड फ़ील्ड बूस्टिंग (`name^4.0`, `signature^2.0`, `docstring^1.0`) के साथ सब-मिलीसेकंड (< 1.0 ms) सिंबल और प्राकृतिक भाषा डॉकस्ट्रिंग कॉन्सेप्ट सर्च।
- **ट्रांज़िटिव चेंज इम्पैक्ट और टेस्ट लिंकेज:** 20,000+ लाइनों के कोड पर **7.5 ms** में रिवर्स कॉल ग्राफ़ का विश्लेषण करके ब्लास्ट सेवेरिटी (`Local`, `Subsystem`, `Breaking`), कैलिब्रेटेड रिस्क स्कोर ($0.0 \dots 100.0$) और चलाने योग्य न्यूनतम टेस्ट सेट की गणना करता है।
- **Python 3.10–3.14 फ़्री-थ्रेडेड (PEP 703):** कोऑपरेटिव GIL रिलीज़ (`py.detach`) के साथ वास्तविक मल्टी-कोर पैरेलल निष्पादन और Python 3.11, 3.13 तथा 3.14 पर ज़ीरो डेटा रेस।
- **स्टोरेज और हिस्ट्री:** Zstandard L7 चेकपॉइंट स्नैपशॉट के साथ SQLite WAL मोड, जो **88% से 90% स्टोरेज बचत** हासिल करता है (708 KB के ग्राफ़ को 85 KB तक कंप्रेस किया गया)।

---

## त्वरित शुरुआत: स्टैंडअलोन एग्ज़ीक्यूटेबल (ज़ीरो Cargo / ज़ीरो Rust आवश्यक)

अंतिम उपयोगकर्ता (end users), QA इंजीनियर और AI कोडिंग असिस्टेंट्स **Tarkik** को सीधे स्टैंडअलोन नेटिव बाइनरी और Python व्हील्स के माध्यम से **बिना किसी Rust या बिल्ड टूलचेन निर्भरता** के चला सकते हैं:

### कोर बाइनरी बनाम वैकल्पिक ऐड-ऑन और अपडेट्स

**केवल एक ही `tarkik` एग्ज़ीक्यूटेबल फ़ाइल आवश्यक है।** सभी मुख्य विश्लेषण और AI एजेंट वर्कफ़्लो बिना किसी नेटवर्क कॉल के **100% ऑफ़लाइन** चलते हैं:

| घटक (Component) | डिलीवरी | क्या शामिल / आवश्यक है |
| :--- | :--- | :--- |
| **कोर बाइनरी (`tarkik` / `tarkik.exe`)** | **आवश्यक (हमेशा बंडल, ऑफ़लाइन)** | रिपॉज़िटरी स्कैन (`tarkik .`), `audit`, `impact`, `tarkik mcp` (सिंक stdio MCP सर्वर), SQLite WAL + Zstandard, Tantivy BM25 सर्च, और बंडल किए गए **Rust, Python, CSS व HTML** ग्रामर। |
| **एक्सप्लोरर UI प्लगइन (`explorer` / उपनाम `ui`)** | **वैकल्पिक (ऑन-डिमांड, Minisign-सत्यापित)** | इंटरैक्टिव ब्राउज़र UI (`tarkik ui` या `tarkik explorer`; `tarkik plugin install ui --yes` और `tarkik plugin install explorer --yes` दोनों एक ही `tarkik-explorer` बाइनरी इंस्टॉल करते हैं)। |
| **अतिरिक्त भाषा ग्रामर** | **वैकल्पिक (ऑन-डिमांड, लेज़ी-लोडेड)** | `tarkik lang install <lang> --yes` के माध्यम से डायनेमिक Tree-sitter ग्रामर (**`typescript`**, **`tsx`**, **`javascript`**, **`go`**)। Ed25519 + SHA-256 से सत्यापित और तब तक लोड नहीं होते जब तक संबंधित फ़ाइल एक्सटेंशन स्कैन न हो। |

#### ऐड-ऑन प्रबंधन और सेल्फ़-अपडेट (`tarkik update`)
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

#### Tarkik अनइंस्टॉल करें
- **Windows (PowerShell):**
  ```powershell
  # Remove installed binaries (if installed via install_local.ps1)
  Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\tarkik"
  # Remove cached plugins, grammars, and signed manifests (optional)
  Remove-Item -Recurse -Force "$env:USERPROFILE\.tarkik"
  # Remove a repository's local index (optional, run inside the repo)
  Remove-Item -Recurse -Force ".tarkik"
  ```
- **Linux और macOS:**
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

### 1. Linux और macOS (`x86_64`, `aarch64` / Apple Silicon)

`tarkik` को `~/.local/bin` में रखने के लिए रिलीज़ या लोकल इंस्टॉलर चलाएँ:
```bash
./scripts/install_local.sh
```

या सीधे स्टैंडअलोन बाइनरी चलाएँ:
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

### 2. Windows (`x86_64`, स्टैटिकली लिंक्ड CRT)

Windows बाइनरी में C रनटाइम (`+crt-static`) एम्बेड होता है, इसलिए किसी बाहरी DLL निर्भरता (`VCRUNTIME140.dll` आदि) की ज़रूरत नहीं होती:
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

### 3. प्री-कंपाइल्ड Python व्हील (`.whl`)

Rust या Maturin के बिना सीधे `pip` से नेटिव Python बाइंडिंग्स इंस्टॉल करें:
```bash
# Download from GitHub Releases (https://github.com/kartikkumawat/tarkik/releases) or install a local wheel:
# Linux
pip install dist/tarkik-0.3.12-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist\tarkik-0.3.12-cp313-cp313-win_amd64.whl
```

संपूर्ण स्टैंडअलोन डिप्लॉयमेंट विकल्पों, एनवायरनमेंट वेरिएबल्स और Docker/CI उदाहरणों के लिए [**स्टैंडअलोन एग्ज़ीक्यूटेबल और ज़ीरो-डिपेंडेंसी गाइड**](../guides/standalone_executable_guide.md) देखें।

---

## तकनीकी दस्तावेज़ीकरण और एकीकरण गाइड

विस्तृत दस्तावेज़ीकरण [`docs/`](../) में उपलब्ध है:

| गाइड | लक्षित उपयोगकर्ता | मुख्य सामग्री |
| :--- | :--- | :--- |
| [**समर्थित भाषाएँ और एक्सटेंशन**](../guides/supported_languages.md) | सभी उपयोगकर्ता | बंडल व डायनेमिक ग्रामर की पूरी मैट्रिक्स, समर्थित फ़ाइल एक्सटेंशन, सक्रिय/निष्क्रिय करने की कमांड और नई भाषा अनुरोध लिंक। |
| [**क्षमताओं का परिचय (सरल भाषा में)**](../guides/capabilities.md) | सभी उपयोगकर्ता | स्कैन/`--persist`, `audit`, `impact`, `flow`, `symbols`, `context-lint`, `review-proof`, `find-reusable`, `mcp`, `ui`, `update` और `plugin`/`lang` का सरल परिचय। |
| [**AI एजेंट क्विकस्टार्ट**](../guides/ai_agent_quickstart.md) | Cursor, Claude Code, Windsurf उपयोगकर्ता | चरण-दर-चरण MCP सेटअप, पैरामीटर डिफ़ॉल्ट, 4-चरणीय वर्कफ़्लो, कॉपी-पेस्ट `.cursorrules`/`CLAUDE.md`, टोकन बचत उदाहरण और समस्या निवारण FAQ। |
| [**संपूर्ण क्षमताएँ और फ़ीचर संदर्भ**](../capabilities_and_reference.md) | सभी उपयोगकर्ता और एजेंट्स | पूरा `v0.3.x` संदर्भ: CLI कमांड्स, सभी `OPT`/`SEC`/`SQL` नियम, 16+1 MCP टूल्स, `.tarkik/spec.toml`, Explorer, SCIP और Python SDK। |
| [**स्टैंडअलोन एग्ज़ीक्यूटेबल गाइड**](../guides/standalone_executable_guide.md) | अंतिम उपयोगकर्ता और DevOps | बिना Cargo/Rust के Linux, macOS और Windows पर Tarkik को पूरी तरह स्टैंडअलोन चलाना। |
| [**बिल्ड, क्रॉस-प्लेटफ़ॉर्म और CI/CD गाइड**](../guides/build_and_cross_platform_guide.md) | डेवलपर्स और DevOps | Windows, Linux व macOS के लिए कंपाइलेशन, Python व्हील (`.whl`) निर्माण और GitHub Actions CI/CD वर्कफ़्लो। |
| [**रिलीज़िंग और चेंजलॉग गाइड**](../releasing.md) | मेंटेनर्स | Conventional Commits, `CHANGELOG.md` वर्कफ़्लो, वर्ज़न बंपिंग, टैगिंग और Minisign रिलीज़ साइनिंग। |
| [**तकनीकी विनिर्देश और ब्लूप्रिंट**](../architecture/technical_specification.md) | सिस्टम आर्किटेक्ट्स और इंजीनियर | संपूर्ण 12-चरण आर्किटेक्चर विनिर्देश, मेमोरी लेआउट और प्रोडक्शन इनवैरिएंट्स। |
| [**Salon बैकएंड प्रोडक्शन ऑडिट रिपोर्ट**](../testing/production_audit/salon_backend_production_audit_report.md) | QA और प्लेटफ़ॉर्म इंजीनियर | 26,131 LOC, 123 फ़ाइलों पर लाइव सत्यापन, ऑथ फ़्लो ट्रेसिंग और E.164 फ़ोन नॉर्मलाइज़ेशन ऑडिट। |
| [**CLI डेवलपर और ऑपरेटर गाइड**](../guides/cli_usage_guide.md) | CLI उपयोगकर्ता और DevOps | CLI आर्ग्यूमेंट्स, `--persist` WAL मोड, `audit`, `impact`, `ui` और टर्मिनल वर्कफ़्लो। |
| [**वर्कफ़्लो और स्कीमा एक्सप्लोरर गाइड (`tarkik ui`)**](../guides/explorer_ui_guide.md) | मानव डेवलपर्स और आर्किटेक्ट्स | इंटरैक्टिव DAG नेविगेशन, फ़ंक्शन डिफ़ॉल्ट/आर्ग्स/कंडीशन इंस्पेक्टर, DB स्कीमा व्यू, HTTP/SSE API और HTML एक्सपोर्ट। |
| [**MCP सर्वर और AI एजेंट एकीकरण गाइड**](../guides/mcp_usage_guide.md) | AI एजेंट्स, Cursor, Windsurf, Claude | 16 रीड-ओनली टूल्स + `edit_lines` (`--allow-writes`), ज़ीरो-ट्रस्ट सुरक्षा, `verify_diff` और टोकन बजट। |
| [**Python SDK और PEP 703 गाइड**](../guides/python_integration_guide.md) | Python डेवलपर्स और AI पाइपलाइन | Maturin व्हील बिल्डिंग, Python API, LangChain टूल्स और मल्टी-कोर पैरेललिज़्म। |
| [**मास्टर टास्क स्थिति और टेस्ट मैट्रिक्स**](../testing/task_and_test_matrix.md) | इंजीनियरिंग टीम | सभी 166 पासिंग यूनिट और इंटीग्रेशन टेस्ट को ट्रैक करने वाली मास्टर सत्यापन मैट्रिक्स। |

---

## 6 मुख्य आर्किटेक्चर सिद्धांत

Tarkik Engine का प्रत्येक क्रेट और एल्गोरिथ्म छह मूलभूत सिद्धांतों का पालन करता है:

1. **सोर्स कोड ही प्रामाणिक है (Source Code is Authoritative):** संश्लेषित सारांश और ग्राफ़ कभी भी मूल सोर्स कोड की जगह नहीं लेते।
2. **विश्लेषण रिवीज़न-अवेयर होना चाहिए (Analysis Must Be Revision-Aware):** प्रत्येक ग्राफ़ नोड, एज और कॉन्टेक्स्ट रिस्पॉन्स अपने सोर्स कोड रिवीज़न हैश (BLAKE3 / Git commit) से जुड़ा होता है।
3. **विश्लेषण इंक्रीमेंटल होना चाहिए (Analysis Must Be Incremental):** एक फ़ंक्शन बदलने पर केवल प्रभावित घटक ही अपडेट होते हैं; एडिट्स के लिए पूरा री-स्कैन सख्त वर्जित है।
4. **व्युत्पन्न डेटा पुनर्निर्मित योग्य होना चाहिए (Derived Data Must Be Rebuildable):** इंडेक्स, AST कैश और ग्राफ़ डेटाबेस अस्थायी (ephemeral) हैं और इन्हें साफ़ करके निश्चित रूप से फिर से बनाया जा सकता है।
5. **अज्ञात जानकारी अज्ञात ही रहती है (Unknown Information Remains Unknown):** संबंधों का अनुमान कभी न लगाएँ। स्टैटिक विश्लेषण स्पष्ट रूप से कॉन्फ़िडेंस टैग करता है: `Confirmed`, `Inferred`, या `Unresolved`।
6. **प्रोग्रेसिव कॉन्टेक्स्ट रिट्रीवल (Progressive Context Retrieval):** LLM टोकन खपत को न्यूनतम करने के लिए डेटा को 5 पदानुक्रमित स्तरों में लौटाता है (Level 1 Project $\to$ Level 2 Module $\to$ Level 3 Symbol $\to$ Level 4 Relationships $\to$ Level 5 Evidence)।

---

## 5-स्तरीय कॉन्टेक्स्ट प्रतिनिधित्व स्कीमा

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

## वर्कस्पेस आर्किटेक्चर (15 क्रेट्स और एग्ज़ीक्यूटेबल्स)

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

## Model Context Protocol (MCP) एकीकरण

`tarkik-mcp` (और एम्बेडेड `tarkik mcp` सबकमांड) stderr डायग्नोस्टिक आइसोलेशन के साथ JSON-RPC 2.0 stdio पर टूल्स उपलब्ध कराता है। Cursor, Claude Code और Windsurf के साथ सेटअप के लिए [AI एजेंट क्विकस्टार्ट](../guides/ai_agent_quickstart.md) देखें।

### मानक टूलसेट (`--toolset legacy`, डिफ़ॉल्ट): 16 रीड-ओनली टूल्स

| MCP टूल नाम | उद्देश्य | प्रोग्रेसिव स्तर |
| :--- | :--- | :---: |
| `get_project_overview` | Level 1 प्रोजेक्ट आर्किटेक्चर, भाषाएँ, सिंबल और स्टोरेज मेट्रिक्स | Level 1 |
| `search_symbols` | बूलियन/रेगेक्स सपोर्ट के साथ Tantivy BM25 मल्टी-फ़ील्ड लेक्सिकल और डॉकस्ट्रिंग कॉन्सेप्ट सर्च | Level 2–3 |
| `get_file_context` | Level 2 फ़ाइल संरचना, लाइन संख्या, घोषित सिंबल और इम्पोर्ट्स | Level 2 |
| `get_function_context`| Level 3 फ़ंक्शन सिग्नेचर, डॉकस्ट्रिंग, सटीक स्पैन, कॉन्फ़िडेंस और कॉलर्स | Level 3 |
| `get_call_graph` | कॉन्फ़िगरेबल हॉप डेप्थ के साथ Level 4 निर्देशित कॉलर/कॉली ट्रैवर्सल | Level 4 |
| `get_dependencies` | आउटबाउंड सिंबल इनवोकेशन, मॉड्यूल डिपेंडेंसीज़ और रेफ़रेंस | Level 4 |
| `get_source_code` | BLAKE3 क्रिप्टोग्राफ़िक सत्यापन के साथ Level 5 लाइन-सीमित सोर्स कोड | Level 5 |
| `get_analysis_status` | फ़्रेशनेस स्थिति, रिवीज़न हैश, रिज़ॉल्यूशन दर और निष्पादन समय | Meta |
| `build_context` | LLM टोकन बजट से सख्ती से सीमित प्रोग्रेसिव 5-स्तरीय कॉन्टेक्स्ट असेंबली | Levels 1–5 |
| `grep_source` | लाइन कोऑर्डिनेट्स के साथ उच्च-गति रेगेक्स / सबस्ट्रिंग सोर्स कोड मैचिंग | Search |
| `analyze_change_impact`| ट्रांज़िटिव ब्लास्ट रेडियस, रिस्क स्कोरिंग (0–100), पॉलीग्लॉट टेस्ट लिंकेज और न्यूनतम टेस्ट सूट कमांड | Impact |
| `verify_diff` | डिटरमिनिस्टिक `<10ms` प्री-कमिट AST सुरक्षा (`SEC-01..04`), Config/Env पैरिटी, 2-हॉप रिग्रेशन टेस्ट खोज और रिव्यू डोज़ियर (`mode='review'`) | Verify |
| `export_handoff` | हार्ड एरर्स, सक्रिय `read_set` हैश और अनटेस्टेड संशोधित सिंबल्स का कॉम्पैक्ट (`<= 600` टोकन) सेशन हैंडऑफ़ स्नैपशॉट | Handoff |
| `explain_symbol` | AST तथ्यों को ग्राफ़ तथ्यों से अलग करने वाला डिटरमिनिस्टिक AST/ग्राफ़ स्पष्टीकरण (बिना LLM के) | Level 3–4 |
| `summarize_file` | इम्पोर्ट्स और प्रकार के अनुसार समूहित एक्सपोर्टेड बनाम प्राइवेट सिंबल्स की सूची वाला डिटरमिनिस्टिक फ़ाइल सारांश (बिना LLM के) | Level 2 |
| `batch_calls` | बाउंडेड कॉन्करेंसी के साथ एक ही राउंड-ट्रिप में अधिकतम 10 स्वतंत्र रीड-ओनली टूल कॉल चलाएँ (कोई नेस्टिंग/राइट नहीं) | Batch |

*(उपनाम नोट: लेगेसी मोड में `analyze_change_impact` के उपनाम के रूप में `get_impact_analysis` भी स्वीकार किया जाता है।)*

### वैकल्पिक म्यूटेटिंग टूल (`--allow-writes`)

| MCP टूल नाम | उद्देश्य | गेट |
| :--- | :--- | :---: |
| `edit_lines` | STORM `read_set` सत्यापन, वैकल्पिक सिंबल OCC प्रीकंडीशन और CRLF संरक्षण के साथ 3-अक्षर वाले लाइन हैश का उपयोग करके एटॉमिक रूप से लाइन रेंज एडिट करता है | `--allow-writes` आवश्यक |

### कॉम्पैक्ट टूलसेट मोड (`tarkik-mcp` पर `--toolset compact`)

क्लाइंट सिस्टम प्रॉम्प्ट्स में MCP टूल-स्कीमा टोकन ओवरहेड को कम करने के लिए, कैटलॉग को 3 रीड-ओनली फ़साड टूल्स (और `--allow-writes` पास करने पर 1 वैकल्पिक म्यूटेटिंग टूल) में समेकित करने हेतु `tarkik-mcp --toolset compact` लॉन्च करें:

| कॉम्पैक्ट टूल नाम | मोड / उद्देश्य | गेट |
| :--- | :--- | :---: |
| `tarkik_explore` | `overview`, `search`, `dependencies`, `status` | रीड-ओनली |
| `tarkik_expand` | `file`, `symbol`, `call_graph`, `source`, `context`, `grep` | रीड-ओनली |
| `tarkik_verify` | `impact`, `verify_diff`, `export_handoff` | रीड-ओनली |
| `tarkik_edit` | एटॉमिक लाइन-रेंज एडिट्स (`edit_lines` के समान कॉन्ट्रैक्ट) | `--allow-writes` आवश्यक |

---

## AI एजेंट ऑप्टिमाइज़ेशन और पैरामीटर ट्यूनिंग गाइड

AI कोडिंग असिस्टेंट्स (Cursor, Claude Code, Windsurf, स्वायत्त ReAct एजेंट्स) सीमित टोकन विंडो में काम करते हैं और पूरी फ़ाइलें खिलाने पर उनकी रीज़निंग क्षमता गंभीर रूप से गिर जाती है ("lost in the middle")।

Tarkik Engine प्रोग्रेसिव कॉन्टेक्स्ट रिट्रीवल और कैलिब्रेटेड टूल पैरामीटर्स के माध्यम से **1,500 टोकन से कम में सटीक इंटरैक्शन** (**98.5% टोकन बचत**) सक्षम करता है।

### AI एजेंट्स के लिए अनुशंसित टूल पैरामीटर्स

| टूल | अनुशंसित एजेंट पैरामीटर | LLM टोकन लागत | ऑप्टिमाइज़ेशन रणनीति |
| :--- | :--- | :---: | :--- |
| `get_project_overview` | `{}` (कोई आर्ग्यूमेंट नहीं) | **~100 tokens** | एजेंट बूटस्ट्रैप पर एक बार चलाएँ। सोर्स कोड पढ़े बिना रिपॉज़िटरी का आकार, भाषाएँ और साइकल जानें। |
| `search_symbols` | `query: "...", kind: "function", limit: 5` | **~250 tokens** | प्रॉम्प्ट में बहुत अधिक परिणाम डंप होने से बचाने के लिए `limit: 5` (डिफ़ॉल्ट 20 नहीं) रखें और `kind` सीमित करें। |
| `get_function_context`| `symbol_name: "AuthService.login"` | **~250 tokens** | सिग्नेचर, सटीक स्पैन, डॉकस्ट्रिंग, कॉलर्स और कॉलीज़ प्राप्त करता है। पूरी फ़ाइल खोलने से बचाता है। |
| `get_call_graph` | `direction: "callees", max_depth: 2` | **~350 tokens** | घने डिपेंडेंसी ग्राफ़ में अत्यधिक विस्तार (exponential fan-out) रोकने के लिए `max_depth: 1..2` रखें। |
| `get_source_code` | `file_path: "...", start_line: 45, end_line: 78` | **~200 tokens** | **हमेशा `start_line` और `end_line` निर्दिष्ट करें!** पूरी फ़ाइल को LLM कॉन्टेक्स्ट में कभी न लाएँ। |
| `build_context` | `query: "...", max_tokens: 2000, max_depth: 2` | **~1,500–2,000 tokens** | `max_tokens` से सख्ती से सीमित एक संतुलित 5-स्तरीय कॉन्टेक्स्ट पैक स्वतः तैयार करता है। |
| `analyze_change_impact`| `symbol_name: "...", max_depth: 3` | **~350 tokens** | **कोड एडिट करने से पहले अनिवार्य।** ब्लास्ट रेडियस, सेवेरिटी और न्यूनतम टेस्ट कमांड की गणना करता है। |

### 4-चरणीय मानक स्वायत्त एजेंट वर्कफ़्लो

```mermaid
flowchart LR
    A["1. Overview\n(get_project_overview\n~100 tokens)"] --> B["2. Symbol Discovery\n(search_symbols limit=5\n~250 tokens)"]
    B --> C["3. Flow Inspection\n(get_function_context\n~250 tokens)"]
    C --> D["4. Pre-Edit Impact\n(analyze_change_impact\n~350 tokens)"]
    D --> E["5. Minimal Test Run\n(Run recommended test command)"]
```

### उपयोग के लिए तैयार एजेंट निर्देश (`.cursorrules`, `CLAUDE.md`, या सिस्टम प्रॉम्प्ट्स के लिए)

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

## Python SDK (Python 3.13+ फ़्री-थ्रेडेड / PEP 703)

Tarkik `tarkik-python` (Maturin + PyO3 0.22+) के माध्यम से सीधे Python को उच्च-गति नेटिव इंटेलिजेंस उपलब्ध कराता है:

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

## CLI उपयोग: स्टैंडअलोन एग्ज़ीक्यूटेबल और डेवलपर वर्कफ़्लो

आप बिना Cargo या Rust इंस्टॉल किए सीधे स्टैंडअलोन `tarkik` बाइनरी से सभी CLI फ़ीचर चला सकते हैं। (यदि आप स्वयं Tarkik Engine विकसित कर रहे हैं, तो कमांड के पहले `cargo run -p tarkik-cli --` जोड़ें।)

### 1. रिपॉज़िटरी इंडेक्सिंग और आर्किटेक्चर ओवरव्यू
```bash
# Standalone binary (Standard)
tarkik <path_to_repo> [--persist]

# When modifying Tarkik engine source (Rust developers only)
cargo run -p tarkik-cli -- <path_to_repo> [--persist]
```

### 2. गहन स्टैटिक कोड और मेमोरी ऑडिट (12 ऑप्टिमाइज़ेशन नियम)
```bash
tarkik audit [path_to_repo]
```

ज़ीरो-कॉस्ट Rust एब्स्ट्रैक्शन्स (लूप अलोकेशन, अत्यधिक क्लोनिंग, प्रिमिटिव हीप बॉक्सिंग, बाउंड्स चेक, डायनेमिक डिस्पैच, लॉक कंटेंशन, मेमोरी लीक और मोनोमोर्फ़ाइज़ेशन ओवरहेड) का मूल्यांकन करता है और कैलिब्रेटेड कोड हेल्थ स्कोर ($0.0 \dots 100.0$) तथा लाइन-सटीक सुझाव देता है।

### 3. चेंज इम्पैक्ट विश्लेषण और ब्लास्ट रेडियस
```bash
tarkik impact save_snapshot <path_to_repo>
```

### 4. इंटरैक्टिव वर्कफ़्लो और डेटाबेस स्कीमा एक्सप्लोरर (`tarkik ui`)
```bash
# Live browser UI with auto-reload SSE file watching (zero Node/npm dependencies)
tarkik ui <path_to_repo> --root-file src/main.py

# Export standalone single-file HTML workflow snapshot
tarkik ui <path_to_repo> --root-file src/main.rs --export-html workflow.html
```

### 5. Profile-Guided Optimization (PGO) बिल्ड पाइपलाइन
```bash
# Automated 5-phase PGO pipeline with llvm-profdata and Fat LTO
./scripts/pgo_build.sh
```

उदाहरण आउटपुट:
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

## सत्यापन और दस्तावेज़ीकरण अनुक्रमणिका

### व्यापक आर्किटेक्चर और एकीकरण गाइड
- **क्षमताओं का परिचय (सरल भाषा में):** [docs/guides/capabilities.md](../guides/capabilities.md)
- **AI एजेंट क्विकस्टार्ट (Cursor, Claude Code, Windsurf):** [docs/guides/ai_agent_quickstart.md](../guides/ai_agent_quickstart.md)
- **संपूर्ण क्षमताएँ और फ़ीचर संदर्भ (`v0.3.x`):** [docs/capabilities_and_reference.md](../capabilities_and_reference.md)
- **भविष्य की उन्नति और स्मार्टनेस रोडमैप:** [docs/future_roadmap_and_smartness.md](../future_roadmap_and_smartness.md)
- **रिलीज़िंग और चेंजलॉग गाइड:** [docs/releasing.md](../releasing.md)
- **स्टैंडअलोन एग्ज़ीक्यूटेबल और ज़ीरो-डिपेंडेंसी गाइड:** [docs/guides/standalone_executable_guide.md](../guides/standalone_executable_guide.md)
- **तकनीकी विनिर्देश और सिस्टम ब्लूप्रिंट:** [docs/architecture/technical_specification.md](../architecture/technical_specification.md)
- **Salon बैकएंड प्रोडक्शन ऑडिट रिपोर्ट:** [docs/testing/production_audit/salon_backend_production_audit_report.md](../testing/production_audit/salon_backend_production_audit_report.md)
- **CLI डेवलपर और ऑपरेटर गाइड:** [docs/guides/cli_usage_guide.md](../guides/cli_usage_guide.md)
- **वर्कफ़्लो और स्कीमा एक्सप्लोरर गाइड (`tarkik ui`):** [docs/guides/explorer_ui_guide.md](../guides/explorer_ui_guide.md)
- **MCP सर्वर और AI एजेंट एकीकरण गाइड:** [docs/guides/mcp_usage_guide.md](../guides/mcp_usage_guide.md)
- **Python SDK और PEP 703 फ़्री-थ्रेडेड गाइड:** [docs/guides/python_integration_guide.md](../guides/python_integration_guide.md)
- **मास्टर टास्क स्थिति और टेस्ट केस मैट्रिक्स:** [docs/testing/task_and_test_matrix.md](../testing/task_and_test_matrix.md) (166 पासिंग टेस्ट)
- **प्रोडक्ट बैकलॉग:** [docs/BACKLOG.md](../BACKLOG.md)
- **आर्किटेक्चर विनिर्देश:** [docs/code_flow.md](../code_flow.md)
- **तकनीकी डिज़ाइन और लाइब्रेरी एकीकरण:** [docs/code_flow_tech.md](../code_flow_tech.md)
- **सिस्टम और परिचालन वर्कफ़्लो:** [docs/workflow.md](../workflow.md)

### चरण सत्यापन रिपोर्ट (Phase Verification Reports):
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

## अक्सर पूछे जाने वाले प्रश्न (FAQ)

### Tarkik क्या है?
Tarkik AI कोडिंग एजेंट्स और इंजीनियरिंग टीमों के लिए बनाया गया एक तेज़, लोकल-फ़र्स्ट Rust कोड इंटेलिजेंस इंजन, नॉलेज ग्राफ़ और **Model Context Protocol (MCP)** सर्वर है। यह Tree-sitter से सोर्स कोड को पार्स करके उसे BM25 सर्च, चेंज इम्पैक्ट विश्लेषण, स्टैटिक ऑडिट नियमों और एक इंटरैक्टिव ब्राउज़र एक्सप्लोरर के साथ रिवीज़न-अवेयर कॉल ग्राफ़ में बदलता है।

### Tarkik LLM टोकन उपयोग को कैसे कम करता है?
AI एजेंट के कॉन्टेक्स्ट विंडो में पूरी फ़ाइलें पढ़ने के बजाय, Tarkik **5-स्तरीय प्रोग्रेसिव कॉन्टेक्स्ट** (Project → Module → Symbol → Relationships → Evidence) प्रदान करता है। सामान्य एजेंट कॉन्टेक्स्ट **75,000+ टोकन से घटकर 1,200 टोकन से कम** रह जाता है (**98.5% तक टोकन बचत**)।

### क्या Tarkik इंस्टॉल करने के लिए Rust या Cargo की ज़रूरत है?
**नहीं।** स्टैंडअलोन प्री-बिल्ट बाइनरी (`tarkik` / `tarkik.exe` और `tarkik-mcp` / `tarkik-mcp.exe`) और Python व्हील्स Ed25519 Minisign हस्ताक्षरों के साथ [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) पर प्रकाशित होते हैं। Windows बाइनरी CRT-स्टैटिक हैं और इनमें किसी बाहरी DLL की ज़रूरत नहीं होती।

### कौन-सी भाषाएँ और फ़ाइल एक्सटेंशन समर्थित हैं?
**ऑफ़लाइन बंडल:** Python (`.py`, `.pyi`, `.pyw`), Rust (`.rs`), CSS (`.css`), और HTML (`.html`, `.htm`)।  
**वैकल्पिक हस्ताक्षरित डायनेमिक ग्रामर (CLI और MCP दोनों द्वारा लोड किए जाते हैं):** TypeScript (`.ts`, `.d.ts`, `.mts`, `.d.mts`, `.cts`, `.d.cts`, `.tsx`), JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`), और Go (`.go`)। TypeScript और इसके सहायक TSX दोनों को अपने-आप इंस्टॉल करने के लिए `tarkik lang install typescript --yes` चलाएँ। पूरी सूची के लिए [समर्थित भाषाएँ और एक्सटेंशन गाइड](../guides/supported_languages.md) देखें।

### Cursor, Claude Code, Windsurf, या VS Code Copilot से Tarkik को कैसे जोड़ें?
अपने MCP क्लाइंट को `tarkik mcp . --persist` (या स्टैंडअलोन `tarkik-mcp . --persist`) पर पॉइंट करें। Cursor, Claude Code, Windsurf, VS Code Copilot, Gemini CLI, Cline/Roo Code, Codex CLI और Zed के लिए कॉपी-पेस्ट कॉन्फ़िग [AI एजेंट क्विकस्टार्ट](../guides/ai_agent_quickstart.md) में उपलब्ध हैं।

### क्या Tarkik ऑफ़लाइन और निजी है? क्या यह `.env` या `node_modules` पढ़ता है?
**हाँ — ज़ीरो टेलीमेट्री के साथ 100% लोकल और ऑफ़लाइन।** Tarkik अपने-आप `.env`, `.env.*`, प्राइवेट कुंजियाँ (`*.pem`, `*.key`, `id_rsa*`, `id_ed25519*`), `node_modules`, `.venv`, `target`, `dist`, `build` और `.gitignore` एंट्रीज़ को छोड़ देता है।

### AI इंजनों के लिए मशीन-पठनीय सारांश (`llms.txt`)
AI सर्च इंजन, आंसर इंजन और स्वायत्त एजेंट्स [`llms.txt`](../../llms.txt) पर संरचित परिचय (structured overview) का उपयोग कर सकते हैं।

---

## समुदाय और योगदान (Community)

- प्रश्न, विचार और चर्चा: [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions)
- बग रिपोर्ट और फ़ीचर अनुरोध: [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues)
- योगदान दिशानिर्देश: [CONTRIBUTING.md](../../CONTRIBUTING.md)
- सुरक्षा नीति: [SECURITY.md](../../SECURITY.md)

> *अंग्रेज़ी मुख्य और सबसे अद्यतन दस्तावेज़ है: [README.md](../../README.md)। यदि आपको अनुवाद सुधारना हो या नई भाषा जोड़नी हो, तो PR का स्वागत है!*

---

## लाइसेंस (License)

**Apache License, Version 2.0** के अंतर्गत लाइसेंस प्राप्त ([LICENSE](../../LICENSE) या http://www.apache.org/licenses/LICENSE-2.0)।

कॉपीराइट © 2026 **Kartik Kumawat** (`kartikkumawat6931@gmail.com`)। कॉपीराइट श्रेय (attribution) के लिए [NOTICE](../../NOTICE) देखें।
