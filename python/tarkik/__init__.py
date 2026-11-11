"""Tarkik Engine: High-performance code intelligence and knowledge graph SDK."""

from __future__ import annotations

try:
    # Native PyO3 extension module
    from .tarkik import (
        TarkikEngine,
        SymbolRecord,
        CallEdge,
        CallGraph,
        ProjectOverview,
        BudgetReport,
        EvidenceExcerpt,
        ContextBundle,
        SourceExcerpt,
        FileContext,
        IncrementalReport,
    )
except ImportError:
    try:
        from tarkik import (
            TarkikEngine,
            SymbolRecord,
            CallEdge,
            CallGraph,
            ProjectOverview,
            BudgetReport,
            EvidenceExcerpt,
            ContextBundle,
            SourceExcerpt,
            FileContext,
            IncrementalReport,
        )
    except ImportError as e:
        raise ImportError(
            "Failed to load native 'tarkik' Rust extension module. "
            "Ensure the extension is built via `maturin develop` or `pip install .`."
        ) from e

__all__ = [
    "TarkikEngine",
    "SymbolRecord",
    "CallEdge",
    "CallGraph",
    "ProjectOverview",
    "BudgetReport",
    "EvidenceExcerpt",
    "ContextBundle",
    "SourceExcerpt",
    "FileContext",
    "IncrementalReport",
]

__version__ = "0.1.0"

