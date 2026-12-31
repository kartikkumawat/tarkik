# Tarkik (तार्किक)

**उच्च-प्रदर्शन कोड इंटेलिजेंस, नॉलेज ग्राफ़ और चेंज इम्पैक्ट इंजन**

[English](../../README.md) · **हिन्दी** · [Español](README.es.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md)

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **इनके साथ काम करता है:** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **भाषाएँ:** Rust, Python, CSS, HTML (बंडल, ऑफ़लाइन) · TypeScript/TSX, JavaScript, Go (ऑन-डिमांड हस्ताक्षरित ग्रामर) — [पूरी सूची](../guides/supported_languages.md)

**Tarkik (तार्किक)** बड़े सॉफ़्टवेयर रिपॉज़िटरी के लिए Rust में बना तेज़ कोड इंटेलिजेंस और नॉलेज ग्राफ़ इंजन है। AI कोडिंग एजेंट्स को हज़ारों फ़ाइलें पूरी पढ़ने के बजाय, Tarkik उन्हें सटीक, परतदार (layered) और टोकन-किफ़ायती संदर्भ, तेज़ सिंबल सर्च, CFG/DFG फ़्लो, डेड-कोड विश्लेषण और चेंज इम्पैक्ट रिपोर्ट देता है।

यह प्रोजेक्ट **100% ऑफ़लाइन**, बिना Node.js निर्भरता के चलता है और इसके सभी रिलीज़ बाइनरी Minisign (Ed25519) से हस्ताक्षरित हैं।

---

## मुख्य विशेषताएँ

- **तेज़ Rust इंजन:** बिना किसी अतिरिक्त बिल्ड टूल के सीधे स्टैंडअलोन बाइनरी से स्कैन और विश्लेषण।
- **98.5% कम AI टोकन:** 5-स्तरीय प्रोग्रेसिव कॉन्टेक्स्ट (Project → Module → Symbol → Relationships → Evidence)।
- **चेंज इम्पैक्ट और रिव्यू प्रूफ़:** रिवर्स कॉल ग्राफ़, ब्लास्ट रेडियस, रिस्क स्कोर और संबंधित टेस्ट की पहचान।
- **डेड-कोड और क्लोन डिटेक्शन:** स्कोप-आधारित रीचैबिलिटी जांच (`why` सबूत और अनरिज़ॉल्व्ड रेफ़रेंस गिनती के साथ) और संरचनात्मक क्लोन डिटेक्शन।
- **JS/TS/Next.js समझ:** `tsconfig.json` / `jsconfig.json` `paths` एलियस, `package.json` `#imports` और कंडीशनल `exports`, तथा Next.js रूट/पेज/लेआउट पहचान।
- **MCP सर्वर और Python बाइंडिंग्स:** Cursor, Claude Code, Copilot और Python 3.10–3.13 (PEP 703) के लिए सीधा एकीकरण।
- **इंटरैक्टिव एक्सप्लोरर (`tarkik ui`):** ब्राउज़र में कॉल ग्राफ़, फ़ंक्शन विवरण और स्कीमा देखें।

---

## त्वरित शुरुआत (Quick Start)

1. [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) से अपने OS (Windows / Linux / macOS) का `tarkik` बाइनरी डाउनलोड करें।
2. रिपॉज़िटरी स्कैन और ऑडिट करें:

```bash
tarkik .
tarkik audit .
tarkik symbols . --limit 50
tarkik impact src/main.rs .
```

3. वैकल्पिक भाषा ग्रामर (TypeScript, TSX, JavaScript, Go) इंस्टॉल करें:

```bash
tarkik lang install typescript --yes
tarkik lang install javascript --yes
tarkik lang install go --yes
tarkik lang list
```

---

## समुदाय और योगदान (Community)

- प्रश्न, विचार और चर्चा: [GitHub Discussions](https://github.com/kartikkumawat/tarkik/discussions)
- बग रिपोर्ट और फ़ीचर अनुरोध: [GitHub Issues](https://github.com/kartikkumawat/tarkik/issues)
- योगदान दिशानिर्देश: [CONTRIBUTING.md](../../CONTRIBUTING.md)
- सुरक्षा नीति: [SECURITY.md](../../SECURITY.md)

> *अंग्रेज़ी मुख्य और सबसे अद्यतन दस्तावेज़ है: [README.md](../../README.md)। यदि आपको अनुवाद सुधारना हो या नई भाषा जोड़नी हो, तो PR का स्वागत है!*
