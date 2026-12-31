//! Tree-sitter parser runtime, iterative heap AST traversal, and declaration extractor.
//!
//! Provides thread-safe parsing routines, depth-guarded iterative AST walking,
//! syntactic declaration extraction (functions, classes, structs, traits, parameters),
//! and reusable parser pools for parallel execution engines.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod arena_pool;
pub mod cfg;
pub mod cst_walker;
pub mod declaration;
pub mod dfg;
pub mod error;
pub mod parser;
pub mod pipeline;
pub mod pool;
pub mod reader;
pub mod span_utils;
pub mod syntax_error;
pub mod traversal;

pub use arena_pool::{
    ConsumerStrId, ConsumerStringTable, LocalStrId, OwnedArenaPool, WorkerScratch,
};
pub use cfg::{
    diff_cfgs, extract_function_cfgs, CfgDelta, CfgEdge, CfgEdgeKind, CfgNode, CfgNodeKind,
    FunctionCfg, FunctionKey,
};
pub use cst_walker::{
    safe_utf8_text, walk_cst_cursor, CstWalkOutput, KindTag, LanguageKindTable, PreResolvedFields,
};
pub use declaration::{DeclarationFlags, ParsedDeclaration};
pub use dfg::{
    diff_dfgs, extract_function_dfgs, DfgAdvisory, DfgAdvisoryKind, DfgBinding, DfgBindingKind,
    DfgDeltaWarning, FunctionDfg,
};
pub use error::{ParserError, ParserResult};
pub use parser::{ParsedFile, TarkikParser};
pub use pipeline::{
    count_source_lines, count_source_lines_bytes, IngestionPipeline, IngestionSummary,
    ParsedFileSummary,
};
pub use pool::ParserPool;
pub use reader::{
    read_and_process_bounded, read_bounded_into, shrink_reusable_buf, MAX_FILE_BYTES,
};
pub use span_utils::node_to_span;
pub use syntax_error::SyntaxError;
pub use traversal::{
    walk_ast_iterative, AstStackFrame, TraversalControl, DEFAULT_MAX_TRAVERSAL_DEPTH,
};
