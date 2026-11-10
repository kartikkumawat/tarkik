#![warn(missing_docs)]
#![allow(clippy::useless_conversion)]

//! # CodeGraph Python SDK & Native Bindings
//!
//! Phase 9 Python SDK and PyO3 native module for **CodeGraph Engine**.
//! Complies with Python 3.13+ Free-Threaded (PEP 703) concurrency standards.

pub mod engine;
pub mod types;

use pyo3::prelude::*;

pub use engine::PyCodeGraphEngine;
pub use types::*;

/// Python module definition for `codegraph`.
#[pymodule]
fn codegraph(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyCodeGraphEngine>()?;
    m.add_class::<PySymbolRecord>()?;
    m.add_class::<PyCallEdge>()?;
    m.add_class::<PyCallGraph>()?;
    m.add_class::<PyProjectOverview>()?;
    m.add_class::<PyBudgetReport>()?;
    m.add_class::<PyEvidenceExcerpt>()?;
    m.add_class::<PyContextBundle>()?;
    m.add_class::<PySourceExcerpt>()?;
    m.add_class::<PyFileContext>()?;
    m.add_class::<PyIncrementalReport>()?;
    m.add_class::<PyImpactedCaller>()?;
    m.add_class::<PyAffectedTest>()?;
    m.add_class::<PyDownstreamFile>()?;
    m.add_class::<PyImpactReport>()?;
    m.add_class::<PyFileImpactReport>()?;
    Ok(())
}

