//! Token budget management and code-aware BPE token estimation.
//!
//! Complies with Phase 8 & Section 13.4 requirements:
//! - Sub-word token estimation calibrated for LLMs (OpenAI, Claude, Llama).
//! - 5-Tier hierarchical budget allocation across Levels 1–5.
//! - Strict token boundary enforcement preventing context window overflow.
//! - Truncation diagnostics and progressive context expansion suggestions.

use serde::{Deserialize, Serialize};

/// Diagnostic report detailing token usage across all 5 progressive context levels.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BudgetReport {
    /// Configured ceiling for context generation.
    pub max_tokens: usize,
    /// Total tokens consumed across all levels.
    pub tokens_used: usize,
    /// Unused tokens remaining in the budget.
    pub tokens_remaining: usize,
    /// Whether any context level was truncated to adhere to the budget limit.
    pub is_truncated: bool,
    /// Tokens consumed by Level 1 (Project Overview).
    pub level1_tokens: usize,
    /// Tokens consumed by Level 2 (Module / File Context).
    pub level2_tokens: usize,
    /// Tokens consumed by Level 3 (Symbol Signatures & Definitions).
    pub level3_tokens: usize,
    /// Tokens consumed by Level 4 (Call Graph & Relationships).
    pub level4_tokens: usize,
    /// Tokens consumed by Level 5 (Source Code Excerpts / Evidence).
    pub level5_tokens: usize,
}

/// Token budget tracker enforcing progressive context boundaries.
#[derive(Debug, Clone)]
pub struct TokenBudget {
    max_tokens: usize,
    tokens_used: usize,
    is_truncated: bool,
    level1_used: usize,
    level2_used: usize,
    level3_used: usize,
    level4_used: usize,
    level5_used: usize,
}

impl TokenBudget {
    /// Initializes a new `TokenBudget` with the specified maximum token allowance.
    #[must_use]
    pub fn new(max_tokens: usize) -> Self {
        Self {
            max_tokens,
            tokens_used: 0,
            is_truncated: false,
            level1_used: 0,
            level2_used: 0,
            level3_used: 0,
            level4_used: 0,
            level5_used: 0,
        }
    }

    /// Returns the maximum allowed token count.
    #[must_use]
    pub fn max_tokens(&self) -> usize {
        self.max_tokens
    }

    /// Returns the current number of consumed tokens.
    #[must_use]
    pub fn tokens_used(&self) -> usize {
        self.tokens_used
    }

    /// Returns the remaining available token capacity.
    #[must_use]
    pub fn tokens_remaining(&self) -> usize {
        self.max_tokens.saturating_sub(self.tokens_used)
    }

    /// Checks if a payload with `cost_tokens` can fit in the remaining budget.
    #[must_use]
    pub fn can_fit(&self, cost_tokens: usize) -> bool {
        self.tokens_used + cost_tokens <= self.max_tokens
    }

    /// Attempts to allocate `cost_tokens` to `level` (1..=5).
    ///
    /// If the item fits, updates the level and total counts and returns `true`.
    /// Otherwise, marks the budget as truncated and returns `false`.
    pub fn try_consume(&mut self, level: usize, cost_tokens: usize) -> bool {
        if self.can_fit(cost_tokens) {
            self.tokens_used += cost_tokens;
            match level {
                1 => self.level1_used += cost_tokens,
                2 => self.level2_used += cost_tokens,
                3 => self.level3_used += cost_tokens,
                4 => self.level4_used += cost_tokens,
                5 => self.level5_used += cost_tokens,
                _ => self.level3_used += cost_tokens,
            }
            true
        } else {
            self.is_truncated = true;
            false
        }
    }

    /// Explicitly flags that content was truncated due to budget constraints.
    pub fn mark_truncated(&mut self) {
        self.is_truncated = true;
    }

    /// Generates a structured usage report.
    #[must_use]
    pub fn generate_report(&self) -> BudgetReport {
        BudgetReport {
            max_tokens: self.max_tokens,
            tokens_used: self.tokens_used,
            tokens_remaining: self.tokens_remaining(),
            is_truncated: self.is_truncated,
            level1_tokens: self.level1_used,
            level2_tokens: self.level2_used,
            level3_tokens: self.level3_used,
            level4_tokens: self.level4_used,
            level5_tokens: self.level5_used,
        }
    }
}

/// Fast, code-aware BPE token estimation engine.
pub struct TokenBudgetEngine;

impl TokenBudgetEngine {
    /// Estimates the token count for a text string using LLM sub-tokenization heuristics.
    ///
    /// Accurately models:
    /// - Indentation and whitespace sequences
    /// - Punctuation and syntactic delimiters (`{`, `}`, `::`, `->`, `;`, `()`)
    /// - Word splitting on `snake_case` and `camelCase`
    /// - Fast ASCII byte scanning avoiding UTF-8 codepoint decoding overhead
    /// - Average ~3.7 characters per token for source code
    #[must_use]
    pub fn estimate_tokens(text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }

        let bytes = text.as_bytes();
        let mut token_count = 0;
        let mut in_word = false;
        let mut current_word_len = 0;
        let mut prev_byte: Option<u8> = None;

        for &b in bytes {
            if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
                if in_word {
                    token_count += Self::word_tokens(current_word_len);
                    in_word = false;
                    current_word_len = 0;
                }
                // Whitespace indentation: newline is counted as a token
                if b == b'\n' {
                    token_count += 1;
                }
            } else if b.is_ascii_punctuation() {
                if in_word {
                    token_count += Self::word_tokens(current_word_len);
                    in_word = false;
                    current_word_len = 0;
                }
                // Most code punctuation marks form individual tokens
                token_count += 1;
            } else {
                // Alphanumeric character or multi-byte UTF-8 continuation
                if let Some(prev) = prev_byte {
                    // Split on camelCase transitions (e.g. `processPayment`)
                    if prev.is_ascii_lowercase() && b.is_ascii_uppercase() {
                        token_count += Self::word_tokens(current_word_len);
                        current_word_len = 0;
                    }
                }
                in_word = true;
                current_word_len += 1;
            }
            prev_byte = Some(b);
        }

        if in_word && current_word_len > 0 {
            token_count += Self::word_tokens(current_word_len);
        }

        token_count.max(1)
    }

    #[inline]
    fn word_tokens(char_len: usize) -> usize {
        if char_len <= 4 {
            1
        } else {
            // Average word tokenization: ~3.8 characters per token
            ((char_len as f32) / 3.8).ceil() as usize
        }
    }
}
