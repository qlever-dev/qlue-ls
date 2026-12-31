mod utils;
use std::{
    fs::File,
    io::{Read, Write},
    str::FromStr,
};

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::Ident;
use ungrammar::{Grammar, Rule, Token};
use utils::{compute_first, is_nullable, FirstSet};

pub fn generate() {
    let mut file = File::open("sparql12-qlever.ungram").expect("File should exist");
    let mut contents = String::new();
    file.read_to_string(&mut contents)
        .expect("could not read file");
    let grammar = ungrammar::Grammar::from_str(&contents).unwrap();
    let first = compute_first(&grammar);

    if std::env::var("GENERATE_TYPES").map_or(false, |env| env == "1") {
        generate_types(&grammar);
    }
    if std::env::var("GENERATE_PARSER").map_or(false, |env| env == "1") {
        generate_parser(&grammar, &first);
    }

    if std::env::var("GENERATE_RULES").map_or(false, |env| env == "1") {
        generate_rules(&grammar);
    }
}

// NOTE: rules that get Seq-level error synchronization; conservative
// whitelist for now, may grow once the produced trees are validated
const STRUCTURAL_RULES: &[&str] = &[
    "SelectQuery",
    "ConstructQuery",
    "AskQuery",
    "DescribeQuery",
    "GroupGraphPattern",
];

/// FIRST of a sequence suffix: union of FIRSTs left to right,
/// stopping at the first non-nullable element.
fn seq_tail_first(first: &FirstSet, tail: &[Rule], grammar: &Grammar) -> Vec<Token> {
    let mut set = std::collections::HashSet::new();
    for rule in tail {
        set.extend(first.get_first_of(rule, grammar));
        if !is_nullable(rule, grammar) {
            break;
        }
    }
    let mut tokens: Vec<Token> = set.into_iter().collect();
    tokens.sort();
    tokens
}

fn generate_rule(
    grammar: &Grammar,
    rule: &Rule,
    first: &FirstSet,
    rule_root: &Ident,
) -> TokenStream {
    match rule {
        Rule::Labeled {
            label: _,
            rule: other,
        } => generate_rule(grammar, other, first, rule_root),
        Rule::Node(node) => {
            let ident = format_ident!("parse_{}", grammar[*node].name);
            quote! {#ident (p);}
        }
        Rule::Token(token) => {
            let ident = generate_token_kind(&grammar[*token].name);
            quote! {p.expect(SyntaxKind::#ident);}
        }
        Rule::Seq(rules) => rules
            .iter()
            .enumerate()
            .map(|(i, other)| {
                let parse_rule = generate_rule(grammar, other, first, rule_root);
                // NOTE: in structural rules, synchronize before each non-nullable
                // element: skip junk into an error node until a token the
                // remaining sequence can start with.
                // No guard before the first element — junk before a rule
                // starts is the caller's responsibility.
                if i == 0
                    || is_nullable(other, grammar)
                    || !STRUCTURAL_RULES.contains(&rule_root.to_string().as_str())
                {
                    return parse_rule;
                }
                let sync_set: Vec<TokenStream> = seq_tail_first(first, &rules[i..], grammar)
                    .iter()
                    .map(|token| {
                        let kind = generate_token_kind(&grammar[*token].name);
                        quote! { SyntaxKind::#kind }
                    })
                    .collect();
                quote! {
                    if !p.at_any(&[#(#sync_set),*]) && !p.eof() {
                        p.error_until(vec![#(#sync_set),*], &[#(#sync_set),*]);
                    }
                    #parse_rule
                }
            })
            .collect(),
        Rule::Alt(rules) => {
            let match_arms: Vec<TokenStream> = rules
                .iter()
                .map(|other_rule| {
                    let tokens: Vec<TokenStream> = first
                        .get_first_of_sorted(other_rule, grammar)
                        .iter()
                        .map(|token| {
                            let kind = generate_token_kind(&grammar[*token].name);
                            quote! { SyntaxKind::#kind }
                        })
                        .collect();
                    let parse_rule = generate_rule(grammar, other_rule, first, rule_root);
                    quote! {
                        #(#tokens )|* => {
                            #parse_rule
                        }
                    }
                })
                .collect();
            let expected: Vec<TokenStream> = rules
                .iter()
                .flat_map(|rule| first.get_first_of_sorted(rule, grammar))
                .map(|token| {
                    let kind = generate_token_kind(&grammar[token].name);
                    quote! { SyntaxKind::#kind }
                })
                .collect();
            let catch_arm = match is_nullable(rule, grammar) {
                true => quote! {
                    _ => {}
                },
                false => quote! {
                    _ =>{
                        p.advance_with_error(vec![#(#expected),*]);
                    }
                },
            };
            quote! {
                match p.nth(0){
                  #(#match_arms)*,
                  SyntaxKind::Eof => {
                        p.close(marker, SyntaxKind::#rule_root);
                        let marker = p.open();
                        p.close(marker, SyntaxKind::Error);
                        return
                  },
                  #catch_arm
                };
            }
        }
        Rule::Opt(other_rule) => {
            let first_set: Vec<TokenStream> = first
                .get_first_of_sorted(other_rule, grammar)
                .iter()
                .map(|token| generate_token_kind(&grammar[*token].name))
                .map(|ident| quote! {SyntaxKind::#ident})
                .collect();

            let parse_rule = generate_rule(grammar, other_rule, first, rule_root);
            quote! {
                if p.at_any(&[#(#first_set),*]){
                #parse_rule
                }
            }
        }
        Rule::Rep(other_rule) => {
            let first_set: Vec<TokenStream> = generate_first_set(first, rule, grammar);
            let parse_rule = generate_rule(grammar, other_rule, first, rule_root);
            quote! {
                while [#(#first_set),*].contains(&p.nth(0)) {
                    let checkpoint = p.pos();
                    #parse_rule
                    // NOTE: guard against non-consuming iterations,
                    // error recovery may refuse to consume recovery tokens
                    if p.pos() == checkpoint {
                        break;
                    }
                }
            }
        }
    }
}

fn generate_first_set(first: &FirstSet, rule: &Rule, grammar: &Grammar) -> Vec<TokenStream> {
    let mut first_set = first
        .get_first_of(rule, grammar)
        .into_iter()
        .collect::<Vec<Token>>();
    first_set.sort();
    first_set
        .iter()
        .map(|token| generate_token_kind(&grammar[*token].name))
        .map(|ident| quote! {SyntaxKind::#ident})
        .collect()
}

fn generate_token_kind(token: &str) -> proc_macro2::Ident {
    format_ident!(
        "{}",
        match token {
            "*" => "Star",
            "+" => "Plus",
            "-" => "Minus",
            "(" => "LParen",
            ")" => "RParen",
            "{" => "LCurly",
            "}" => "RCurly",
            "{|" => "LCurlyPipe",
            "|}" => "PipeRCurly",
            "[" => "LBrack",
            "]" => "RBrack",
            "~" => "Tilde",
            "." => "Dot",
            "," => "Comma",
            ";" => "Semicolon",
            "|" => "Pipe",
            "||" => "DoublePipe",
            "/" => "Slash",
            "^" => "Zirkumflex",
            "^^" => "DoubleZirkumflex",
            "?" => "QuestionMark",
            "$" => "Dollar",
            "!" => "ExclamationMark",
            "&&" => "DoubleAnd",
            "=" => "Equals",
            "!=" => "ExclamationMarkEquals",
            "<" => "Less",
            "<=" => "LessEquals",
            "<<" => "DoubleLess",
            "<<(" => "DoubleLessLParen",
            ">" => "More",
            ">=" => "MoreEquals",
            ">>" => "DoubleMore",
            ")>>" => "RParenDoubleMore",
            "true" => "True",
            "false" => "False",
            other => other,
        }
    )
}

fn foo(grammar: &Grammar, rule: &Rule) -> TokenStream {
    match rule {
        Rule::Labeled {
            label: _label,
            rule,
        } => foo(grammar, rule),
        Rule::Node(node) => {
            let ident = format_ident!("{}", grammar[*node].name);
            quote! {
                Rule::Node(SyntaxKind::#ident)
            }
        }

        Rule::Token(token) => {
            let ident = format_ident!("{}", generate_token_kind(&grammar[*token].name));
            quote! {
                Rule::Token(SyntaxKind::#ident)
            }
        }
        Rule::Seq(rules) => {
            let sub_rules: Vec<_> = rules.iter().map(|rule| foo(grammar, rule)).collect();
            quote! {
                Rule::Seq(vec![
                    #(#sub_rules),*
                ])
            }
        }
        Rule::Alt(rules) => {
            let sub_rules: Vec<_> = rules.iter().map(|rule| foo(grammar, rule)).collect();
            quote! {
                Rule::Alt(vec![
                    #(#sub_rules),*
                ])
            }
        }
        Rule::Opt(rule) => {
            let sub_rule = foo(grammar, rule);
            quote! {
                Rule::Opt(Box::new(#sub_rule))
            }
        }
        Rule::Rep(rule) => {
            let sub_rule = foo(grammar, rule);
            quote! {
                Rule::Rep(Box::new(#sub_rule))
            }
        }
    }
}

fn generate_rules(grammar: &Grammar) {
    let arms = grammar.iter().map(|node| {
        let ident = format_ident!("{}", grammar[node].name);
        let rule = foo(grammar, &grammar[node].rule);
        quote! {
            SyntaxKind::#ident => {
                Some(#rule)
            }
        }
    });
    let tokens = quote! {
        use crate::syntax_kind::SyntaxKind;
        #[derive(Debug, Clone)]
        pub (super) enum Rule {
            Node(SyntaxKind),
            Token(SyntaxKind),
            Seq(Vec<Rule>),
            Alt(Vec<Rule>),
            Opt(Box<Rule>),
            Rep(Box<Rule>),
        }
        impl Rule {
            pub(super) fn first(&self) -> Vec<SyntaxKind> {
                match self {
                    Rule::Node(syntax_kind) | Rule::Token(syntax_kind) => vec![*syntax_kind],
                    Rule::Seq(rules) => {
                        let mut first = vec![];
                        for rule in rules {
                            first.extend(rule.first().iter());
                            if !rule.is_nullable() {
                                break;
                            }
                        }
                        return first;
                    }
                    Rule::Alt(rules) => rules.iter().flat_map(|rule| rule.first()).collect(),
                    Rule::Opt(rule) => rule.first(),
                    Rule::Rep(rule) => rule.first(),
                }
            }
            pub(super) fn is_nullable(&self) -> bool {
                match self {
                    Rule::Opt(_rule) | Rule::Rep(_rule) => true,
                    Rule::Node(syntax_kind) => {
                        Rule::from_node_kind(*syntax_kind).map_or(false, |rule| rule.is_nullable())
                    }
                    Rule::Token(_syntax_kind) => false,
                    Rule::Seq(rules) => rules.iter().all(|rule| rule.is_nullable()),
                    Rule::Alt(rules) => rules.iter().any(|rule| rule.is_nullable()),
                }
            }
            pub(super) fn from_node_kind(kind: SyntaxKind) -> Option<Self> {
                match kind {
                    #(#arms)*
                    _ => None
                }
            }
        }

    };

    let syntax_tree = syn::parse2(tokens).unwrap();
    let formatted_code = prettyplease::unparse(&syntax_tree);

    let mut file = File::create("src/rules.rs").unwrap();
    file.write_all(formatted_code.as_bytes()).unwrap();
}

fn generate_types(grammar: &Grammar) {
    let token_kinds = grammar
        .tokens()
        .map(|token| generate_token_kind(grammar[token].name.as_str()))
        .map(|token| {
            let x = format!("{}", token);
            quote! {

                    #[token(#x, ignore(case))]
                    #token
            }
        });
    let parser_trees = grammar.iter().map(|node| {
        let ident = format_ident!("{}", grammar[node].name);
        let comment = format!(
            " {} => {}",
            grammar[node].name,
            format_rule(grammar, &grammar[node].rule)
        );
        quote! {
            #[doc = #comment]
            #ident
        }
    });

    let tokens = quote! {
        use logos::{Logos, Span};

        #[allow(non_camel_case_types)]
        #[derive(Logos, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Clone, Copy, Serialize)]
        #[repr(u16)]
        pub enum SyntaxKind  {
            Eof = 0,
            Error,
            #[regex(r#"[ \t\n\f]+"#)]
            WHITESPACE,
            #(#token_kinds),*,
            #(#parser_trees),*
        }
    };

    let syntax_tree = syn::parse2(tokens).unwrap();
    let formatted_code = prettyplease::unparse(&syntax_tree);

    let mut file = File::create("gen_kinds.rs").unwrap();
    file.write_all(formatted_code.as_bytes()).unwrap();
}

fn format_rule(grammar: &Grammar, rule: &Rule) -> String {
    match rule {
        ungrammar::Rule::Labeled {
            label: _,
            rule: other,
        } => format_rule(grammar, other),
        ungrammar::Rule::Node(node) => grammar[*node].name.clone(),
        ungrammar::Rule::Token(token) => format!("'{}'", grammar[*token].name.clone()),
        ungrammar::Rule::Seq(rules) => rules
            .iter()
            .map(|other| {
                let formatted = format_rule(grammar, other);
                match other {
                    Rule::Alt(_) => format!("({})", formatted),
                    _ => formatted,
                }
            })
            .collect::<Vec<String>>()
            .join(" "),
        ungrammar::Rule::Alt(rules) => rules
            .iter()
            .map(|other| format_rule(grammar, other))
            .collect::<Vec<String>>()
            .join(" | "),
        ungrammar::Rule::Opt(other) => match **other {
            Rule::Seq(_) | Rule::Alt(_) => format!("({})?", format_rule(grammar, other)),
            _ => format!("{}?", format_rule(grammar, other)),
        },

        ungrammar::Rule::Rep(other) => match **other {
            Rule::Seq(_) | Rule::Alt(_) => format!("({})*", format_rule(grammar, other)),
            _ => format!("{}*", format_rule(grammar, other)),
        },
    }
}

fn generate_parser(grammar: &Grammar, first: &FirstSet) {
    let functions = grammar.iter().enumerate().map(|(idx, node)| {
        let name = &grammar[node].name;
        let rule = &grammar[node].rule;
        let comment = format!(" [{}] {} -> {}", idx, name, format_rule(grammar, rule));
        let tree_kind = format_ident!("{}", name);
        let function_name = format_ident!("parse_{}", name);
        let rules = generate_rule(grammar, rule, first, &tree_kind);
        let nullable = is_nullable(rule, grammar);
        let first_set = generate_first_set(first, rule, grammar);
        // NOTE: entry points never escape on an empty first-set match,
        // otherwise unexpected leading tokens would produce no tree at all
        let is_entry_point = matches!(name.as_str(), "QueryUnit" | "UpdateUnit");
        let escape = match nullable && !is_entry_point {
            false => quote! {},
            true => quote! {
                if !p.at_any(&[#(#first_set),*]){
                    return;
                }
            },
        };
        // NOTE: top-level entry points collect all remaining tokens into a
        // single error node, to keep the tree lossless
        let trailing = match name.as_str() {
            "QueryUnit" | "UpdateUnit" => quote! {
                if !p.at(SyntaxKind::Eof) {
                    let error_marker = p.open();
                    while !p.at(SyntaxKind::Eof) {
                        p.advance();
                    }
                    p.close(error_marker, SyntaxKind::Error);
                }
            },
            _ => quote! {},
        };
        quote! {
            #[doc = #comment]
            pub (super) fn #function_name (p: &mut Parser){
                #escape
                let marker = p.open();
                #rules
                #trailing
                p.close(marker, SyntaxKind::#tree_kind);
            }
        }
    });
    let parser = quote! {
        #![allow(non_snake_case)]
        use crate::SyntaxKind;
        use super::Parser;
         #(#functions)*
    };

    let syntax_tree = syn::parse2(parser).unwrap();
    let formatted_code = prettyplease::unparse(&syntax_tree);

    let mut file = File::create("src/parser/grammar.rs").unwrap();
    file.write_all(formatted_code.as_bytes()).unwrap();
}
