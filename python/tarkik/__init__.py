"""Tarkik Engine: High-performance code intelligence and knowledge graph SDK."""

from __future__ import annotations

try:
    # Native PyO3 extension module compiled inside the tarkik package
    from .tarkik import (
        AffectedTest,
        BudgetReport,
        CallEdge,
        CallGraph,
        ContextBundle,
        DownstreamFile,
        EvidenceExcerpt,
        FileContext,
        FileImpactReport,
        ImpactReport,
        ImpactedCaller,
        IncrementalReport,
        ProjectOverview,
        SourceExcerpt,
        SymbolRecord,
        TarkikEngine,
    )
except ImportError as e:
    raise ImportError(
        "Failed to load native 'tarkik' Rust extension module. "
        "Install a pre-built release wheel (`pip install tarkik-*.whl`) "
        "or build from source (`pip install .` or `maturin develop`)."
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
    "ImpactedCaller",
    "AffectedTest",
    "DownstreamFile",
    "ImpactReport",
    "FileImpactReport",
]

__version__ = "0.1.0"

