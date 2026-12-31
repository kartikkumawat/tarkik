# Tarkik (तार्किक)

[English](../../README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [हिन्दी](README.hi.md) · [العربية](README.ar.md) · [Português](README.pt-BR.md) · **Français** · [日本語](README.ja.md)

**Moteur haute performance d'intelligence de code, de graphe de connaissances et d'analyse d'impact des changements**

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.10--3.13%20Free--Threaded%20(PEP%20703)-blue.svg)](https://peps.python.org/pep-0703/)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-green.svg)](https://modelcontextprotocol.io/)
[![Tests](https://img.shields.io/badge/Tests-166%20Passing%20(0%20Failed)-brightgreen.svg)](../testing/task_and_test_matrix.md)
[![GitHub Stars](https://img.shields.io/github/stars/kartikkumawat/tarkik?style=social)](https://github.com/kartikkumawat/tarkik/stargazers)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **Compatible avec :** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **Langages :** Rust, Python, CSS, HTML (intégrés hors ligne) · TypeScript/TSX, JavaScript, Go (grammaires signées à la demande) — [matrice complète](../guides/supported_languages.md)

Tarkik (du sanskrit *Tārkik*, signifiant *Raisonneur logique / analytique*) est un moteur d'intelligence de code et de graphe de connaissances de qualité industrielle conçu pour les grands dépôts logiciels. Développé en Rust haute performance par **Kartik Kumawat**, avec des liaisons Python sans surcharge et le support natif du protocole standard Model Context Protocol (MCP), Tarkik transforme le code source brut en un graphe de connaissances faisant autorité, interrogeable et conscient des révisions.

Au lieu de forcer les assistants de codage IA (tels que Cursor, Claude Code et les agents autonomes) à lire aveuglément des milliers de fichiers source, Tarkik Engine fournit un contexte architectural hiérarchisé et économe en tokens, une recherche rapide de symboles BM25, des mises à jour incrémentales inférieures à la milliseconde et une analyse transitive de l'impact des changements.

---

## Points forts et performances

- **Performances de niveau C et pipeline PGO :** L'optimisation guidée par profil (PGO) associée à la Fat LTO à unité de génération de code unique porte le débit d'ingestion à **214 709 lignes/s** (+79,9 %) et réduit la latence de résolution de références à **11,80 ms** (accélération de 3,8×), le tout dans un exécutable épuré de **11,0 Mo**.
- **Explorateur interactif de workflows et de schémas (`tarkik ui`) :** Interface navigateur pure Rust via HTTP/SSE en boucle locale offrant un graphe d'appels en couches de style GitHub Workflow avec zoom/déplacement ancré sur le curseur, minicarte, changement de racine, paramètres et valeurs par défaut des fonctions, arguments passés aux sites d'appel, conditions de flux de contrôle, attentes de schéma ORM/SQL et export de snapshot HTML hors ligne.
- **Audit statique approfondi du code et de la mémoire (`tarkik audit`) :** 12 règles de compilation automatisées détectent les réallocations de tampons, le clonage excessif, le boxing de primitives sur le tas, la surcharge des vérifications de bornes et la contention de verrous en **423 ms** sur plus de 31 500 lignes de code, avec un score de santé automatisé ($0.0 \dots 100.0$).
- **Débit d'ingestion fulgurant :** Scanne, hache (BLAKE3), analyse (Tree-sitter) et indexe sémantiquement les dépôts à **36 000+ lignes/s** (~180 fichiers/s) en mode développement de base et à **208 000+ lignes/s** en mode release (vérifié sur un backend de production de 26 131 lignes en **814,83 ms**). Sur les petits dépôts (~10 000 lignes) avec `--persist`, le débit lors de la première exécution est plus faible car la création du WAL SQLite et les `fsync` dominent le temps d'exécution ; les scans ultérieurs en mémoire tournent à plus de 50 000 lignes/s.
- **Réduction de 98,5 % des tokens LLM :** Remplace la lecture intégrale et brute des fichiers par une récupération de contexte progressive en 5 niveaux (niveaux 1 à 5), réduisant la consommation typique des agents de plus de 75 000 tokens à **moins de 1 200 tokens**.
- **Mises à jour incrémentales inférieures à la milliseconde :** Le suivi des dépendances inspiré de Salsa et le re-parsing des sous-arbres modifiés par Tree-sitter avec **arrêt précoce (early-cutoff)** (< 0,5 ms) évitent les invalidations en cascade pendant la saisie active dans l'éditeur.
- **Recherche plein texte Tantivy BM25 :** Recherche de symboles et de concepts en langage naturel dans les docstrings en moins d'une milliseconde (< 1,0 ms), avec pondération des champs (`name^4.0`, `signature^2.0`, `docstring^1.0`).
- **Impact transitif des changements et liaison des tests :** Analyse les graphes d'appels inverses en **7,5 ms** sur plus de 20 000 lignes de code, en calculant la gravité de l'impact (`Local`, `Subsystem`, `Breaking`), des scores de risque calibrés ($0.0 \dots 100.0$) et l'ensemble minimal de tests à exécuter.
- **Python 3.10–3.14 Free-Threaded (PEP 703) :** Véritable exécution parallèle multicœur avec libération coopérative du GIL (`py.detach`) et zéro course de données sur Python 3.11, 3.13 et 3.14.
- **Stockage et historique :** SQLite en mode WAL avec snapshots de points de contrôle Zstandard L7 atteignant **88 % à 90 % d'économie de stockage** (graphe de 708 Ko compressé en 85 Ko).

---

## Démarrage rapide : exécutable autonome (sans Cargo ni Rust)

Les utilisateurs finaux, ingénieurs QA et assistants de codage IA exécutent **Tarkik** directement via des binaires natifs autonomes et des wheels Python, **sans aucune dépendance à Rust ni à une chaîne de compilation** :

### Binaire principal vs extensions optionnelles et mises à jour

**Seul l'exécutable `tarkik` est requis.** Tous les workflows d'analyse de base et d'agents IA fonctionnent **100 % hors ligne** sans aucun appel réseau :

| Composant | Distribution | Contenu / Prérequis |
| :--- | :--- | :--- |
| **Binaire principal (`tarkik` / `tarkik.exe`)** | **Requis (toujours inclus, hors ligne)** | Scan de dépôt (`tarkik .`), `audit`, `impact`, `tarkik mcp` (serveur MCP synchrone stdio), SQLite WAL + Zstandard, recherche Tantivy BM25 et grammaires **Rust, Python, CSS et HTML** intégrées. |
| **Plugin UI Explorer (`explorer` / alias `ui`)** | **Optionnel (à la demande, vérifié par Minisign)** | Interface navigateur interactive (`tarkik ui` ou `tarkik explorer` ; `tarkik plugin install ui --yes` et `tarkik plugin install explorer --yes` installent tous deux le même binaire `tarkik-explorer`). |
| **Grammaires de langages supplémentaires** | **Optionnel (à la demande, chargement paresseux)** | Grammaires Tree-sitter dynamiques (**`typescript`**, **`tsx`**, **`javascript`**, **`go`**) via `tarkik lang install <lang> --yes`. Vérifiées avec Ed25519 + SHA-256 et jamais chargées tant qu'une extension de fichier correspondante n'est pas scannée. |

#### Gérer les extensions et la mise à jour automatique (`tarkik update`)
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

#### Désinstaller Tarkik
- **Windows (PowerShell) :**
  ```powershell
  # Remove installed binaries (if installed via install_local.ps1)
  Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\tarkik"
  # Remove cached plugins, grammars, and signed manifests (optional)
  Remove-Item -Recurse -Force "$env:USERPROFILE\.tarkik"
  # Remove a repository's local index (optional, run inside the repo)
  Remove-Item -Recurse -Force ".tarkik"
  ```
- **Linux et macOS :**
  ```bash
  # Remove installed binaries
  rm -f ~/.local/bin/tarkik ~/.local/bin/tarkik-mcp
  # Remove cached plugins, grammars, and signed manifests (optional)
  rm -rf ~/.tarkik
  # Remove a repository's local index (optional, run inside the repo)
  rm -rf .tarkik
  ```
- **SDK Python :**
  ```bash
  pip uninstall tarkik
  ```

### 1. Linux et macOS (`x86_64`, `aarch64` / Apple Silicon)

Exécutez l'installateur de release ou local pour placer `tarkik` dans `~/.local/bin` :
```bash
./scripts/install_local.sh
```

Ou exécutez directement le binaire autonome :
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

### 2. Windows (`x86_64`, CRT lié statiquement)

Les binaires Windows embarquent le runtime C (`+crt-static`) sans aucune dépendance DLL externe (pas besoin de `VCRUNTIME140.dll`) :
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

### 3. Wheel Python précompilée (`.whl`)

Installez les liaisons Python natives directement via `pip` sans Rust ni Maturin :
```bash
# Download from GitHub Releases (https://github.com/kartikkumawat/tarkik/releases) or install a local wheel:
# Linux
pip install dist/tarkik-0.3.12-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist\tarkik-0.3.12-cp313-cp313-win_amd64.whl
```

Pour toutes les options de déploiement autonome, les variables d'environnement et les exemples Docker/CI, consultez le [**Guide de l'exécutable autonome et sans dépendance**](../guides/standalone_executable_guide.md).

---

## Documentation technique et guides d'intégration

Une documentation complète est disponible dans [`docs/`](../) :

| Guide | Public cible | Contenu clé |
| :--- | :--- | :--- |
| [**Langages et extensions pris en charge**](../guides/supported_languages.md) | Tous les utilisateurs | Matrice complète des grammaires intégrées et dynamiques, extensions prises en charge, commandes d'activation/désactivation et lien pour en demander d'autres. |
| [**Aperçu des capacités (langage simple)**](../guides/capabilities.md) | Tous les utilisateurs | Présentation claire de scan/`--persist`, `audit`, `impact`, `flow`, `symbols`, `context-lint`, `review-proof`, `find-reusable`, `mcp`, `ui`, `update` et `plugin`/`lang`. |
| [**Démarrage rapide pour agents IA**](../guides/ai_agent_quickstart.md) | Utilisateurs Cursor, Claude Code, Windsurf | Configuration MCP étape par étape, paramètres par défaut, workflow en 4 étapes, `.cursorrules`/`CLAUDE.md` prêts à copier, exemple concret de réduction de tokens et FAQ de dépannage. |
| [**Référence complète des capacités et fonctionnalités**](../capabilities_and_reference.md) | Tous les utilisateurs et agents | Référence complète `v0.3.x` : commandes CLI, toutes les règles `OPT`/`SEC`/`SQL`, 16+1 outils MCP, `.tarkik/spec.toml`, Explorer, SCIP et SDK Python. |
| [**Guide de l'exécutable autonome**](../guides/standalone_executable_guide.md) | Utilisateurs finaux et DevOps | Exécuter Tarkik de manière totalement autonome sur Linux, macOS et Windows sans Cargo ni Rust. |
| [**Guide de compilation, multiplateforme et CI/CD**](../guides/build_and_cross_platform_guide.md) | Développeurs et DevOps | Compilation pour Windows, Linux et macOS, assemblage de wheels Python (`.whl`) et workflows GitHub Actions CI/CD. |
| [**Guide des versions et du journal des modifications**](../releasing.md) | Mainteneurs | Conventional Commits, workflow `CHANGELOG.md`, incrémentation de version, tagging et signature de release Minisign. |
| [**Spécification technique et plan directeur**](../architecture/technical_specification.md) | Architectes systèmes et ingénieurs | Spécification complète de l'architecture en 12 phases, disposition mémoire et invariants de production. |
| [**Rapport d'audit de production du backend Salon**](../testing/production_audit/salon_backend_production_audit_report.md) | Ingénieurs QA et plateforme | Validation en direct sur 26 131 lignes, 123 fichiers, traçage du flux d'authentification et audit de normalisation téléphonique E.164. |
| [**Guide CLI pour développeurs et opérateurs**](../guides/cli_usage_guide.md) | Utilisateurs CLI et DevOps | Arguments CLI, mode WAL `--persist`, `audit`, `impact`, `ui` et workflows terminal. |
| [**Guide de l'explorateur de workflows et schémas (`tarkik ui`)**](../guides/explorer_ui_guide.md) | Développeurs et architectes | Navigation DAG interactive, inspecteur de valeurs par défaut/arguments/conditions des fonctions, vue du schéma DB, API HTTP/SSE et export HTML. |
| [**Guide du serveur MCP et d'intégration d'agents IA**](../guides/mcp_usage_guide.md) | Agents IA, Cursor, Windsurf, Claude | 16 outils en lecture seule + `edit_lines` (`--allow-writes`), défenses zéro confiance, `verify_diff` et budgets de tokens. |
| [**Guide du SDK Python et PEP 703**](../guides/python_integration_guide.md) | Développeurs Python et pipelines IA | Génération de wheel Maturin, API Python, outils LangChain et parallélisme multicœur. |
| [**Matrice principale des tâches et tests**](../testing/task_and_test_matrix.md) | Équipe d'ingénierie | Matrice de vérification principale suivant l'ensemble des 166 tests unitaires et d'intégration réussis. |

---

## Les 6 principes fondamentaux d'architecture

Chaque crate et algorithme de Tarkik Engine respecte six principes fondateurs :

1. **Le code source fait autorité :** Les résumés et graphes synthétisés ne remplacent jamais le code source original.
2. **L'analyse doit être consciente des révisions :** Chaque nœud, arête et réponse contextuelle est lié au hash de révision de son code source (BLAKE3 / commit Git).
3. **L'analyse doit être incrémentale :** Modifier une fonction ne met à jour que les composants affectés ; les rescans complets sont strictement interdits lors des éditions.
4. **Les données dérivées doivent être reconstructibles :** Les index, caches AST et bases de graphes sont éphémères et peuvent être purgés et reconstruits de façon déterministe.
5. **L'information inconnue reste inconnue :** Ne jamais deviner les relations. L'analyse statique étiquette explicitement la confiance : `Confirmed`, `Inferred` ou `Unresolved`.
6. **Récupération progressive du contexte :** Renvoie les données en 5 niveaux hiérarchiques (Niveau 1 Projet $\to$ Niveau 2 Module $\to$ Niveau 3 Symbole $\to$ Niveau 4 Relations $\to$ Niveau 5 Preuves) afin de minimiser la consommation de tokens LLM.

---

## Schéma de représentation du contexte en 5 niveaux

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

## Architecture du workspace (15 crates et exécutables)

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

## Intégration Model Context Protocol (MCP)

`tarkik-mcp` (et la sous-commande intégrée `tarkik mcp`) expose des outils via JSON-RPC 2.0 sur stdio avec isolation des diagnostics sur stderr. Consultez le [Démarrage rapide pour agents IA](../guides/ai_agent_quickstart.md) pour la configuration avec Cursor, Claude Code et Windsurf.

### Jeu d'outils standard (`--toolset legacy`, par défaut) : 16 outils en lecture seule

| Nom de l'outil MCP | Objectif | Niveau progressif |
| :--- | :--- | :---: |
| `get_project_overview` | Architecture du projet niveau 1, langages, symboles et métriques de stockage | Niveau 1 |
| `search_symbols` | Recherche lexicale et conceptuelle Tantivy BM25 multi-champs dans les docstrings avec support booléen/regex | Niveaux 2–3 |
| `get_file_context` | Structure du fichier niveau 2, nombre de lignes, symboles déclarés et imports | Niveau 2 |
| `get_function_context`| Signature de fonction niveau 3, docstring, plage exacte, niveau de confiance et appelants | Niveau 3 |
| `get_call_graph` | Parcours dirigé appelants/appelés niveau 4 avec profondeur configurable | Niveau 4 |
| `get_dependencies` | Invocations sortantes de symboles, dépendances de modules et références | Niveau 4 |
| `get_source_code` | Lignes de source bornées niveau 5 avec vérification cryptographique BLAKE3 | Niveau 5 |
| `get_analysis_status` | État de fraîcheur, hash de révision, taux de résolution et temps d'exécution | Méta |
| `build_context` | Assemblage progressif de contexte en 5 niveaux strictement borné par le budget de tokens LLM | Niveaux 1–5 |
| `grep_source` | Recherche regex / sous-chaîne haute vitesse dans le code source avec coordonnées de lignes | Recherche |
| `analyze_change_impact`| Rayon d'impact transitif, score de risque (0–100), liaison des tests polyglottes et commande de test minimale | Impact |
| `verify_diff` | Sécurité AST pré-commit déterministe `<10ms` (`SEC-01..04`), parité Config/Env, découverte des tests de régression à 2 sauts et dossier de revue (`mode='review'`) | Vérification |
| `export_handoff` | Snapshot compact de passage de relais de session (`<= 600` tokens) des erreurs bloquantes, hashes `read_set` actifs et symboles modifiés non testés | Relais |
| `explain_symbol` | Explication AST/graphe déterministe séparant les faits AST des faits graphe (sans LLM) | Niveaux 3–4 |
| `summarize_file` | Résumé de fichier déterministe listant les imports et les symboles exportés vs privés regroupés par type (sans LLM) | Niveau 2 |
| `batch_calls` | Exécute jusqu'à 10 appels d'outils en lecture seule indépendants en un seul aller-retour avec concurrence bornée (sans imbrication ni écriture) | Lot |

*(Note sur l'alias : `get_impact_analysis` est également accepté comme alias de `analyze_change_impact` en mode legacy.)*

### Outil de modification optionnel (`--allow-writes`)

| Nom de l'outil MCP | Objectif | Condition |
| :--- | :--- | :---: |
| `edit_lines` | Modifie de façon atomique des plages de lignes à l'aide de hashes de ligne de 3 caractères avec validation STORM `read_set`, préconditions OCC optionnelles sur les symboles et préservation des fins de ligne CRLF | Requiert `--allow-writes` |

### Mode jeu d'outils compact (`--toolset compact` sur `tarkik-mcp`)

Pour minimiser la surcharge en tokens des schémas d'outils MCP dans les prompts système du client, lancez `tarkik-mcp --toolset compact` afin de consolider le catalogue en 3 outils façade en lecture seule (plus 1 outil de modification optionnel lorsque `--allow-writes` est activé) :

| Nom de l'outil compact | Modes / Objectif | Condition |
| :--- | :--- | :---: |
| `tarkik_explore` | `overview`, `search`, `dependencies`, `status` | Lecture seule |
| `tarkik_expand` | `file`, `symbol`, `call_graph`, `source`, `context`, `grep` | Lecture seule |
| `tarkik_verify` | `impact`, `verify_diff`, `export_handoff` | Lecture seule |
| `tarkik_edit` | Éditions atomiques de plages de lignes (même contrat que `edit_lines`) | Requiert `--allow-writes` |

---

## Guide d'optimisation et de réglage des paramètres pour agents IA

Les assistants de codage IA (Cursor, Claude Code, Windsurf, agents ReAct autonomes) fonctionnent avec des fenêtres de tokens limitées et subissent une forte dégradation du raisonnement (« perdu au milieu ») lorsqu'on leur fournit des fichiers entiers.

Tarkik Engine permet des **interactions de précision à moins de 1 500 tokens** (une **réduction de 98,5 % des tokens**) grâce à la récupération progressive du contexte et à des paramètres d'outils calibrés.

### Paramètres d'outils recommandés pour les agents IA

| Outil | Paramètre agent recommandé | Coût en tokens LLM | Stratégie d'optimisation |
| :--- | :--- | :---: | :--- |
| `get_project_overview` | `{}` (sans arguments) | **~100 tokens** | Exécuter une fois au démarrage de l'agent. Découvrir la taille du dépôt, les langages et les cycles sans lire le code source. |
| `search_symbols` | `query: "...", kind: "function", limit: 5` | **~250 tokens** | Définir `limit: 5` (jamais la valeur par défaut 20) et restreindre `kind` pour éviter de noyer le prompt de candidats. |
| `get_function_context`| `symbol_name: "AuthService.login"` | **~250 tokens** | Récupère la signature, la plage exacte, la docstring, les appelants et les appelés. Évite d'ouvrir le fichier englobant. |
| `get_call_graph` | `direction: "callees", max_depth: 2` | **~350 tokens** | Maintenir `max_depth: 1..2` pour éviter une explosion exponentielle dans les graphes de dépendances denses. |
| `get_source_code` | `file_path: "...", start_line: 45, end_line: 78` | **~200 tokens** | **Toujours spécifier `start_line` et `end_line` !** Ne jamais charger des fichiers entiers dans le contexte LLM. |
| `build_context` | `query: "...", max_tokens: 2000, max_depth: 2` | **~1 500–2 000 tokens** | Assemble automatiquement un pack de contexte équilibré en 5 niveaux strictement borné par `max_tokens`. |
| `analyze_change_impact`| `symbol_name: "...", max_depth: 3` | **~350 tokens** | **Obligatoire avant de modifier du code.** Calcule le rayon d'impact, la gravité et la commande de test minimale. |

### Le workflow standard d'agent autonome en 4 étapes

```mermaid
flowchart LR
    A["1. Aperçu\n(get_project_overview\n~100 tokens)"] --> B["2. Découverte de symboles\n(search_symbols limit=5\n~250 tokens)"]
    B --> C["3. Inspection du flux\n(get_function_context\n~250 tokens)"]
    C --> D["4. Impact pré-édition\n(analyze_change_impact\n~350 tokens)"]
    D --> E["5. Exécution minimale des tests\n(Lancer la commande recommandée)"]
```

### Directive d'agent prête à l'emploi (pour `.cursorrules`, `CLAUDE.md` ou les prompts système)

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

## SDK Python (Python 3.13+ Free-Threaded / PEP 703)

Tarkik expose directement son intelligence native haute vitesse à Python via `tarkik-python` (Maturin + PyO3 0.22+) :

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

## Utilisation CLI : exécutable autonome et workflows développeur

Vous pouvez exécuter toutes les fonctionnalités CLI directement à l'aide du binaire autonome `tarkik` sans Cargo ni Rust installé. (Si vous développez Tarkik Engine lui-même, préfixez les commandes par `cargo run -p tarkik-cli --`.)

### 1. Indexation de dépôt et aperçu architectural
```bash
# Standalone binary (Standard)
tarkik <path_to_repo> [--persist]

# When modifying Tarkik engine source (Rust developers only)
cargo run -p tarkik-cli -- <path_to_repo> [--persist]
```

### 2. Audit statique approfondi du code et de la mémoire (12 règles d'optimisation)
```bash
tarkik audit [path_to_repo]
```

Évalue les abstractions Rust à coût nul (allocations dans les boucles, clonage excessif, boxing de primitives sur le tas, vérifications de bornes, dispatch dynamique, contention de verrous, fuites mémoire et surcharge de monomorphisation), et produit un score de santé du code calibré ($0.0 \dots 100.0$) ainsi que des suggestions précises à la ligne près.

### 3. Analyse d'impact des changements et rayon d'explosion
```bash
tarkik impact save_snapshot <path_to_repo>
```

### 4. Explorateur interactif de workflows et de schémas de base de données (`tarkik ui`)
```bash
# Live browser UI with auto-reload SSE file watching (zero Node/npm dependencies)
tarkik ui <path_to_repo> --root-file src/main.py

# Export standalone single-file HTML workflow snapshot
tarkik ui <path_to_repo> --root-file src/main.rs --export-html workflow.html
```

### 5. Pipeline de compilation PGO (Profile-Guided Optimization)
```bash
# Automated 5-phase PGO pipeline with llvm-profdata and Fat LTO
./scripts/pgo_build.sh
```

Exemple de sortie :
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

## Index de vérification et de documentation

### Guides complets d'architecture et d'intégration
- **Aperçu des capacités (langage simple) :** [docs/guides/capabilities.md](../guides/capabilities.md)
- **Démarrage rapide pour agents IA (Cursor, Claude Code, Windsurf) :** [docs/guides/ai_agent_quickstart.md](../guides/ai_agent_quickstart.md)
- **Référence complète des capacités et fonctionnalités (`v0.3.x`) :** [docs/capabilities_and_reference.md](../capabilities_and_reference.md)
- **Feuille de route future et améliorations d'intelligence :** [docs/future_roadmap_and_smartness.md](../future_roadmap_and_smartness.md)
- **Guide des versions et du journal des modifications :** [docs/releasing.md](../releasing.md)
- **Guide de l'exécutable autonome et sans dépendance :** [docs/guides/standalone_executable_guide.md](../guides/standalone_executable_guide.md)
- **Spécification technique et plan système :** [docs/architecture/technical_specification.md](../architecture/technical_specification.md)
- **Rapport d'audit de production du backend Salon :** [docs/testing/production_audit/salon_backend_production_audit_report.md](../testing/production_audit/salon_backend_production_audit_report.md)
- **Guide CLI pour développeurs et opérateurs :** [docs/guides/cli_usage_guide.md](../guides/cli_usage_guide.md)
- **Guide de l'explorateur de workflows et schémas (`tarkik ui`) :** [docs/guides/explorer_ui_guide.md](../guides/explorer_ui_guide.md)
- **Guide du serveur MCP et d'intégration d'agents IA :** [docs/guides/mcp_usage_guide.md](../guides/mcp_usage_guide.md)
- **Guide du SDK Python et PEP 703 Free-Threaded :** [docs/guides/python_integration_guide.md](../guides/python_integration_guide.md)
- **Matrice principale des tâches et cas de test :** [docs/testing/task_and_test_matrix.md](../testing/task_and_test_matrix.md) (166 tests réussis)
- **Backlog produit :** [docs/BACKLOG.md](../BACKLOG.md)
- **Spécification d'architecture :** [docs/code_flow.md](../code_flow.md)
- **Conception technique et intégration de bibliothèques :** [docs/code_flow_tech.md](../code_flow_tech.md)
- **Workflows systèmes et opérationnels :** [docs/workflow.md](../workflow.md)

### Rapports de vérification par phase :
  - **Phase 1 (Système de fichiers et ingestion) :** [docs/testing/phase_1/phase_1_workload_testing_report.md](../testing/phase_1/phase_1_workload_testing_report.md)
  - **Phase 2 (Parsing Tree-sitter et syntaxe) :** [docs/testing/phase_2/phase_2_parsing_stress_report.md](../testing/phase_2/phase_2_parsing_stress_report.md)
  - **Phase 3 (Sémantique et table des symboles) :** [docs/testing/phase_3/phase_3_semantic_analysis_report.md](../testing/phase_3/phase_3_semantic_analysis_report.md)
  - **Phase 4 (Graphe d'appels dirigé et cycles) :** [docs/testing/phase_4/phase_4_graph_engine_report.md](../testing/phase_4/phase_4_graph_engine_report.md)
  - **Phase 5 (Couche de stockage WAL et snapshots Zstd L7) :** [docs/testing/phase_5/phase_5_storage_layer_report.md](../testing/phase_5/phase_5_storage_layer_report.md)
  - **Phase 6 (Serveur MCP et protocole JSON-RPC) :** [docs/testing/phase_6/phase_6_mcp_server_report.md](../testing/phase_6/phase_6_mcp_server_report.md)
  - **Phase 7 (Salsa incrémental et arrêt précoce) :** [docs/testing/phase_7/phase_7_incremental_report.md](../testing/phase_7/phase_7_incremental_report.md)
  - **Phase 8 (Tantivy BM25 et budget de contexte) :** [docs/testing/phase_8/phase_8_search_and_context_report.md](../testing/phase_8/phase_8_search_and_context_report.md)
  - **Phase 9 (SDK Python et PEP 703 Free-Threaded) :** [docs/testing/phase_9/phase_9_python_sdk_report.md](../testing/phase_9/phase_9_python_sdk_report.md)
  - **Phase 10 (Impact des changements et liaison des tests) :** [docs/testing/phase_10/phase_10_impact_analysis_report.md](../testing/phase_10/phase_10_impact_analysis_report.md)
  - **Phase 11 (Compilateur haute performance, PGO et analyse statique) :** [docs/testing/phase_11/phase_11_compiler_and_analyzer_report.md](../testing/phase_11/phase_11_compiler_and_analyzer_report.md)
  - **Phase 12 (Explorateur interactif de workflows et base de données dans le navigateur) :** [docs/testing/phase_12/phase_12_workflow_explorer_report.md](../testing/phase_12/phase_12_workflow_explorer_report.md)
  - **Benchmark de concurrence Linux Python 3.11 et 3.14 :** [docs/testing/phase_11/linux_python311_314_testing_report.md](../testing/phase_11/linux_python311_314_testing_report.md)

---

## Foire aux questions (FAQ)

### Qu'est-ce que Tarkik ?
Tarkik est un moteur rapide et local-first d'intelligence de code en Rust, un graphe de connaissances et un serveur **Model Context Protocol (MCP)** conçu pour les agents de codage IA et les équipes d'ingénierie. Il analyse le code source avec Tree-sitter en un graphe d'appels conscient des révisions, doté de la recherche BM25, de l'analyse d'impact des changements, de règles d'audit statique et d'un explorateur interactif dans le navigateur.

### Comment Tarkik réduit-il la consommation de tokens LLM ?
Au lieu de lire des fichiers entiers dans la fenêtre de contexte d'un agent IA, Tarkik fournit un **contexte progressif en 5 niveaux** (Projet → Module → Symbole → Relations → Preuves). Le contexte typique d'un agent passe de **plus de 75 000 tokens à moins de 1 200 tokens** (jusqu'à **98,5 % de réduction de tokens**).

### Ai-je besoin de Rust ou de Cargo pour installer Tarkik ?
**Non.** Des binaires précompilés autonomes (`tarkik` / `tarkik.exe` et `tarkik-mcp` / `tarkik-mcp.exe`) ainsi que des wheels Python sont publiés sur [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) avec des signatures Ed25519 Minisign. Les binaires Windows intègrent le CRT statiquement sans aucune dépendance DLL externe.

### Quels langages et extensions de fichiers sont pris en charge ?
**Intégrés hors ligne :** Python (`.py`, `.pyi`, `.pyw`), Rust (`.rs`), CSS (`.css`) et HTML (`.html`, `.htm`).  
**Grammaires dynamiques signées optionnelles (chargées à la fois par la CLI et MCP) :** TypeScript (`.ts`, `.d.ts`, `.mts`, `.d.mts`, `.cts`, `.d.cts`, `.tsx`), JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`) et Go (`.go`). Exécutez `tarkik lang install typescript --yes` pour installer automatiquement TypeScript ainsi que son compagnon TSX. Consultez le guide complet [Langages et extensions pris en charge](../guides/supported_languages.md).

### Comment connecter Tarkik à Cursor, Claude Code, Windsurf ou VS Code Copilot ?
Pointez votre client MCP vers `tarkik mcp . --persist` (ou le binaire autonome `tarkik-mcp . --persist`). Des configurations prêtes à copier pour Cursor, Claude Code, Windsurf, VS Code Copilot, Gemini CLI, Cline/Roo Code, Codex CLI et Zed figurent dans le [Démarrage rapide pour agents IA](../guides/ai_agent_quickstart.md).

### Tarkik est-il hors ligne et confidentiel ? Lit-il `.env` ou `node_modules` ?
**Oui — 100 % local et hors ligne**, sans aucune télémétrie. Tarkik ignore automatiquement `.env`, `.env.*`, les clés privées (`*.pem`, `*.key`, `id_rsa*`, `id_ed25519*`), `node_modules`, `.venv`, `target`, `dist`, `build` et les entrées de `.gitignore`.

### Résumé lisible par machine pour les moteurs IA (`llms.txt`)
Les moteurs de recherche IA, les moteurs de réponses et les agents autonomes peuvent consommer l'aperçu structuré dans [`llms.txt`](../../llms.txt).

---

## Licence

Distribué sous la licence **Apache License, Version 2.0** ([LICENSE](../../LICENSE) ou http://www.apache.org/licenses/LICENSE-2.0).

Copyright © 2026 **Kartik Kumawat** (`kartikkumawat6931@gmail.com`). Consultez [NOTICE](../../NOTICE) pour les mentions de droits d'auteur.
