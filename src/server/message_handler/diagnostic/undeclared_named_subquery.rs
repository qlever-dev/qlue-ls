//! Flags an `INCLUDE %name` without a matching definition
//! `WITH %name AS { ... }` before it.
//!
//! Mirrors the QLever error for undefined named subqueries. The order matters:
//! a named subquery can only include named subqueries that are defined before
//! it, so it can not include itself.
//!
//! NOTE: An `INCLUDE` without a name is a syntax error and not flagged here.

use crate::server::{
    Server,
    lsp::{
        base_types::LSPAny,
        diagnostic::{Diagnostic, DiagnosticCode, DiagnosticSeverity},
        textdocument::{Range, TextDocumentItem},
    },
};
use ll_sparql_parser::ast::{AstNode, IncludeClause, Unit};
use std::sync::LazyLock;

pub static CODE: LazyLock<DiagnosticCode> =
    LazyLock::new(|| DiagnosticCode::String("undeclared-named-subquery".to_string()));

pub(super) fn diagnostics(
    document: &TextDocumentItem,
    ast: &Unit,
    _server: &Server,
) -> Option<Vec<Diagnostic>> {
    Some(
        ast.syntax()
            .descendants()
            .filter_map(IncludeClause::cast)
            .filter(|include| include.definition().is_none())
            .filter_map(|include| {
                let name = include.name()?;
                Some(Diagnostic {
                    range: Range::from_byte_offset_range(
                        include.syntax().text_range(),
                        &document.text,
                    )
                    .expect("include text range should be in text"),
                    severity: DiagnosticSeverity::Error,
                    source: Some("qlue-ls".to_string()),
                    code: Some((*CODE).clone()),
                    code_description: None,
                    message: format!("'{name}' is not defined before this INCLUDE"),
                    data: Some(LSPAny::String(name)),
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod test {
    use super::{CODE, diagnostics};
    use crate::server::{
        lsp::{base_types::LSPAny, diagnostic::DiagnosticSeverity},
        message_handler::diagnostic::test_utils::{range_of, run},
    };
    use pretty_assertions::assert_eq;

    #[test]
    fn triggered_by_undefined_name() {
        let text = "SELECT * { { SELECT ?n { INCLUDE %a } } }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        let diagnostic = &result[0];
        assert_eq!(diagnostic.range, range_of(text, "INCLUDE %a", 0));
        assert_eq!(diagnostic.severity, DiagnosticSeverity::Error);
        assert_eq!(diagnostic.code, Some((*CODE).clone()));
        assert_eq!(diagnostic.data, Some(LSPAny::String("%a".to_string())));
        assert_eq!(
            diagnostic.message,
            "'%a' is not defined before this INCLUDE"
        );
    }

    #[test]
    fn triggered_only_for_undefined_names() {
        let text = "WITH %a AS { ?s ?p ?n } \
                    SELECT * { { SELECT ?n { INCLUDE %a } } { SELECT ?n { INCLUDE %typo } } }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].range, range_of(text, "INCLUDE %typo", 0));
    }

    #[test]
    fn triggered_by_later_definition() {
        let text = "WITH %b AS { { SELECT ?n { INCLUDE %a } } } WITH %a AS { ?s ?p ?n } \
                    SELECT * { { SELECT ?n { INCLUDE %b } } }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].range, range_of(text, "INCLUDE %a", 0));
    }

    #[test]
    fn triggered_by_self_include() {
        let text = "WITH %a AS { { SELECT ?n { INCLUDE %a } } } SELECT * { ?s ?p ?o }";
        assert_eq!(run(diagnostics, text).len(), 1);
    }

    #[test]
    fn not_triggered_by_defined_names() {
        let text = "PREFIX ex: <http://example.org/> \
                    WITH %a AS { ?s ex:p ?n } \
                    WITH %b AS { { SELECT ?n { INCLUDE %a } } } \
                    SELECT * { { SELECT ?n { INCLUDE %a } } { SELECT ?n { INCLUDE %b } } }";
        assert_eq!(run(diagnostics, text), vec![]);
    }

    #[test]
    fn not_triggered_by_missing_name() {
        assert_eq!(
            run(diagnostics, "SELECT * { { SELECT ?n { INCLUDE } } }"),
            vec![]
        );
    }
}
