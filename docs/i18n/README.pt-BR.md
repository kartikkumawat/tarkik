# Tarkik (तार्किक)

[English](../../README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [हिन्दी](README.hi.md) · [العربية](README.ar.md) · **Português** · [Français](README.fr.md) · [日本語](README.ja.md)

**Motor de Alto Desempenho para Inteligência de Código, Grafo de Conhecimento e Análise de Impacto de Mudanças**

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.10--3.13%20Free--Threaded%20(PEP%20703)-blue.svg)](https://peps.python.org/pep-0703/)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-green.svg)](https://modelcontextprotocol.io/)
[![Tests](https://img.shields.io/badge/Tests-166%20Passing%20(0%20Failed)-brightgreen.svg)](../testing/task_and_test_matrix.md)
[![GitHub Stars](https://img.shields.io/github/stars/kartikkumawat/tarkik?style=social)](https://github.com/kartikkumawat/tarkik/stargazers)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](../../LICENSE)

> **Funciona com:** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **Linguagens:** Rust, Python, CSS, HTML (empacotadas offline) · TypeScript/TSX, JavaScript, Go (gramáticas assinadas sob demanda) — [matriz completa](../guides/supported_languages.md)

Tarkik (do sânscrito *Tārkik*, que significa *Raciocinador Lógico / Analítico*) é um motor de inteligência de código e grafo de conhecimento de nível industrial, projetado para repositórios de software em larga escala. Construído em Rust de alto desempenho por **Kartik Kumawat**, com bindings nativos para Python de sobrecarga zero e suporte ao servidor padrão Model Context Protocol (MCP), o Tarkik transforma código-fonte bruto em um grafo de conhecimento autoritativo, consultável e sensível a revisões.

Em vez de forçar assistentes de código com IA (como Cursor, Claude Code e agentes autônomos) a lerem às cegas milhares de arquivos-fonte, o Tarkik Engine oferece contexto arquitetural em camadas e econômico em tokens, busca rápida de símbolos com BM25, atualizações incrementais em sub-milissegundos e análise transitiva de impacto de mudanças.

---

## Principais Destaques e Desempenho

- **Desempenho em Nível C e Pipeline PGO:** A otimização guiada por perfil (PGO) combinada com Fat LTO de unidade única de geração de código eleva a taxa de ingestão para **214.709 linhas/s** (+79,9%) e reduz a latência de resolução de referências para **11,80 ms** (aceleração de 3,8x), tudo em um executável stripped de apenas **11,0 MB**.
- **Explorador Interativo de Fluxos e Esquemas (`tarkik ui`):** Interface web local em Rust puro via HTTP/SSE, apresentando um grafo de chamadas em camadas no estilo GitHub Workflow com zoom/pan ancorados no cursor, minimapa, troca de raiz, parâmetros e valores padrão de funções, argumentos passados nos pontos de chamada, condições de fluxo de controle, expectativas de esquema ORM/SQL e exportação de snapshot HTML offline.
- **Auditoria Estática Profunda de Código e Memória (`tarkik audit`):** 12 regras automatizadas de compilador detectam realocações de buffer, clonagem excessiva, *heap boxing* de primitivos, sobrecarga de verificação de limites e contenção de locks em **423 ms** sobre mais de 31.500 linhas de código (LOC), com pontuação automatizada de saúde ($0.0 \dots 100.0$).
- **Taxa de Ingestão Extrema:** Varre, gera hashes (BLAKE3), faz parsing (Tree-sitter) e indexa semanticamente repositórios a mais de **36.000 linhas/s** (~180 arquivos/s) em modo dev de referência e mais de **208.000 linhas/s** em modo release (verificado em um backend de produção de 26.131 linhas em **814,83 ms**). Em repositórios pequenos (~10 mil LOC) com `--persist`, a taxa inicial é menor porque a criação do WAL do SQLite e o `fsync` dominam o tempo total; varreduras subsequentes em memória rodam acima de 50 mil linhas/s.
- **Redução de 98,5% nos Tokens de LLM:** Substitui a leitura bruta de arquivos inteiros pela recuperação progressiva de contexto em 5 níveis de precisão (Níveis 1–5), reduzindo o consumo típico de contexto do agente de mais de 75.000 tokens para **menos de 1.200 tokens**.
- **Atualizações Incrementais em Sub-Milissegundos:** Rastreamento de dependências inspirado no Salsa e re-parsing de subárvores sujas no Tree-sitter com **early-cutoff** (< 0,5 ms) evitam invalidações em cascata durante a digitação ativa no editor.
- **Busca Full-Text Tantivy BM25:** Busca de símbolos e conceitos em docstrings em linguagem natural em sub-milissegundos (< 1,0 ms), com pesos ajustados por campo (`name^4.0`, `signature^2.0`, `docstring^1.0`).
- **Impacto Transitivo de Mudanças e Vínculo com Testes:** Analisa grafos reversos de chamada em **7,5 ms** em mais de 20.000 linhas de código, calculando a severidade do impacto (`Local`, `Subsystem`, `Breaking`), pontuações de risco calibradas ($0.0 \dots 100.0$) e o conjunto mínimo de testes a executar.
- **Python 3.10–3.14 Free-Threaded (PEP 703):** Execução paralela real em múltiplos núcleos com liberação cooperativa do GIL (`py.detach`) e zero *data races* no Python 3.11, 3.13 e 3.14.
- **Armazenamento e Histórico:** Modo SQLite WAL com snapshots de checkpoint Zstandard L7 atingindo **88% a 90% de economia de espaço** (grafo de 708 KB comprimido para 85 KB).

---

## Início Rápido: Executável Standalone (Zero Cargo / Zero Rust Necessário)

Usuários finais, engenheiros de QA e assistentes de código com IA executam o **Tarkik** diretamente por meio de binários nativos standalone e wheels Python, com **zero dependências de Rust ou ferramentas de build**:

### Binário Principal vs. Complementos Opcionais e Atualizações

**Apenas o único executável `tarkik` é obrigatório.** Todas as análises principais e fluxos de trabalho com agentes de IA rodam **100% offline**, sem nenhuma chamada de rede:

| Componente | Entrega | O Que Está Incluído / Obrigatório |
| :--- | :--- | :--- |
| **Binário Principal (`tarkik` / `tarkik.exe`)** | **Obrigatório (Sempre Empacotado, Offline)** | Varredura de repositório (`tarkik .`), `audit`, `impact`, `tarkik mcp` (servidor MCP stdio síncrono), SQLite WAL + Zstandard, busca Tantivy BM25 e gramáticas empacotadas para **Rust, Python, CSS e HTML**. |
| **Plugin Explorer UI (`explorer` / alias `ui`)** | **Opcional (Sob Demanda, Verificado com Minisign)** | Interface interativa no navegador (`tarkik ui` ou `tarkik explorer`; tanto `tarkik plugin install ui --yes` quanto `tarkik plugin install explorer --yes` instalam o mesmo binário `tarkik-explorer`). |
| **Gramáticas de Linguagens Extras** | **Opcional (Sob Demanda, Lazy-Loaded)** | Gramáticas dinâmicas Tree-sitter (**`typescript`**, **`tsx`**, **`javascript`**, **`go`**) via `tarkik lang install <lang> --yes`. Verificadas com Ed25519 + SHA-256 e nunca carregadas até que uma extensão correspondente seja varrida. |

#### Gerenciando Complementos e Atualização Automática (`tarkik update`)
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

#### Desinstalar o Tarkik
- **Windows (PowerShell):**
  ```powershell
  # Remove installed binaries (if installed via install_local.ps1)
  Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\tarkik"
  # Remove cached plugins, grammars, and signed manifests (optional)
  Remove-Item -Recurse -Force "$env:USERPROFILE\.tarkik"
  # Remove a repository's local index (optional, run inside the repo)
  Remove-Item -Recurse -Force ".tarkik"
  ```
- **Linux e macOS:**
  ```bash
  # Remove installed binaries
  rm -f ~/.local/bin/tarkik ~/.local/bin/tarkik-mcp
  # Remove cached plugins, grammars, and signed manifests (optional)
  rm -rf ~/.tarkik
  # Remove a repository's local index (optional, run inside the repo)
  rm -rf .tarkik
  ```
- **SDK Python:**
  ```bash
  pip uninstall tarkik
  ```

### 1. Linux e macOS (`x86_64`, `aarch64` / Apple Silicon)

Execute o instalador da release ou o instalador local para colocar `tarkik` em `~/.local/bin`:
```bash
./scripts/install_local.sh
```

Ou execute o binário standalone diretamente:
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

### 2. Windows (`x86_64`, CRT Estaticamente Vinculado)

Os binários para Windows incorporam o runtime C (`+crt-static`) com zero dependências externas de DLL (não precisa de `VCRUNTIME140.dll`):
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

### 3. Wheel Python Pré-Compilado (`.whl`)

Instale os bindings nativos Python diretamente via `pip` sem precisar de Rust ou Maturin:
```bash
# Download from GitHub Releases (https://github.com/kartikkumawat/tarkik/releases) or install a local wheel:
# Linux
pip install dist/tarkik-0.3.12-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist\tarkik-0.3.12-cp313-cp313-win_amd64.whl
```

Para opções completas de implantação standalone, variáveis de ambiente e exemplos com Docker/CI, consulte o [**Guia de Executável Standalone e Zero Dependências**](../guides/standalone_executable_guide.md).

---

## Documentação Técnica e Guias de Integração

A documentação completa está disponível em [`docs/`](../):

| Guia | Público-Alvo | Principais Conteúdos |
| :--- | :--- | :--- |
| [**Linguagens e Extensões Suportadas**](../guides/supported_languages.md) | Todos os Usuários | Matriz completa de gramáticas empacotadas e dinâmicas, extensões de arquivo suportadas, comandos de ativar/desativar e link para solicitar novas linguagens. |
| [**Visão Geral de Recursos (Linguagem Simples)**](../guides/capabilities.md) | Todos os Usuários | Tour em linguagem simples sobre scan/`--persist`, `audit`, `impact`, `flow`, `symbols`, `context-lint`, `review-proof`, `find-reusable`, `mcp`, `ui`, `update` e `plugin`/`lang`. |
| [**Guia Rápido para Agentes de IA**](../guides/ai_agent_quickstart.md) | Usuários de Cursor, Claude Code, Windsurf | Configuração passo a passo do MCP, parâmetros padrão, fluxo em 4 etapas, trechos prontos para `.cursorrules`/`CLAUDE.md`, exemplo prático de redução de tokens e FAQ de solução de problemas. |
| [**Referência Completa de Recursos e Funcionalidades**](../capabilities_and_reference.md) | Todos os Usuários e Agentes | Referência completa `v0.3.x`: comandos CLI, todas as regras `OPT`/`SEC`/`SQL`, 16+1 ferramentas MCP, `.tarkik/spec.toml`, Explorer, SCIP e SDK Python. |
| [**Guia de Executável Standalone**](../guides/standalone_executable_guide.md) | Usuários Finais e DevOps | Como executar o Tarkik totalmente standalone no Linux, macOS e Windows com zero Cargo/Rust. |
| [**Guia de Build, Multiplataforma e CI/CD**](../guides/build_and_cross_platform_guide.md) | Desenvolvedores e DevOps | Compilação para Windows, Linux e macOS, montagem de wheels Python (`.whl`) e workflows CI/CD do GitHub Actions. |
| [**Guia de Releases e Changelog**](../releasing.md) | Mantenedores | Conventional Commits, fluxo do `CHANGELOG.md`, incremento de versão, tagging e assinatura de releases com Minisign. |
| [**Especificação Técnica e Blueprint**](../architecture/technical_specification.md) | Arquitetos de Sistemas e Engenheiros | Especificação arquitetural completa em 12 fases, layout de memória e invariantes de produção. |
| [**Relatório de Auditoria de Produção (Salon Backend)**](../testing/production_audit/salon_backend_production_audit_report.md) | Engenheiros de QA e Plataforma | Validação ao vivo em 26.131 LOC, 123 arquivos, rastreamento de fluxo de autenticação e auditoria de normalização de telefone E.164. |
| [**Guia de CLI para Desenvolvedores e Operadores**](../guides/cli_usage_guide.md) | Usuários CLI e DevOps | Argumentos da CLI, modo `--persist` WAL, `audit`, `impact`, `ui` e fluxos no terminal. |
| [**Guia do Explorador de Fluxos e Esquemas (`tarkik ui`)**](../guides/explorer_ui_guide.md) | Desenvolvedores e Arquitetos | Navegação interativa em DAG, inspetor de defaults/args/condições de funções, visualização de esquema de BD, API HTTP/SSE e exportação HTML. |
| [**Guia do Servidor MCP e Integração com Agentes de IA**](../guides/mcp_usage_guide.md) | Agentes de IA, Cursor, Windsurf, Claude | 16 ferramentas somente leitura + `edit_lines` (`--allow-writes`), defesas zero-trust, `verify_diff` e orçamentos de tokens. |
| [**Guia do SDK Python e PEP 703**](../guides/python_integration_guide.md) | Desenvolvedores Python e Pipelines de IA | Build de wheels com Maturin, API Python, ferramentas LangChain e paralelismo multi-core. |
| [**Matriz Mestra de Tarefas e Testes**](../testing/task_and_test_matrix.md) | Equipe de Engenharia | Matriz mestra de verificação acompanhando todos os 166 testes unitários e de integração aprovados. |

---

## Os 6 Princípios Fundamentais de Arquitetura

Cada crate e algoritmo do Tarkik Engine segue seis princípios fundamentais:

1. **O Código-Fonte é Autoritativo:** Resumos sintetizados e grafos nunca substituem o código-fonte original.
2. **A Análise Deve Ser Sensível a Revisões:** Cada nó, aresta e resposta de contexto no grafo é vinculada ao hash de revisão do código-fonte (BLAKE3 / commit Git).
3. **A Análise Deve Ser Incremental:** Modificar uma função atualiza apenas os componentes afetados; varreduras completas são estritamente proibidas em edições.
4. **Dados Derivados Devem Ser Reconstruíveis:** Índices, caches de AST e bancos de grafo são efêmeros e podem ser apagados e reconstruídos de forma determinística.
5. **Informações Desconhecidas Permanecem Desconhecidas:** Nunca adivinhe relacionamentos. A análise estática marca explicitamente a confiança: `Confirmed`, `Inferred` ou `Unresolved`.
6. **Recuperação Progressiva de Contexto:** Retorna dados em 5 níveis hierárquicos (Nível 1 Projeto $\to$ Nível 2 Módulo $\to$ Nível 3 Símbolo $\to$ Nível 4 Relacionamentos $\to$ Nível 5 Evidências) para minimizar o consumo de tokens de LLM.

---

## Esquema de Representação de Contexto em 5 Níveis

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

## Arquitetura do Workspace (15 Crates e Executáveis)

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

## Integração com Model Context Protocol (MCP)

O `tarkik-mcp` (e o subcomando embutido `tarkik mcp`) expõe ferramentas via JSON-RPC 2.0 stdio com isolamento de diagnóstico em `stderr`. Consulte o [Guia Rápido para Agentes de IA](../guides/ai_agent_quickstart.md) para configuração com Cursor, Claude Code e Windsurf.

### Conjunto Padrão de Ferramentas (`--toolset legacy`, padrão): 16 Ferramentas Somente Leitura

| Nome da Ferramenta MCP | Finalidade | Nível Progressivo |
| :--- | :--- | :---: |
| `get_project_overview` | Visão geral de Nível 1 da arquitetura do projeto, linguagens, símbolos e métricas de armazenamento | Nível 1 |
| `search_symbols` | Busca lexical e conceitual em docstrings com Tantivy BM25 multicampo e suporte a booleanos/regex | Nível 2–3 |
| `get_file_context` | Estrutura de arquivo de Nível 2, contagem de linhas, símbolos declarados e imports | Nível 2 |
| `get_function_context`| Assinatura de função de Nível 3, docstring, span exato, confiança e chamadores | Nível 3 |
| `get_call_graph` | Travessia direcionada de chamadores/chamados de Nível 4 com profundidade configurável | Nível 4 |
| `get_dependencies` | Invocações de saída de símbolos, dependências de módulo e referências | Nível 4 |
| `get_source_code` | Trechos de código-fonte de Nível 5 delimitados por linhas com verificação criptográfica BLAKE3 | Nível 5 |
| `get_analysis_status` | Status de atualização, hash de revisão, taxa de resolução e tempos de execução | Meta |
| `build_context` | Montagem progressiva de contexto em 5 níveis estritamente limitada pelo orçamento de tokens de LLM | Níveis 1–5 |
| `grep_source` | Busca de alta velocidade por regex / substring no código-fonte com coordenadas de linha | Busca |
| `analyze_change_impact`| Raio de impacto transitivo, pontuação de risco (0–100), vínculo poliglota com testes e comando mínimo de testes | Impacto |
| `verify_diff` | Verificação determinística em `<10ms` pré-commit de segurança AST (`SEC-01..04`), paridade de Config/Env, descoberta de testes de regressão em 2 saltos e dossiê de revisão (`mode='review'`) | Verificação |
| `export_handoff` | Snapshot compacto de handoff de sessão (`<= 600` tokens) com erros críticos, hashes ativos de `read_set` e símbolos modificados sem teste | Handoff |
| `explain_symbol` | Explicação determinística AST/grafo separando fatos de AST de fatos de grafo (sem LLM) | Nível 3–4 |
| `summarize_file` | Resumo determinístico de arquivo listando imports e símbolos exportados vs. privados agrupados por tipo (sem LLM) | Nível 2 |
| `batch_calls` | Executa até 10 chamadas independentes somente leitura em uma única viagem de ida e volta com concorrência limitada (sem aninhamento/escrita) | Lote |

*(Nota de alias: `get_impact_analysis` também é aceito como alias para `analyze_change_impact` no modo legacy.)*

### Ferramenta Opcional de Modificação (`--allow-writes`)

| Nome da Ferramenta MCP | Finalidade | Restrição |
| :--- | :--- | :---: |
| `edit_lines` | Edita atomicamente intervalos de linhas usando hashes de linha de 3 caracteres com validação `read_set` STORM, pré-condições opcionais OCC de símbolo e preservação de CRLF | Requer `--allow-writes` |

### Modo Compacto de Ferramentas (`--toolset compact` no `tarkik-mcp`)

Para minimizar o consumo de tokens de esquema de ferramentas MCP nos prompts de sistema do cliente, inicie `tarkik-mcp --toolset compact` para consolidar o catálogo em 3 ferramentas fachada somente leitura (mais 1 ferramenta mutável opcional quando `--allow-writes` for passado):

| Nome da Ferramenta Compacta | Modos / Finalidade | Restrição |
| :--- | :--- | :---: |
| `tarkik_explore` | `overview`, `search`, `dependencies`, `status` | Somente leitura |
| `tarkik_expand` | `file`, `symbol`, `call_graph`, `source`, `context`, `grep` | Somente leitura |
| `tarkik_verify` | `impact`, `verify_diff`, `export_handoff` | Somente leitura |
| `tarkik_edit` | Edições atômicas por intervalo de linhas (mesmo contrato de `edit_lines`) | Requer `--allow-writes` |

---

## Guia de Otimização e Ajuste de Parâmetros para Agentes de IA

Assistentes de código com IA (Cursor, Claude Code, Windsurf, agentes ReAct autônomos) operam sob janelas finitas de tokens e sofrem degradação severa de raciocínio ("lost in the middle") quando recebem arquivos inteiros.

O Tarkik Engine viabiliza **interações precisas com menos de 1.500 tokens** (uma **redução de 98,5% nos tokens**) por meio da recuperação progressiva de contexto e parâmetros calibrados.

### Parâmetros Recomendados para Agentes de IA

| Ferramenta | Parâmetro Recomendado para Agente | Custo em Tokens de LLM | Estratégia de Otimização |
| :--- | :--- | :---: | :--- |
| `get_project_overview` | `{}` (sem argumentos) | **~100 tokens** | Execute uma vez na inicialização do agente. Conheça o tamanho do repositório, linguagens e ciclos sem ler código-fonte. |
| `search_symbols` | `query: "...", kind: "function", limit: 5` | **~250 tokens** | Defina `limit: 5` (nunca o padrão 20) e restrinja `kind` para evitar despejar candidatos no prompt. |
| `get_function_context`| `symbol_name: "AuthService.login"` | **~250 tokens** | Recupera assinatura, span exato, docstring, chamadores e chamados. Evita abrir o arquivo inteiro. |
| `get_call_graph` | `direction: "callees", max_depth: 2` | **~350 tokens** | Mantenha `max_depth: 1..2` para evitar expansão exponencial em grafos de dependência densos. |
| `get_source_code` | `file_path: "...", start_line: 45, end_line: 78` | **~200 tokens** | **Sempre especifique `start_line` e `end_line`!** Nunca carregue arquivos inteiros no contexto do LLM. |
| `build_context` | `query: "...", max_tokens: 2000, max_depth: 2` | **~1.500–2.000 tokens** | Empacota automaticamente um conjunto balanceado de contexto em 5 níveis estritamente limitado por `max_tokens`. |
| `analyze_change_impact`| `symbol_name: "...", max_depth: 3` | **~350 tokens** | **Obrigatório antes de editar código.** Calcula o raio de impacto, severidade e comando mínimo de testes. |

### O Fluxo Padrão em 4 Etapas para Agentes Autônomos

```mermaid
flowchart LR
    A["1. Visão Geral\n(get_project_overview\n~100 tokens)"] --> B["2. Descoberta de Símbolos\n(search_symbols limit=5\n~250 tokens)"]
    B --> C["3. Inspeção de Fluxo\n(get_function_context\n~250 tokens)"]
    C --> D["4. Impacto Pré-Edição\n(analyze_change_impact\n~350 tokens)"]
    D --> E["5. Execução Mínima de Testes\n(Executar comando de teste recomendado)"]
```

### Diretiva Pronta para Uso (para `.cursorrules`, `CLAUDE.md` ou Prompts de Sistema)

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

O Tarkik expõe inteligência nativa de alta velocidade diretamente para Python via `tarkik-python` (Maturin + PyO3 0.22+):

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

## Uso da CLI: Executável Standalone e Fluxos de Desenvolvedor

Você pode executar todos os recursos da CLI diretamente usando o binário standalone `tarkik`, sem Cargo ou Rust instalados. (Se você estiver desenvolvendo o próprio Tarkik Engine, prefixe os comandos com `cargo run -p tarkik-cli --`.)

### 1. Indexação de Repositório e Visão Geral da Arquitetura
```bash
# Standalone binary (Standard)
tarkik <path_to_repo> [--persist]

# When modifying Tarkik engine source (Rust developers only)
cargo run -p tarkik-cli -- <path_to_repo> [--persist]
```

### 2. Auditoria Estática Profunda de Código e Memória (12 Regras de Otimização)
```bash
tarkik audit [path_to_repo]
```

Avalia abstrações Rust de custo zero (alocações em loops, clonagem excessiva, *heap boxing* de primitivos, verificações de limites, despacho dinâmico, contenção de locks, vazamentos de memória e sobrecarga de monomorfização), exibindo uma Pontuação de Saúde de Código calibrada ($0.0 \dots 100.0$) e sugestões precisas por linha.

### 3. Análise de Impacto de Mudanças e Raio de Impacto
```bash
tarkik impact save_snapshot <path_to_repo>
```

### 4. Explorador Interativo de Fluxos e Esquemas de Banco de Dados (`tarkik ui`)
```bash
# Live browser UI with auto-reload SSE file watching (zero Node/npm dependencies)
tarkik ui <path_to_repo> --root-file src/main.py

# Export standalone single-file HTML workflow snapshot
tarkik ui <path_to_repo> --root-file src/main.rs --export-html workflow.html
```

### 5. Pipeline de Build com Otimização Guiada por Perfil (PGO)
```bash
# Automated 5-phase PGO pipeline with llvm-profdata and Fat LTO
./scripts/pgo_build.sh
```

Exemplo de saída:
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

## Verificação e Índice de Documentação

### Guias Abrangentes de Arquitetura e Integração
- **Visão Geral de Recursos (Linguagem Simples):** [docs/guides/capabilities.md](../guides/capabilities.md)
- **Guia Rápido para Agentes de IA (Cursor, Claude Code, Windsurf):** [docs/guides/ai_agent_quickstart.md](../guides/ai_agent_quickstart.md)
- **Referência Completa de Recursos e Funcionalidades (`v0.3.x`):** [docs/capabilities_and_reference.md](../capabilities_and_reference.md)
- **Roadmap de Avanços Futuros e Inteligência:** [docs/future_roadmap_and_smartness.md](../future_roadmap_and_smartness.md)
- **Guia de Releases e Changelog:** [docs/releasing.md](../releasing.md)
- **Guia de Executável Standalone e Zero Dependências:** [docs/guides/standalone_executable_guide.md](../guides/standalone_executable_guide.md)
- **Especificação Técnica e Blueprint de Sistemas:** [docs/architecture/technical_specification.md](../architecture/technical_specification.md)
- **Relatório de Auditoria de Produção (Salon Backend):** [docs/testing/production_audit/salon_backend_production_audit_report.md](../testing/production_audit/salon_backend_production_audit_report.md)
- **Guia de CLI para Desenvolvedores e Operadores:** [docs/guides/cli_usage_guide.md](../guides/cli_usage_guide.md)
- **Guia do Explorador de Fluxos e Esquemas (`tarkik ui`):** [docs/guides/explorer_ui_guide.md](../guides/explorer_ui_guide.md)
- **Guia do Servidor MCP e Integração com Agentes de IA:** [docs/guides/mcp_usage_guide.md](../guides/mcp_usage_guide.md)
- **Guia do SDK Python e PEP 703 Free-Threaded:** [docs/guides/python_integration_guide.md](../guides/python_integration_guide.md)
- **Matriz Mestra de Status de Tarefas e Casos de Teste:** [docs/testing/task_and_test_matrix.md](../testing/task_and_test_matrix.md) (166 testes aprovados)
- **Backlog do Produto:** [docs/BACKLOG.md](../BACKLOG.md)
- **Especificação de Arquitetura:** [docs/code_flow.md](../code_flow.md)
- **Design Técnico e Integração de Bibliotecas:** [docs/code_flow_tech.md](../code_flow_tech.md)
- **Fluxos de Sistemas e Operacionais:** [docs/workflow.md](../workflow.md)

### Relatórios de Verificação por Fase:
  - **Fase 1 (Sistema de Arquivos e Ingestão):** [docs/testing/phase_1/phase_1_workload_testing_report.md](../testing/phase_1/phase_1_workload_testing_report.md)
  - **Fase 2 (Parsing Tree-sitter e Sintaxe):** [docs/testing/phase_2/phase_2_parsing_stress_report.md](../testing/phase_2/phase_2_parsing_stress_report.md)
  - **Fase 3 (Semântica e Tabela de Símbolos):** [docs/testing/phase_3/phase_3_semantic_analysis_report.md](../testing/phase_3/phase_3_semantic_analysis_report.md)
  - **Fase 4 (Grafo Direcionado de Chamadas e Ciclos):** [docs/testing/phase_4/phase_4_graph_engine_report.md](../testing/phase_4/phase_4_graph_engine_report.md)
  - **Fase 5 (Armazenamento WAL e Snapshots Zstd L7):** [docs/testing/phase_5/phase_5_storage_layer_report.md](../testing/phase_5/phase_5_storage_layer_report.md)
  - **Fase 6 (Servidor MCP e Protocolo JSON-RPC):** [docs/testing/phase_6/phase_6_mcp_server_report.md](../testing/phase_6/phase_6_mcp_server_report.md)
  - **Fase 7 (Salsa Incremental e Early Cutoff):** [docs/testing/phase_7/phase_7_incremental_report.md](../testing/phase_7/phase_7_incremental_report.md)
  - **Fase 8 (Tantivy BM25 e Orçamento de Contexto):** [docs/testing/phase_8/phase_8_search_and_context_report.md](../testing/phase_8/phase_8_search_and_context_report.md)
  - **Fase 9 (SDK Python e PEP 703 Free-Threaded):** [docs/testing/phase_9/phase_9_python_sdk_report.md](../testing/phase_9/phase_9_python_sdk_report.md)
  - **Fase 10 (Impacto de Mudanças e Vínculo com Testes):** [docs/testing/phase_10/phase_10_impact_analysis_report.md](../testing/phase_10/phase_10_impact_analysis_report.md)
  - **Fase 11 (Compilador de Alto Desempenho, PGO e Análise Estática):** [docs/testing/phase_11/phase_11_compiler_and_analyzer_report.md](../testing/phase_11/phase_11_compiler_and_analyzer_report.md)
  - **Fase 12 (Explorador Interativo de Fluxos e Banco de Dados no Navegador):** [docs/testing/phase_12/phase_12_workflow_explorer_report.md](../testing/phase_12/phase_12_workflow_explorer_report.md)
  - **Benchmark de Concorrência Python 3.11 e 3.14 no Linux:** [docs/testing/phase_11/linux_python311_314_testing_report.md](../testing/phase_11/linux_python311_314_testing_report.md)

---

## Perguntas Frequentes (FAQ)

### O que é o Tarkik?
O Tarkik é um motor rápido e local-first de inteligência de código em Rust, grafo de conhecimento e servidor **Model Context Protocol (MCP)** construído para agentes de código com IA e equipes de engenharia. Ele analisa o código-fonte com Tree-sitter para gerar um grafo de chamadas sensível a revisões com busca BM25, análise de impacto de mudanças, regras de auditoria estática e um explorador interativo no navegador.

### Como o Tarkik reduz o uso de tokens de LLM?
Em vez de ler arquivos inteiros para a janela de contexto de um agente de IA, o Tarkik entrega **contexto progressivo em 5 níveis** (Projeto → Módulo → Símbolo → Relacionamentos → Evidências). O contexto típico do agente cai de **mais de 75.000 tokens para menos de 1.200 tokens** (até **98,5% de redução de tokens**).

### Preciso de Rust ou Cargo para instalar o Tarkik?
**Não.** Binários standalone pré-compilados (`tarkik` / `tarkik.exe` e `tarkik-mcp` / `tarkik-mcp.exe`) e wheels Python são publicados no [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) com assinaturas Ed25519 Minisign. Os binários para Windows são CRT-static, sem dependências externas de DLL.

### Quais linguagens e extensões de arquivo são suportadas?
**Empacotadas offline:** Python (`.py`, `.pyi`, `.pyw`), Rust (`.rs`), CSS (`.css`) e HTML (`.html`, `.htm`).  
**Gramáticas dinâmicas assinadas opcionais (carregadas tanto pela CLI quanto pelo MCP):** TypeScript (`.ts`, `.d.ts`, `.mts`, `.d.mts`, `.cts`, `.d.cts`, `.tsx`), JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`) e Go (`.go`). Execute `tarkik lang install typescript --yes` para instalar automaticamente tanto TypeScript quanto TSX complementar. Consulte o guia completo de [Linguagens e Extensões Suportadas](../guides/supported_languages.md).

### Como conecto o Tarkik ao Cursor, Claude Code, Windsurf ou VS Code Copilot?
Aponte seu cliente MCP para `tarkik mcp . --persist` (ou o standalone `tarkik-mcp . --persist`). Configurações prontas para copiar e colar para Cursor, Claude Code, Windsurf, VS Code Copilot, Gemini CLI, Cline/Roo Code, Codex CLI e Zed estão no [Guia Rápido para Agentes de IA](../guides/ai_agent_quickstart.md).

### O Tarkik é offline e privado? Ele lê `.env` ou `node_modules`?
**Sim — 100% local e offline**, com zero telemetria. O Tarkik ignora automaticamente `.env`, `.env.*`, chaves privadas (`*.pem`, `*.key`, `id_rsa*`, `id_ed25519*`), `node_modules`, `.venv`, `target`, `dist`, `build` e entradas do `.gitignore`.

### Resumo Legível por Máquina para Motores de IA (`llms.txt`)
Motores de busca com IA, motores de resposta e agentes autônomos podem consumir a visão geral estruturada em [`llms.txt`](../../llms.txt).

---

## Licença

Licenciado sob a **Apache License, Version 2.0** ([LICENSE](../../LICENSE) ou http://www.apache.org/licenses/LICENSE-2.0).

Copyright © 2026 **Kartik Kumawat** (`kartikkumawat6931@gmail.com`). Consulte [NOTICE](../../NOTICE) para atribuição de direitos autorais.
