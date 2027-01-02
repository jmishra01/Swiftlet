//! Parses a SQL query with swiftlet and reports what the query does.
//!
//! `python/inspector.py` does the same work in the same order. Keep the two in step.

use serde::Serialize;
use std::collections::HashSet;
use swiftlet::{Algorithm, Ast, Parser, ParserConfig, Swiftlet};

pub const GRAMMAR: &str = include_str!("../../sql.grammar");
/// The longest query that the API accepts, in bytes.
pub const MAX_QUERY_BYTES: usize = 64 * 1024;

#[derive(Debug, Default, Serialize)]
pub struct Report<'a> {
    pub statement: &'a str,
    pub read_only: bool,
    pub tables: Vec<Table<'a>>,
    pub columns: Vec<String>,
    pub outputs: Vec<&'a str>,
    pub joins: Vec<Join<'a>>,
    pub filters: Vec<Filter<'a>>,
    pub group_by: Vec<&'a str>,
    pub order_by: Vec<Order<'a>>,
    pub limit: Option<&'a str>,
    pub offset: Option<&'a str>,
    pub ctes: Vec<&'a str>,
    pub functions: Vec<String>,
    pub parameters: Vec<&'a str>,
    pub subqueries: usize,
    pub warnings: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Table<'a> {
    pub name: String,
    pub alias: Option<&'a str>,
}

#[derive(Debug, Serialize)]
pub struct Join<'a> {
    pub kind: String,
    pub source: String,
    pub on: Option<&'a str>,
}

#[derive(Debug, Serialize)]
pub struct Filter<'a> {
    pub left: &'a str,
    pub operator: String,
    pub right: Option<&'a str>,
}

#[derive(Debug, Serialize)]
pub struct Order<'a> {
    pub expression: &'a str,
    pub direction: &'static str,
}

/// Builds the LALR parser. Do this once; the parser can be shared by all threads.
pub fn build_parser() -> Parser {
    let parser = Swiftlet::from_str(GRAMMAR)
        .expect("sql.grammar is valid")
        .parser(ParserConfig::new().algorithm(Algorithm::LALR));
    parser.check().expect("sql.grammar has no LALR conflicts");
    parser
}

/// Collects the details of the statement in `ast`, which was parsed from `sql`.
pub fn inspect<'a>(sql: &'a str, ast: &'a Ast) -> Report<'a> {
    let statement = &children(ast)[0];
    let kind = name(statement);
    let mut report = Report {
        statement: if kind == "query" { "select" } else { kind },
        read_only: kind == "query",
        ..Report::default()
    };

    let top_query = if kind == "query" {
        Some(statement)
    } else {
        child(statement, "query")
    };
    if let Some(query) = top_query {
        describe_top_query(sql, query, &mut report);
    }
    if child(statement, "where_clause").is_none() {
        match kind {
            "delete" => report
                .warnings
                .push("DELETE without WHERE removes every row"),
            "update" => report
                .warnings
                .push("UPDATE without WHERE changes every row"),
            _ => {}
        }
    }

    let mut queries = 0;
    let mut seen_columns = HashSet::new();
    let mut seen_functions = HashSet::new();
    let mut seen_parameters = HashSet::new();
    let mut cte_names = HashSet::new();
    let mut output_aliases = HashSet::new();
    let mut selects_all = false;
    let mut leading_wildcard = false;

    // Depth first, left to right. The flag says whether the node is part of WHERE or HAVING.
    let mut stack = vec![(statement, false)];
    while let Some((node, mut in_filter)) = stack.pop() {
        let Ast::Tree(node_name, nodes) = node else {
            continue;
        };
        match node_name.as_str() {
            "query" => queries += 1,
            "cte" => {
                let cte = word(&nodes[0]);
                cte_names.insert(cte);
                report.ctes.push(cte);
            }
            "table" | "insert" => {
                let table = child(node, "table_name").expect("a table has a name");
                let table = joined_words(table);
                if !cte_names.contains(table.as_str()) {
                    let alias = child(node, "alias").map(first_word);
                    report.tables.push(Table { name: table, alias });
                }
            }
            "join" => report.joins.push(describe_join(sql, node, nodes)),
            "where_clause" | "having_clause" => in_filter = true,
            "comparison" | "like" | "between" | "in" | "is_null" => {
                if in_filter {
                    report.filters.push(describe_filter(sql, nodes));
                }
                if node_name == "like" {
                    let pattern = text(sql, &nodes[nodes.len() - 1]);
                    leading_wildcard |= pattern.starts_with("'%");
                }
            }
            "select_item" => {
                if let Some(alias) = child(node, "alias") {
                    output_aliases.insert(first_word(alias));
                }
            }
            // ORDER BY can name an output, which is not a column of a table.
            "order_item"
                if name(&nodes[0]) == "column"
                    && children(&nodes[0]).len() == 1
                    && output_aliases.contains(first_word(&nodes[0])) =>
            {
                continue;
            }
            "all_columns" => selects_all = true,
            "column" | "insert_column" => {
                let column = joined_words(node);
                if !seen_columns.contains(&column) {
                    seen_columns.insert(column.clone());
                    report.columns.push(column);
                }
                continue;
            }
            "function" => {
                let function = word(&nodes[0]).to_uppercase();
                if !seen_functions.contains(&function) {
                    seen_functions.insert(function.clone());
                    report.functions.push(function);
                }
            }
            "parameter" => {
                let parameter = word(&nodes[0]);
                if seen_parameters.insert(parameter) {
                    report.parameters.push(parameter);
                }
            }
            _ => {}
        }
        stack.extend(nodes.iter().rev().map(|child| (child, in_filter)));
    }

    report.subqueries = queries - report.ctes.len() - usize::from(top_query.is_some());
    if selects_all {
        report.warnings.push("SELECT * returns every column");
    }
    if leading_wildcard {
        report
            .warnings
            .push("LIKE with a leading % cannot use an index");
    }
    report
}

/// Reads the parts that only make sense for the outermost query.
fn describe_top_query<'a>(sql: &'a str, query: &'a Ast, report: &mut Report<'a>) {
    let select = child(query, "select").expect("a query has a select");
    let list = child(select, "select_list").expect("a select has a list");
    for item in trees(list) {
        let output = match child(item, "alias") {
            Some(alias) => first_word(alias),
            None if name(item) == "all_columns" => text(sql, item),
            None => match &children(item)[0] {
                column if name(column) == "column" => {
                    word(&children(column)[children(column).len() - 1])
                }
                expression => text(sql, expression),
            },
        };
        report.outputs.push(output);
    }
    if let Some(group) = child(select, "group_clause") {
        report
            .group_by
            .extend(trees(group).map(|item| text(sql, item)));
    }
    if let Some(order) = child(query, "order_clause") {
        report.order_by.extend(trees(order).map(|item| {
            let parts = children(item);
            let descending = parts.len() > 1 && word(&parts[1]).eq_ignore_ascii_case("desc");
            Order {
                expression: text(sql, &parts[0]),
                direction: if descending { "desc" } else { "asc" },
            }
        }));
    }
    if let Some(limit) = child(query, "limit_clause") {
        let mut values = trees(limit).map(|value| text(sql, value));
        report.limit = values.next();
        report.offset = values.next();
    }
}

fn describe_join<'a>(sql: &'a str, join: &'a Ast, nodes: &'a [Ast]) -> Join<'a> {
    let kind = child(join, "join_type")
        .map_or("inner".to_string(), |kind| first_word(kind).to_lowercase());
    let source = nodes
        .iter()
        .find(|node| matches!(name(node), "table" | "derived_table"))
        .expect("a join has a source");
    let source = match child(source, "table_name") {
        Some(table) => joined_words(table),
        None => first_word(child(source, "alias").expect("a subquery has an alias")).to_string(),
    };
    let on = child(join, "join_condition").map(|condition| text(sql, &children(condition)[1]));
    Join { kind, source, on }
}

/// Splits `left OPERATOR right`, where the operator can be several words.
fn describe_filter<'a>(sql: &'a str, nodes: &'a [Ast]) -> Filter<'a> {
    let operator_end = nodes[1..]
        .iter()
        .position(|node| node.as_token().is_none())
        .map_or(nodes.len(), |position| position + 1);
    let mut operator = String::new();
    for token in &nodes[1..operator_end] {
        if !operator.is_empty() {
            operator.push(' ');
        }
        operator.push_str(&word(token).to_uppercase());
    }
    let right = (operator_end < nodes.len())
        .then(|| &sql[start(&nodes[operator_end])..end(&nodes[nodes.len() - 1])]);
    Filter {
        left: text(sql, &nodes[0]),
        operator,
        right,
    }
}

fn name(node: &Ast) -> &str {
    node.tree_name().unwrap_or("")
}

fn children(node: &Ast) -> &[Ast] {
    node.children().unwrap_or(&[])
}

fn trees(node: &Ast) -> impl Iterator<Item = &Ast> {
    children(node)
        .iter()
        .filter(|child| child.as_token().is_none())
}

fn child<'a>(node: &'a Ast, wanted: &str) -> Option<&'a Ast> {
    children(node).iter().find(|child| name(child) == wanted)
}

fn word(node: &Ast) -> &str {
    node.as_token().map_or("", |token| token.word())
}

fn first_word(node: &Ast) -> &str {
    word(&children(node)[0])
}

/// Joins the words of a dotted name, without any spaces that the query has around the dots.
fn joined_words(node: &Ast) -> String {
    children(node).iter().map(word).collect()
}

fn start(mut node: &Ast) -> usize {
    loop {
        match node {
            Ast::Token(token) => return token.start(),
            Ast::Missing => unreachable!("only with `maybe_placeholders`"),
            Ast::Tree(_, children) => node = &children[0],
        }
    }
}

fn end(mut node: &Ast) -> usize {
    loop {
        match node {
            Ast::Token(token) => return token.end(),
            Ast::Missing => unreachable!("only with `maybe_placeholders`"),
            Ast::Tree(_, children) => node = &children[children.len() - 1],
        }
    }
}

/// Returns the part of the query that `node` was parsed from.
fn text<'a>(sql: &'a str, node: &Ast) -> &'a str {
    &sql[start(node)..end(node)]
}
