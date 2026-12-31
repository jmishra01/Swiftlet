"""Parses a SQL query with swiftlet and reports what the query does.

``rust/src/lib.rs`` does the same work in the same order. Keep the two in step.
"""

from pathlib import Path

from swiftlet import Swiftlet, Token, Tree

GRAMMAR = (Path(__file__).parent.parent / "sql.grammar").read_text()
# The longest query that the API accepts, in bytes.
MAX_QUERY_BYTES = 64 * 1024

FILTERS = {"comparison", "like", "between", "in", "is_null"}


def build_parser() -> Swiftlet:
    """Build the LALR parser. Do this once; the parser can be shared by all threads."""
    return Swiftlet(GRAMMAR, algorithm="lalr")


def inspect(sql: str, tree: Tree) -> dict:
    """Collect the details of the statement in `tree`, which was parsed from `sql`."""
    statement = tree.get_children()[0]
    kind = statement.get_name()
    report = {
        "statement": "select" if kind == "query" else kind,
        "read_only": kind == "query",
        "tables": [],
        "columns": [],
        "outputs": [],
        "joins": [],
        "filters": [],
        "group_by": [],
        "order_by": [],
        "limit": None,
        "offset": None,
        "ctes": [],
        "functions": [],
        "parameters": [],
        "subqueries": 0,
        "warnings": [],
    }
    warnings = report["warnings"]

    top_query = statement if kind == "query" else _child(statement, "query")
    if top_query is not None:
        _describe_top_query(sql, top_query, report)
    if kind in ("delete", "update") and _child(statement, "where_clause") is None:
        if kind == "delete":
            warnings.append("DELETE without WHERE removes every row")
        else:
            warnings.append("UPDATE without WHERE changes every row")

    queries = 0
    # Dictionaries keep the order in which the names were added.
    columns, functions, parameters = {}, {}, {}
    cte_names, output_aliases = set(), set()
    selects_all = leading_wildcard = False

    # Depth first, left to right. The flag says whether the node is part of WHERE or HAVING.
    stack = [(statement, False)]
    while stack:
        node, in_filter = stack.pop()
        name = node.get_name()
        nodes = node.get_children()
        if name == "column" or name == "insert_column":
            columns[_joined_words(nodes)] = None
            continue
        elif name == "query":
            queries += 1
        elif name == "cte":
            cte = nodes[0].get_word()
            cte_names.add(cte)
            report["ctes"].append(cte)
        elif name == "table" or name == "insert":
            table = _joined_words(_child(node, "table_name").get_children())
            if table not in cte_names:
                alias = _child(node, "alias")
                alias = None if alias is None else _first_word(alias)
                report["tables"].append({"name": table, "alias": alias})
        elif name == "join":
            report["joins"].append(_describe_join(sql, node))
        elif name == "where_clause" or name == "having_clause":
            in_filter = True
        elif name in FILTERS:
            if in_filter:
                report["filters"].append(_describe_filter(sql, nodes))
            if name == "like":
                leading_wildcard |= _text(sql, nodes[-1]).startswith("'%")
        elif name == "select_item":
            alias = _child(node, "alias")
            if alias is not None:
                output_aliases.add(_first_word(alias))
        elif name == "order_item":
            # ORDER BY can name an output, which is not a column of a table.
            value = nodes[0]
            if (
                value.get_name() == "column"
                and len(value.get_children()) == 1
                and _first_word(value) in output_aliases
            ):
                continue
        elif name == "all_columns":
            selects_all = True
        elif name == "function":
            functions[nodes[0].get_word().upper()] = None
        elif name == "parameter":
            parameters[nodes[0].get_word()] = None
        stack.extend([(child, in_filter) for child in reversed(nodes) if isinstance(child, Tree)])

    report["columns"] = list(columns)
    report["functions"] = list(functions)
    report["parameters"] = list(parameters)
    report["subqueries"] = queries - len(report["ctes"]) - (top_query is not None)
    if selects_all:
        warnings.append("SELECT * returns every column")
    if leading_wildcard:
        warnings.append("LIKE with a leading % cannot use an index")
    return report


def _describe_top_query(sql: str, query: Tree, report: dict) -> None:
    """Read the parts that only make sense for the outermost query."""
    select = _child(query, "select")
    for item in _trees(_child(select, "select_list")):
        alias = _child(item, "alias")
        if alias is not None:
            output = _first_word(alias)
        elif item.get_name() == "all_columns":
            output = _text(sql, item)
        else:
            expression = item.get_children()[0]
            if expression.get_name() == "column":
                output = expression.get_children()[-1].get_word()
            else:
                output = _text(sql, expression)
        report["outputs"].append(output)

    group = _child(select, "group_clause")
    if group is not None:
        report["group_by"] = [_text(sql, item) for item in _trees(group)]
    order = _child(query, "order_clause")
    if order is not None:
        for item in _trees(order):
            parts = item.get_children()
            descending = len(parts) > 1 and parts[1].get_word().lower() == "desc"
            report["order_by"].append(
                {"expression": _text(sql, parts[0]), "direction": "desc" if descending else "asc"}
            )
    limit = _child(query, "limit_clause")
    if limit is not None:
        values = [_text(sql, value) for value in _trees(limit)]
        report["limit"] = values[0]
        report["offset"] = values[1] if len(values) > 1 else None


def _describe_join(sql: str, join: Tree) -> dict:
    kind = _child(join, "join_type")
    source = _child(join, "table") or _child(join, "derived_table")
    table = _child(source, "table_name")
    condition = _child(join, "join_condition")
    return {
        "kind": "inner" if kind is None else _first_word(kind).lower(),
        "source": _first_word(_child(source, "alias")) if table is None else _joined_words(table.get_children()),
        "on": None if condition is None else _text(sql, condition.get_children()[1]),
    }


def _describe_filter(sql: str, nodes: list) -> dict:
    """Split `left OPERATOR right`, where the operator can be several words."""
    operator = []
    right = None
    for node in nodes[1:]:
        if not isinstance(node, Token):
            right = sql[node.get_start() : nodes[-1].get_end()]
            break
        operator.append(node.get_word().upper())
    return {"left": _text(sql, nodes[0]), "operator": " ".join(operator), "right": right}


def _trees(node: Tree) -> list[Tree]:
    return [child for child in node.get_children() if isinstance(child, Tree)]


def _child(node: Tree, wanted: str) -> Tree | None:
    for child in node.get_children():
        if isinstance(child, Tree) and child.get_name() == wanted:
            return child
    return None


def _first_word(node: Tree) -> str:
    return node.get_children()[0].get_word()


def _joined_words(tokens: list[Token]) -> str:
    """Join the words of a dotted name, without any spaces that the query has around the dots."""
    return "".join([token.get_word() for token in tokens])


def _text(sql: str, node: Tree) -> str:
    """Return the part of the query that `node` was parsed from."""
    return sql[node.get_start() : node.get_end()]
