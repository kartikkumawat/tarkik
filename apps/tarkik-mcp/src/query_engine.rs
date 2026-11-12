//! Advanced multi-predicate search engine supporting Regex, Boolean OR/AND,
//! Docstring natural language matching, and Typo-tolerant fuzzy search.

use regex::{Regex, RegexBuilder};

/// Represents a compiled search predicate.
#[derive(Debug)]
pub enum SearchPredicate {
    /// Regular expression pattern matching.
    Regex(Regex),
    /// Disjunctive boolean `OR` terms (matches if ANY term matches).
    OrTerms(Vec<String>),
    /// Conjunctive boolean `AND` terms (matches if ALL terms match).
    AndTerms(Vec<String>),
    /// Case-insensitive plain substring matching with fuzzy fallback.
    Substring(String),
}

impl SearchPredicate {
    /// Parses an incoming user/AI query into an optimal search predicate.
    ///
    /// Automatically detects:
    /// - Explicit regex syntax (e.g. `fn.*save|checkpoint`, `^get_.*`)
    /// - Boolean `OR` / `|` syntax (e.g. `compress OR snapshot OR checkpoint`, `compress | zip`)
    /// - Boolean `AND` syntax (e.g. `wal AND pragma`)
    /// - Plain terms with fuzzy typo tolerance
    pub fn parse(query: &str, force_regex: bool) -> Self {
        let trimmed = query.trim();

        // 1. Force regex or explicit regex metacharacters
        if force_regex || is_explicit_regex(trimmed) {
            if let Ok(re) = RegexBuilder::new(trimmed).case_insensitive(true).build() {
                return Self::Regex(re);
            }
        }

        // 2. Boolean OR detection ("foo OR bar", "foo || bar", "foo | bar")
        if trimmed.contains(" OR ")
            || trimmed.contains(" || ")
            || (trimmed.contains('|') && !trimmed.contains('\\'))
        {
            let terms: Vec<String> = if trimmed.contains(" OR ") {
                trimmed
                    .split(" OR ")
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            } else if trimmed.contains(" || ") {
                trimmed
                    .split(" || ")
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            } else {
                trimmed
                    .split('|')
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            };

            if terms.len() > 1 {
                return Self::OrTerms(terms);
            }
        }

        // 3. Boolean AND detection ("foo AND bar", "foo && bar")
        if trimmed.contains(" AND ") || trimmed.contains(" && ") {
            let terms: Vec<String> = if trimmed.contains(" AND ") {
                trimmed
                    .split(" AND ")
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            } else {
                trimmed
                    .split(" && ")
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            };

            if terms.len() > 1 {
                return Self::AndTerms(terms);
            }
        }

        // 4. Multi-word natural language query without explicit quotes
        if trimmed.contains(' ') && !trimmed.starts_with('"') {
            let terms: Vec<String> = trimmed
                .split_whitespace()
                .map(|s| {
                    s.trim_matches(|c: char| !c.is_alphanumeric() && c != '_')
                        .to_lowercase()
                })
                .filter(|s| s.len() >= 2)
                .collect();
            if terms.len() > 1 {
                return Self::OrTerms(terms);
            }
        }

        // 5. Default: Case-insensitive Substring with fuzzy fallback
        let clean = trimmed.trim_matches('"').to_lowercase();
        Self::Substring(clean)
    }

    /// Evaluates whether text satisfies this predicate and returns a relevance score.
    ///
    /// Score Range:
    /// - `100`: Exact text equality
    /// - `80`: Prefix match
    /// - `60`: Regular expression or substring match
    /// - `40`: Typo / Fuzzy edit-distance match
    /// - `0`: No match
    pub fn score_text(&self, text: &str) -> u32 {
        let text_lower = text.to_lowercase();

        match self {
            Self::Regex(re) => {
                if let Some(m) = re.find(text) {
                    if m.start() == 0 && m.end() == text.len() {
                        100
                    } else if m.start() == 0 {
                        80
                    } else {
                        60
                    }
                } else {
                    0
                }
            }

            Self::OrTerms(terms) => {
                let mut best_score = 0;
                let mut matches_count = 0;
                for term in terms {
                    if text_lower == *term {
                        best_score = best_score.max(100);
                        matches_count += 1;
                    } else if text_lower.starts_with(term) {
                        best_score = best_score.max(80);
                        matches_count += 1;
                    } else if text_lower.contains(term) {
                        best_score = best_score.max(60);
                        matches_count += 1;
                    } else if term.len() >= 4 && compute_levenshtein(&text_lower, term) <= 1 {
                        best_score = best_score.max(40);
                        matches_count += 1;
                    }
                }
                if matches_count > 1 {
                    best_score = (best_score + (matches_count as u32 * 10)).min(100);
                }
                best_score
            }

            Self::AndTerms(terms) => {
                for term in terms {
                    if !text_lower.contains(term) {
                        return 0;
                    }
                }
                60
            }

            Self::Substring(query) => {
                if text_lower == *query {
                    100
                } else if text_lower.starts_with(query) {
                    80
                } else if text_lower.contains(query) {
                    60
                } else if query.len() >= 4 && compute_levenshtein(&text_lower, query) <= 1 {
                    40
                } else {
                    0
                }
            }
        }
    }
}

/// Detects if a query contains explicit regex operators.
fn is_explicit_regex(query: &str) -> bool {
    let indicators = [".*", "^", "$", "(?", "\\d", "\\w", "\\s", "[", "]"];
    indicators.iter().any(|&ind| query.contains(ind))
}

/// Computes Levenshtein edit distance between two strings with early exit limit.
pub fn compute_levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();

    let m = a_chars.len();
    let n = b_chars.len();

    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }

    if (m as isize - n as isize).unsigned_abs() > 2 {
        return 999;
    }

    let mut prev = (0..=n).collect::<Vec<usize>>();
    let mut curr = vec![0; n + 1];

    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = if a_chars[i - 1] == b_chars[j - 1] {
                0
            } else {
                1
            };
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev.clone_from_slice(&curr);
    }

    prev[n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_regex_predicate() {
        let pred = SearchPredicate::parse("save.*snapshot", false);
        assert!(matches!(pred, SearchPredicate::Regex(_)));
        assert_eq!(pred.score_text("save_snapshot"), 100);
        assert_eq!(pred.score_text("StorageEngine::save_snapshot"), 60);
        assert_eq!(pred.score_text("load_snapshot"), 0);
    }

    #[test]
    fn test_or_predicate() {
        let pred = SearchPredicate::parse("compress OR snapshot OR checkpoint", false);
        assert!(matches!(pred, SearchPredicate::OrTerms(_)));
        assert!(pred.score_text("create_snapshot") > 0);
        assert!(pred.score_text("compress_data") > 0);
        assert!(pred.score_text("load_checkpoint") > 0);
        assert_eq!(pred.score_text("unrelated_func"), 0);
    }

    #[test]
    fn test_and_predicate() {
        let pred = SearchPredicate::parse("sqlite AND wal", false);
        assert!(matches!(pred, SearchPredicate::AndTerms(_)));
        assert_eq!(pred.score_text("sqlite_wal_mode"), 60);
        assert_eq!(pred.score_text("sqlite_only"), 0);
    }

    #[test]
    fn test_fuzzy_predicate() {
        let pred = SearchPredicate::parse("snpshot", false);
        // "snapshot" has 1 char difference with "snpshot" -> matches fuzzy!
        assert_eq!(pred.score_text("snapshot"), 40);
    }
}
