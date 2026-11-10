"""Type stub file for the native codegraph Rust extension module."""

from typing import Any, Dict, List, Optional

class SymbolRecord:
    """Represents an authoritative symbol declaration extracted from source code."""
    symbol_id: int
    name: str
    qualified_name: str
    kind: str
    file_id: int
    file_path: str
    start_line: int
    end_line: int
    signature: Optional[str]
    docstring: Optional[str]
    confidence: str
    is_async: bool
    relevance_score: float

    def to_dict(self) -> Dict[str, Any]: ...

class CallEdge:
    """Represents a directed relationship edge in the call graph."""
    caller_id: int
    caller_name: str
    callee_id: int
    callee_name: str
    relationship: str
    confidence: str
    depth: int

class CallGraph:
    """Represents a sub-graph of caller/callee relationships."""
    root_symbol: str
    edges: List[CallEdge]
    node_names: List[str]
    has_cycles: bool

class ProjectOverview:
    """Level 1 architectural overview and storage savings."""
    root_directory: str
    total_files_discovered: int
    source_files_analyzed: int
    total_lines_analyzed: int
    total_source_bytes: int
    total_symbols_indexed: int
    total_scopes_created: int
    graph_nodes: int
    graph_edges: int
    confirmed_edges: int
    inferred_edges: int
    recursive_cycles_count: int
    space_savings_percent: float

class BudgetReport:
    """Token budget accounting across progressive context tiers."""
    max_tokens: int
    tokens_used: int
    tokens_remaining: int
    is_truncated: bool
    level1_tokens: int
    level2_tokens: int
    level3_tokens: int
    level4_tokens: int
    level5_tokens: int

class EvidenceExcerpt:
    """Level 5 authoritative source code excerpt."""
    symbol_id: int
    file_path: str
    start_line: int
    end_line: int
    snippet: str

class ContextBundle:
    """Progressive 5-tier context bundle bounded by a token budget."""
    query: str
    level1_summary: Optional[str]
    level2_files: List[str]
    level3_symbols: List[SymbolRecord]
    level4_relationships: List[CallEdge]
    level5_evidence: List[EvidenceExcerpt]
    budget: BudgetReport
    expansion_suggestions: List[str]

    def to_json(self, pretty: Optional[bool] = False) -> str: ...

class SourceExcerpt:
    """Line-bounded authoritative source lines with BLAKE3 verification."""
    file_path: str
    start_line: int
    end_line: int
    source: str
    content_hash: str

class FileContext:
    """Level 2 file structure and declared symbols."""
    file_path: str
    language: str
    line_count: int
    symbols: List[SymbolRecord]
    syntax_errors: int

class IncrementalReport:
    """Metrics from an incremental source file update."""
    file_path: str
    symbols_added: int
    symbols_modified: int
    symbols_removed: int
    requires_cross_file_invalidation: bool
    elapsed_us: int

class ImpactedCaller:
    """A caller affected by a code modification."""
    symbol_id: int
    name: str
    qualified_name: str
    file_path: str
    depth: int
    confidence: str
    relationship: str
    is_test: bool
    visibility: str

class AffectedTest:
    """A test case linked to the modified symbol."""
    symbol_id: int
    test_name: str
    file_path: str
    framework: str
    run_command: str
    hop_distance: int
    confidence: str

class DownstreamFile:
    """A downstream file dependent on the modified symbol."""
    file_path: str
    impacted_symbols_count: int
    is_test_file: bool

class ImpactReport:
    """Change Impact Analysis and Blast Radius report for a symbol."""
    target_symbol_id: Optional[int]
    target_name: str
    target_qualified_name: str
    target_file: str
    target_kind: str
    target_visibility: str
    severity: str
    risk_score: float
    direct_callers: List[ImpactedCaller]
    transitive_callers: List[ImpactedCaller]
    affected_tests: List[AffectedTest]
    downstream_files: List[DownstreamFile]
    recommended_test_command: Optional[str]
    has_cycles: bool
    confidence: str
    summary: str

    def to_json(self, pretty: Optional[bool] = False) -> str: ...

class FileImpactReport:
    """Change Impact Analysis report for an entire file."""
    file_path: str
    symbols_analyzed: int
    severity: str
    risk_score: float
    all_callers: List[ImpactedCaller]
    affected_tests: List[AffectedTest]
    downstream_files: List[DownstreamFile]
    recommended_test_command: Optional[str]
    symbol_reports: List[ImpactReport]
    summary: str

    def to_json(self, pretty: Optional[bool] = False) -> str: ...

class CodeGraphEngine:
    """High-performance code intelligence engine for Python 3.13+ Free-Threaded (PEP 703)."""
    @staticmethod
    def open(repo_root: str, persist_db: Optional[str] = None) -> CodeGraphEngine: ...
    def get_project_overview(self) -> ProjectOverview: ...
    def search_symbols(self, query: str, limit: Optional[int] = None) -> List[SymbolRecord]: ...
    def get_call_graph(
        self,
        symbol_name: str,
        max_depth: Optional[int] = None,
        direction: Optional[str] = None,
    ) -> CallGraph: ...
    def build_context(
        self,
        query: str,
        max_tokens: Optional[int] = None,
        max_depth: Optional[int] = None,
    ) -> ContextBundle: ...
    def get_source_code(
        self,
        file_path: str,
        start_line: Optional[int] = None,
        end_line: Optional[int] = None,
    ) -> SourceExcerpt: ...
    def get_file_context(self, file_path: str) -> FileContext: ...
    def update_file(self, file_path: str, new_content: str) -> IncrementalReport: ...
    def analyze_impact(self, symbol_name: str, max_depth: Optional[int] = 5) -> ImpactReport: ...
    def analyze_file_impact(self, file_path: str, max_depth: Optional[int] = 5) -> FileImpactReport: ...

