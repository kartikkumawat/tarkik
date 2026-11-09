//! Tantivy search schema definition and document representations.

use codegraph_core::{FileId, SymbolId};
use tantivy::schema::{Field, Schema, FAST, INDEXED, STORED, STRING, TEXT};
use tantivy::TantivyDocument;

/// Tantivy schema definition for CodeGraph full-text and lexical search.
#[derive(Clone)]
pub struct ContextSchema {
    /// Underlying Tantivy schema definition.
    pub schema: Schema,
    /// 64-bit Symbol ID.
    pub symbol_id: Field,
    /// 32-bit File ID.
    pub file_id: Field,
    /// Identifier name (e.g. `process_payment`).
    pub name: Field,
    /// Fully qualified hierarchical name (e.g. `BillingService::process_payment`).
    pub qualified_name: Field,
    /// Symbol kind (e.g. `function`, `class`, `method`).
    pub kind: Field,
    /// Relative path of enclosing source file.
    pub file_path: Field,
    /// Extracted documentation comment or docstring.
    pub docstring: Field,
    /// Human-readable signature.
    pub signature: Field,
    /// Extracted source code tokens for deep lexical matching.
    pub code_tokens: Field,
    /// Source revision ID / hash.
    pub revision: Field,
}

impl ContextSchema {
    /// Builds the standard CodeGraph search schema.
    pub fn build() -> Self {
        let mut builder = Schema::builder();

        let symbol_id = builder.add_u64_field("symbol_id", FAST | STORED | INDEXED);
        let file_id = builder.add_u64_field("file_id", FAST | STORED | INDEXED);

        let name = builder.add_text_field("name", TEXT | STORED);
        let qualified_name = builder.add_text_field("qualified_name", TEXT | STORED);
        let kind = builder.add_text_field("kind", STRING | STORED);
        let file_path = builder.add_text_field("file_path", TEXT | STORED);
        let docstring = builder.add_text_field("docstring", TEXT | STORED);
        let signature = builder.add_text_field("signature", STORED);
        let code_tokens = builder.add_text_field("code_tokens", TEXT);
        let revision = builder.add_text_field("revision", STRING | STORED);

        let schema = builder.build();

        Self {
            schema,
            symbol_id,
            file_id,
            name,
            qualified_name,
            kind,
            file_path,
            docstring,
            signature,
            code_tokens,
            revision,
        }
    }
}

/// A structured symbol document ready for ingestion into Tantivy.
#[derive(Debug, Clone)]
pub struct SearchDoc {
    /// Symbol ID.
    pub symbol_id: SymbolId,
    /// Enclosing File ID.
    pub file_id: FileId,
    /// Identifier name.
    pub name: String,
    /// Fully qualified name.
    pub qualified_name: String,
    /// Symbol kind string.
    pub kind: String,
    /// Enclosing file path.
    pub file_path: String,
    /// Optional docstring or documentation comment.
    pub docstring: Option<String>,
    /// Optional signature.
    pub signature: Option<String>,
    /// Optional source code tokens for lexical searching.
    pub code_tokens: Option<String>,
    /// Source revision hash.
    pub revision: String,
}

impl ContextSchema {
    /// Converts a `SearchDoc` into a Tantivy document.
    pub fn to_document(&self, doc: &SearchDoc) -> TantivyDocument {
        let mut tdoc = TantivyDocument::new();
        tdoc.add_u64(self.symbol_id, doc.symbol_id.as_u64());
        tdoc.add_u64(self.file_id, doc.file_id.as_u32() as u64);
        tdoc.add_text(self.name, &doc.name);
        tdoc.add_text(self.qualified_name, &doc.qualified_name);
        tdoc.add_text(self.kind, &doc.kind);
        tdoc.add_text(self.file_path, &doc.file_path);

        if let Some(ref docstring) = doc.docstring {
            tdoc.add_text(self.docstring, docstring);
        }
        if let Some(ref sig) = doc.signature {
            tdoc.add_text(self.signature, sig);
        }
        if let Some(ref tokens) = doc.code_tokens {
            tdoc.add_text(self.code_tokens, tokens);
        }
        tdoc.add_text(self.revision, &doc.revision);

        tdoc
    }
}

impl Default for ContextSchema {
    fn default() -> Self {
        Self::build()
    }
}
