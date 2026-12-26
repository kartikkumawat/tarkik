#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # Tarkik Context & Search
//!
//! Phase 8 Tantivy BM25 Full-Text & Lexical Search Index, Multi-Signal Context Ranking,
//! and 5-Tier Token Budget Engine for the **Tarkik Engine**.

pub mod builder;
pub mod error;
pub mod ppr_pack;
pub mod ranking;
pub mod schema;
pub mod search_index;
pub mod token_budget;

pub use builder::{
    decode_verified_cursor, encode_signed_cursor, ContextBundle, ContextBundleBuilder,
    ContextCursor,
};
pub use error::{ContextError, ContextResult};
pub use ppr_pack::{
    load_session_ledger, pack_context_ppr, rank_graph_ppr, rank_subgraph_ppr, short_line_hash,
    validate_session_id, with_session_lock, CacheMode, CanonicalHandleTarget, CoChangeEdge,
    PackBudgetBreakdown, PprPackResult, PprRankConfig, PprRankedNode, SessionLedger,
};
pub use ranking::{ContextRanker, RankedCandidate};
pub use schema::{ContextSchema, SearchDoc};
pub use search_index::{SearchIndex, SearchResult};
pub use token_budget::{BudgetReport, TokenBudget, TokenBudgetEngine};

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{FileId, SymbolId};

    #[test]
    fn test_tantivy_ram_index_and_bm25_search() {
        let index = SearchIndex::create_in_ram().expect("Failed to create RAM index");

        let doc1 = SearchDoc {
            symbol_id: SymbolId::new(101),
            file_id: FileId::new(1),
            name: "process_payment".to_string(),
            qualified_name: "BillingService::process_payment".to_string(),
            kind: "Method".to_string(),
            file_path: "src/billing.rs".to_string(),
            docstring: Some(
                "Processes customer credit card charges and handles refunds".to_string(),
            ),
            signature: Some("pub fn process_payment(&self, amount: f64) -> Result<()>".to_string()),
            code_tokens: Some("let stripe_token = self.token; charge(amount)".to_string()),
            revision: "rev_001".to_string(),
        };

        let doc2 = SearchDoc {
            symbol_id: SymbolId::new(102),
            file_id: FileId::new(1),
            name: "calculate_discount".to_string(),
            qualified_name: "BillingService::calculate_discount".to_string(),
            kind: "Method".to_string(),
            file_path: "src/billing.rs".to_string(),
            docstring: Some("Calculates promotional holiday discount percentage".to_string()),
            signature: Some("pub fn calculate_discount(&self, total: f64) -> f64".to_string()),
            code_tokens: Some("total * 0.15".to_string()),
            revision: "rev_001".to_string(),
        };

        index.index_symbol(&doc1).unwrap();
        index.index_symbol(&doc2).unwrap();
        index.commit().unwrap();

        assert_eq!(index.num_docs(), 2);

        // 1. Search by exact identifier name
        let hits = index.search("process_payment", 10).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].symbol_id, SymbolId::new(101));

        // 2. Search by natural language docstring concept
        let hits2 = index.search("promotional holiday discount", 10).unwrap();
        assert!(!hits2.is_empty());
        assert_eq!(hits2[0].symbol_id, SymbolId::new(102));

        // 3. Search by source code tokens
        let hits3 = index.search("stripe_token", 10).unwrap();
        assert!(!hits3.is_empty());
        assert_eq!(hits3[0].symbol_id, SymbolId::new(101));
    }

    #[test]
    fn test_incremental_symbol_deletion_and_update() {
        let index = SearchIndex::create_in_ram().unwrap();

        let doc = SearchDoc {
            symbol_id: SymbolId::new(200),
            file_id: FileId::new(2),
            name: "temporary_worker".to_string(),
            qualified_name: "worker::temporary_worker".to_string(),
            kind: "Function".to_string(),
            file_path: "src/worker.rs".to_string(),
            docstring: Some("Temporary background worker".to_string()),
            signature: Some("pub fn temporary_worker()".to_string()),
            code_tokens: None,
            revision: "rev_001".to_string(),
        };

        index.index_symbol(&doc).unwrap();
        index.commit().unwrap();
        assert_eq!(index.num_docs(), 1);

        // Remove the symbol (Principle 3 incremental cleanup)
        index.remove_symbol(SymbolId::new(200)).unwrap();
        index.commit().unwrap();
        assert_eq!(index.num_docs(), 0);

        let hits = index.search("temporary_worker", 10).unwrap();
        assert!(hits.is_empty(), "Deleted symbol must yield zero hits");
    }

    #[test]
    fn test_token_budget_estimation_and_enforcement() {
        let code = r#"
pub fn calculate_metrics(values: &[f64]) -> Result<MetricsSummary> {
    let sum: f64 = values.iter().sum();
    let count = values.len();
    Ok(MetricsSummary { sum, count })
}
"#;

        let tokens = TokenBudgetEngine::estimate_tokens(code);
        // Code has ~40-80 sub-tokens including syntax punctuation
        assert!(
            (25..=100).contains(&tokens),
            "Estimated tokens was: {}",
            tokens
        );

        let mut budget = TokenBudget::new(50);
        assert!(budget.can_fit(30));
        assert!(budget.try_consume(3, 30));
        assert_eq!(budget.tokens_used(), 30);
        assert_eq!(budget.tokens_remaining(), 20);

        // Exceed budget
        assert!(!budget.try_consume(3, 25));
        let report = budget.generate_report();
        assert!(report.is_truncated);
        assert_eq!(report.tokens_used, 30);
    }
}
