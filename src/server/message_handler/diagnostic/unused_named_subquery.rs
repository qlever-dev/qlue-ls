//! Flags named subqueries `WITH %name AS { ... }` that are never included.
//!
//! An `INCLUDE` inside of another named subquery counts as use, even if that
//! one is unused itself. An `INCLUDE` before the definition does not count,
//! it can not refer to it (see `undeclared_named_subquery`).
//!
//! NOTE: Only `WITH %name` is flagged, since the definition can be long.

use super::warning;
use crate::server::{
    Server,
    lsp::{
        base_types::LSPAny,
        diagnostic::{Diagnostic, DiagnosticCode},
        textdocument::{Range, TextDocumentItem},
    },
};
use ll_sparql_parser::{
    ast::{AstNode, IncludeClause, NamedSubqueryDefinition, Unit},
    syntax_kind::SyntaxKind,
};
use std::{collections::HashSet, sync::LazyLock};
use text_size::TextRange;

pub static CODE: LazyLock<DiagnosticCode> =
    LazyLock::new(|| DiagnosticCode::String("unused-named-subquery".to_string()));

pub(super) fn diagnostics(
    document: &TextDocumentItem,
    ast: &Unit,
    _server: &Server,
) -> Option<Vec<Diagnostic>> {
    let used_definitions: HashSet<TextRange> = ast
        .syntax()
        .descendants()
        .filter_map(IncludeClause::cast)
        .filter_map(|include| include.definition())
        .map(|definition| definition.syntax().text_range())
        .collect();
    Some(
        ast.syntax()
            .descendants()
            .filter_map(NamedSubqueryDefinition::cast)
            .filter(|definition| !used_definitions.contains(&definition.syntax().text_range()))
            .filter_map(|definition| {
                let name = definition
                    .syntax()
                    .children_with_tokens()
                    .find(|child| child.kind() == SyntaxKind::NAMED_SUBQUERY_NAME)?;
                let range = TextRange::new(
                    definition.syntax().text_range().start(),
                    name.text_range().end(),
                );
                let name = definition.name()?;
                Some(Diagnostic {
                    range: Range::from_byte_offset_range(range, &document.text)
                        .expect("definition text range should be in text"),
                    data: Some(LSPAny::String(name.clone())),
                    ..warning(
                        document,
                        definition.syntax(),
                        &CODE,
                        format!("'{name}' is defined here, but never included"),
                    )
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
    fn triggered_by_unused_definition() {
        let text = "PREFIX ex: <http://example.org/> \
                    WITH %a AS { ?s ex:p ?n } SELECT * { ?s ?p ?o }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        let diagnostic = &result[0];
        assert_eq!(diagnostic.range, range_of(text, "WITH %a", 0));
        assert_eq!(diagnostic.severity, DiagnosticSeverity::Warning);
        assert_eq!(diagnostic.code, Some((*CODE).clone()));
        assert_eq!(diagnostic.data, Some(LSPAny::String("%a".to_string())));
        assert_eq!(
            diagnostic.message,
            "'%a' is defined here, but never included"
        );
    }

    #[test]
    fn triggered_only_for_unused_definitions() {
        let text = "WITH %a AS { ?s ?p ?n } WITH %b AS { ?s ?p ?n } \
                    SELECT * { { SELECT ?n { INCLUDE %a } } }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].range, range_of(text, "WITH %b", 0));
    }

    #[test]
    fn include_in_unused_definition_counts_as_use() {
        let text = "WITH %a AS { ?s ?p ?n } WITH %b AS { { SELECT ?n { INCLUDE %a } } } \
                    SELECT * { ?s ?p ?o }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].range, range_of(text, "WITH %b", 0));
    }

    #[test]
    fn self_include_does_not_count_as_use() {
        let text = "WITH %a AS { { SELECT ?n { INCLUDE %a } } } SELECT * { ?s ?p ?o }";
        assert_eq!(run(diagnostics, text).len(), 1);
    }

    #[test]
    fn not_triggered_by_included_definitions() {
        let text = "WITH %a AS { ?s ?p ?n } WITH %b AS { { SELECT ?n { INCLUDE %a } } } \
                    SELECT * { { SELECT ?n { INCLUDE %b } } }";
        assert_eq!(run(diagnostics, text), vec![]);
    }

    #[test]
    fn not_triggered_by_update_with_graph() {
        let text = "WITH <g> DELETE { ?s ?p ?o } WHERE { ?s ?p ?o }";
        assert_eq!(run(diagnostics, text), vec![]);
    }
}
