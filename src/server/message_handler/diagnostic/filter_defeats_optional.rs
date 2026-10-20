//! Flags variables in a `FILTER` that are only bound by an `OPTIONAL` of the
//! same group, if the filter removes every solution where they are unbound.
//!
//! A comparison like `?age > 18` errors for an unbound `?age`, so the filter
//! removes exactly the solutions the `OPTIONAL` was meant to keep, and the
//! `OPTIONAL` behaves like a required pattern. Usually the filter belongs
//! inside the `OPTIONAL`, but the query may also be intentional, so this is a
//! heuristic.
//!
//! NOTE: Filters that can handle unbound variables, i.e. that contain `BOUND`,
//! `COALESCE`, `IF` or `||`, are not flagged. Neither are filters inside
//! `EXISTS`/`NOT EXISTS`, which see the variables of the outer solution.

use super::{
    bound_variables,
    query_scope::used_variables,
    unbound_filter_variable::{enclosing_group, inside_exists, outer_variables},
    warning,
};
use crate::server::{
    Server,
    lsp::{
        diagnostic::{Diagnostic, DiagnosticCode},
        textdocument::TextDocumentItem,
    },
};
use ll_sparql_parser::{
    SyntaxNode,
    ast::{AstNode, Filter, Unit},
    syntax_kind::SyntaxKind,
};
use std::{collections::HashSet, sync::LazyLock};

pub static CODE: LazyLock<DiagnosticCode> =
    LazyLock::new(|| DiagnosticCode::String("filter-defeats-optional".to_string()));

pub(super) fn diagnostics(
    document: &TextDocumentItem,
    ast: &Unit,
    _server: &Server,
) -> Option<Vec<Diagnostic>> {
    let diagnostics: Vec<Diagnostic> = ast
        .syntax()
        .descendants()
        .filter_map(Filter::cast)
        .filter(|filter| !inside_exists(filter.syntax()) && !handles_unbound(filter.syntax()))
        .filter_map(|filter| {
            let group = enclosing_group(&filter)?;
            let (optional, required): (Vec<_>, Vec<_>) = group.children().partition(is_optional);
            let required_variables: HashSet<String> = required
                .into_iter()
                .flat_map(bound_variables)
                .chain(outer_variables(&group))
                .map(|var| var.var_name())
                .collect();
            let optional_variables: HashSet<String> = optional
                .into_iter()
                .flat_map(bound_variables)
                .map(|var| var.var_name())
                .filter(|name| !required_variables.contains(name))
                .collect();
            // INFO: Every variable is reported once per filter, at its first occurrence.
            let mut reported = HashSet::new();
            Some(
                used_variables(filter.syntax())
                    .into_iter()
                    .filter(move |var| {
                        optional_variables.contains(&var.var_name())
                            && reported.insert(var.var_name())
                    }),
            )
        })
        .flatten()
        .map(|var| {
            let message = format!(
                "The FILTER removes every result where {var} is unbound, \
                 so the OPTIONAL that binds {var} is effectively required",
                var = var.syntax().text()
            );
            warning(document, var.syntax(), &CODE, message)
        })
        .collect();

    (!diagnostics.is_empty()).then_some(diagnostics)
}

/// Whether `element` of a group graph pattern is an `OPTIONAL`.
fn is_optional(element: &SyntaxNode) -> bool {
    element.kind() == SyntaxKind::GraphPatternNotTriples
        && element
            .first_child()
            .is_some_and(|child| child.kind() == SyntaxKind::OptionalGraphPattern)
}

/// Whether the expression of `filter` may be true for unbound variables.
fn handles_unbound(filter: &SyntaxNode) -> bool {
    filter.descendants_with_tokens().any(|element| {
        matches!(
            element.kind(),
            SyntaxKind::BOUND | SyntaxKind::COALESCE | SyntaxKind::IF | SyntaxKind::DoublePipe
        )
    })
}

#[cfg(test)]
mod test {
    use super::{CODE, diagnostics};
    use crate::server::{
        lsp::diagnostic::DiagnosticSeverity,
        message_handler::diagnostic::test_utils::{range_of, run},
    };
    use pretty_assertions::assert_eq;

    #[test]
    fn triggered_by_filter_after_optional() {
        let text = "SELECT * WHERE { ?person a <Person> OPTIONAL { ?person <age> ?age } FILTER (?age > 18) }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        let diagnostic = &result[0];
        assert_eq!(diagnostic.range, range_of(text, "?age", 1));
        assert_eq!(diagnostic.severity, DiagnosticSeverity::Warning);
        assert_eq!(diagnostic.code, Some((*CODE).clone()));
        assert!(diagnostic.message.contains("?age"));
    }

    #[test]
    fn triggered_by_filter_before_optional() {
        // NOTE: A filter applies to the whole group, independent of its position.
        let text = "SELECT * WHERE { ?s <p> ?o FILTER (?v > 1) OPTIONAL { ?o <q> ?v } }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].range, range_of(text, "?v", 0));
    }

    #[test]
    fn triggered_once_per_variable() {
        let text = "SELECT * WHERE { ?s <p> ?o OPTIONAL { ?o <q> ?v } FILTER (?v > 1 && ?v < 10) }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].range, range_of(text, "?v", 1));
    }

    #[test]
    fn triggered_by_negation() {
        // NOTE: The negation of an error is still an error.
        let text = "SELECT * WHERE { ?s <p> ?o OPTIONAL { ?o <q> ?v } FILTER (!(?v > 1)) }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn triggered_by_variable_of_nested_optional() {
        let text = "SELECT * WHERE { ?s <p> ?o OPTIONAL { ?o <q> ?v OPTIONAL { ?v <r> ?w } FILTER (?w > 1) } }";
        let result = run(diagnostics, text);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].range, range_of(text, "?w", 1));
    }

    #[test]
    fn not_triggered_by_filter_inside_optional() {
        let result = run(
            diagnostics,
            "SELECT * WHERE { ?person a <Person> OPTIONAL { ?person <age> ?age FILTER (?age > 18) } }",
        );
        assert!(result.is_empty());
    }

    #[test]
    fn not_triggered_by_required_variable() {
        let result = run(
            diagnostics,
            "SELECT * WHERE { ?s <p> ?o OPTIONAL { ?s <q> ?v } FILTER (?o > 1) }",
        );
        assert!(result.is_empty());
    }

    #[test]
    fn not_triggered_by_variable_also_bound_outside_optional() {
        let result = run(
            diagnostics,
            "SELECT * WHERE { OPTIONAL { ?s <q> ?v } ?s <p> ?v FILTER (?v > 1) }",
        );
        assert!(result.is_empty());
    }

    #[test]
    fn not_triggered_by_variable_bound_before_outer_optional() {
        // NOTE: The filter of an OPTIONAL also sees the variables bound before the OPTIONAL.
        let result = run(
            diagnostics,
            "SELECT * WHERE { ?s <p> ?v OPTIONAL { ?s <q> ?o OPTIONAL { ?o <r> ?v } FILTER (?v > 1) } }",
        );
        assert!(result.is_empty());
    }

    #[test]
    fn not_triggered_by_filter_handling_unbound() {
        for filter in [
            "FILTER (!BOUND(?v) || ?v > 1)",
            "FILTER (BOUND(?v))",
            "FILTER (COALESCE(?v, 0) < 1)",
            "FILTER (IF(BOUND(?v), ?v > 1, true))",
            "FILTER (?v > 1 || ?o > 1)",
        ] {
            let text = format!("SELECT * WHERE {{ ?s <p> ?o OPTIONAL {{ ?o <q> ?v }} {filter} }}");
            let result = run(diagnostics, &text);
            assert!(result.is_empty(), "{filter}");
        }
    }

    #[test]
    fn not_triggered_by_variable_only_in_exists() {
        let result = run(
            diagnostics,
            "SELECT * WHERE { ?s <p> ?o OPTIONAL { ?o <q> ?v } FILTER NOT EXISTS { ?v <r> ?o } }",
        );
        assert!(result.is_empty());
    }

    #[test]
    fn not_triggered_inside_exists() {
        let result = run(
            diagnostics,
            "SELECT * WHERE { ?s <p> ?v FILTER EXISTS { OPTIONAL { ?s <q> ?v } FILTER (?v > 1) } }",
        );
        assert!(result.is_empty());
    }

    #[test]
    fn not_triggered_by_optional_of_other_group() {
        let result = run(
            diagnostics,
            "SELECT * WHERE { ?s <p> ?o { OPTIONAL { ?o <q> ?v } } FILTER (?v > 1) }",
        );
        assert!(result.is_empty());
    }
}
