use crate::{parse, parse_query, parse_update, syntax_kind::SyntaxKind, SyntaxNode};

#[test]
fn parse_tokens_after() {
    let input = "SELECT * WHERE {} hay";
    let root = parse_query(input).0;
    println!("{:#?}", root);
    assert!(matches!(
        root.last_token().unwrap().kind(),
        SyntaxKind::Error
    ));
}

#[test]
fn parse_tokens_before() {
    // NOTE: unexpected leading tokens must not produce an empty tree,
    // the entry point always yields a lossless UpdateUnit node
    let input = "dings\nCLEAR <GraphRef>;";
    let root = parse_update(input).0;
    assert_eq!(root.kind(), SyntaxKind::UpdateUnit);
    assert_eq!(root.text().to_string(), input);
}

#[test]
fn recover_select_clause_before_where() {
    // NOTE: the broken SelectClause must not swallow the WHERE token,
    // the WhereClause should still parse completely
    let input = "SELECT WHERE { ?a ?b ?c }";
    let root = parse_query(input).0;
    println!("{:#?}", root);
    let where_clause = root
        .descendants()
        .find(|node| node.kind() == SyntaxKind::WhereClause)
        .expect("WhereClause should exist");
    let vars: Vec<_> = where_clause
        .descendants()
        .filter(|node| node.kind() == SyntaxKind::Var)
        .collect();
    assert_eq!(vars.len(), 3);
}

fn count_nodes(root: &SyntaxNode, kind: SyntaxKind) -> usize {
    root.descendants()
        .filter(|node| node.kind() == kind)
        .count()
}

#[test]
fn parse_chained_named_subqueries() {
    let input = "WITH %a AS { ?s ?p ?o } \
                 WITH %b AS { { SELECT ?s WHERE { INCLUDE %a } } } \
                 ASK { { SELECT ?s { INCLUDE %b } } }";
    let (root, errors) = parse_query(input);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(count_nodes(&root, SyntaxKind::NamedSubqueryDefinition), 2);
    assert_eq!(count_nodes(&root, SyntaxKind::IncludeClause), 2);
}

#[test]
fn with_is_disambiguated_by_operation_type() {
    // NOTE: `WITH` starts a named subquery in queries,
    // and sets the graph in updates
    let (query, errors) =
        parse("WITH %a AS { ?s ?p ?o } SELECT ?s { { SELECT ?s { INCLUDE %a } } }");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(query.kind(), SyntaxKind::QueryUnit);
    assert_eq!(count_nodes(&query, SyntaxKind::NamedSubqueryDefinition), 1);

    let (update, errors) = parse("WITH <g> DELETE { ?s ?p ?o } WHERE { ?s ?p ?o }");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(update.kind(), SyntaxKind::UpdateUnit);
    assert_eq!(count_nodes(&update, SyntaxKind::Modify), 1);
    assert_eq!(count_nodes(&update, SyntaxKind::NamedSubqueryDefinition), 0);
}

#[test]
fn blazegraph_named_subquery_is_an_error() {
    // NOTE: only the QLever order (`WITH %name AS { ... }`) is supported
    let input = "SELECT ?s WITH { SELECT ?s { ?s ?p ?o } } AS %a WHERE { INCLUDE %a }";
    let (root, errors) = parse_query(input);
    assert!(!errors.is_empty());
    assert_eq!(root.text().to_string(), input);
}

#[test]
fn recover_incomplete_named_subquery() {
    // NOTE: the query after a broken definition should still be parsed
    for input in [
        "WITH AS { ?s ?p ?o } SELECT ?s WHERE { ?s ?p ?o }",
        "WITH %a { ?s ?p ?o } SELECT ?s WHERE { ?s ?p ?o }",
        "SELECT ?s WHERE { INCLUDE }",
    ] {
        let (root, errors) = parse_query(input);
        assert!(!errors.is_empty(), "{input}");
        assert_eq!(root.text().to_string(), input);
        assert_eq!(count_nodes(&root, SyntaxKind::SelectQuery), 1, "{input}");
    }
}
