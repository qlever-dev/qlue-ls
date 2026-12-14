//! Detects groups of triples within the same graph pattern that share a
//! subject and could be contracted into a single triple using the `;`
//! predicate-object list separator.
//!
//! Each triple of such a group is reported as an informational hint, carrying
//! the ranges of all triples in the group so a code action can merge them.

use std::{collections::HashMap, sync::LazyLock};

use crate::server::{
    Server,
    lsp::{
        base_types::LSPAny,
        diagnostic::{Diagnostic, DiagnosticCode, DiagnosticSeverity},
        textdocument::{Range, TextDocumentItem},
    },
};
use ll_sparql_parser::ast::{AstNode, GroupGraphPattern, QueryUnit, Triple, Unit};

pub static CODE: LazyLock<DiagnosticCode> =
    LazyLock::new(|| DiagnosticCode::String("same-subject".to_string()));

pub(crate) fn diagnostics(
    document: &TextDocumentItem,
    ast: &Unit,
    _server: &Server,
) -> Option<Vec<Diagnostic>> {
    let query_unit = ast.as_query()?;
    let groups = find_all_triple_groups(query_unit);
    Some(
        groups
            .into_iter()
            .flat_map(|(subject, triples)| {
                let ranges = LSPAny::LSPArray(
                    triples
                        .iter()
                        .map(|triple| {
                            let range = triple.syntax().text_range();
                            LSPAny::LSPObject(HashMap::from_iter([
                                (
                                    "start".to_string(),
                                    LSPAny::Uinteger(usize::from(range.start()) as u64),
                                ),
                                (
                                    "end".to_string(),
                                    LSPAny::Uinteger(usize::from(range.end()) as u64),
                                ),
                            ]))
                        })
                        .collect(),
                );
                triples.into_iter().map(move |triple| Diagnostic {
                    range: Range::from_byte_offset_range(
                        triple.syntax().text_range(),
                        &document.text,
                    )
                    .expect("triple text range should be in text"),
                    severity: DiagnosticSeverity::Information,
                    code: Some((*CODE).clone()),
                    code_description: None,
                    source: None,
                    message: format!("Triple with same subject \"{}\" can be contracted", subject),
                    data: Some(ranges.clone()),
                })
            })
            .collect(),
    )
}

pub(crate) fn find_all_triple_groups(query_unit: &QueryUnit) -> Vec<(String, Vec<Triple>)> {
    let mut result = Vec::new();
    for ggp in query_unit
        .syntax()
        .descendants()
        .filter_map(GroupGraphPattern::cast)
    {
        let triples: Vec<_> = ggp
            .triple_blocks()
            .into_iter()
            .flat_map(|tb| tb.triples())
            .collect();
        let mut groups: HashMap<String, Vec<Triple>> = HashMap::new();
        for triple in triples.into_iter().filter(|triple| !triple.has_error()) {
            if let Some(subject) = triple.subject() {
                groups
                    .entry(subject.text())
                    .and_modify(|group| group.push(triple.clone()))
                    .or_insert(vec![triple]);
            }
        }
        for (subject, triples) in groups.into_iter() {
            if triples.len() >= 2 {
                result.push((subject, triples));
            }
        }
    }
    result
}

#[cfg(test)]
mod test {
    use super::{CODE, diagnostics};
    use crate::server::{
        lsp::{diagnostic::DiagnosticSeverity, textdocument::Range},
        message_handler::diagnostic::test_utils::run,
    };
    use indoc::indoc;
    use pretty_assertions::assert_eq;

    #[test]
    fn triggered_by_triples_with_same_subject() {
        let mut result = run(
            diagnostics,
            indoc!(
                "SELECT * WHERE {
                   ?s ?p ?o .
                   ?s ?q ?r
                 }"
            ),
        );
        result.sort_by_key(|diagnostic| diagnostic.range.start.line);
        assert_eq!(
            result.iter().map(|d| d.range.clone()).collect::<Vec<_>>(),
            vec![Range::new(1, 2, 1, 10), Range::new(2, 2, 2, 10)]
        );
        for diagnostic in result {
            assert_eq!(diagnostic.severity, DiagnosticSeverity::Information);
            assert_eq!(diagnostic.code, Some((*CODE).clone()));
        }
    }

    #[test]
    fn not_triggered_by_different_subjects() {
        let result = run(
            diagnostics,
            indoc!(
                "SELECT * WHERE {
                   ?s ?p ?o .
                   ?o ?q ?r
                 }"
            ),
        );
        assert!(result.is_empty());
    }

    #[test]
    fn not_triggered_by_contracted_triple() {
        let result = run(diagnostics, "SELECT * WHERE { ?s ?p ?o ; ?q ?r }");
        assert!(result.is_empty());
    }

    #[test]
    fn not_triggered_across_group_graph_patterns() {
        let result = run(
            diagnostics,
            indoc!(
                "SELECT * WHERE {
                   ?s ?p ?o .
                   OPTIONAL { ?s ?q ?r }
                 }"
            ),
        );
        assert!(result.is_empty());
    }
}
