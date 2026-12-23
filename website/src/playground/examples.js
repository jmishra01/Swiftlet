/** @import { Input } from './types.js' */

/** @type {(Input & { id: string, title: string })[]} */
export const examples = [
	{
		id: 'arithmetic',
		title: 'Arithmetic',
		start: 'start',
		algorithm: 'earley',
		ambiguity: 'resolve',
		grammar: `// "*" binds tighter than "+", because term sits below expr.
start: expr

?expr: expr "+" term -> add
     | expr "-" term -> sub
     | term

?term: term "*" factor -> mul
     | term "/" factor -> div
     | factor

?factor: INT
       | "(" expr ")"

%import (WS, INT)
%ignore WS
`,
		text: '10 - 2 * (3 + 4)'
	},
	{
		id: 'json',
		title: 'JSON',
		start: 'start',
		algorithm: 'clr',
		ambiguity: 'resolve',
		grammar: `start: value

?value: object | array | STRING | NUMBER
      | "true" | "false" | "null"

object: "{" [pair ("," pair)*] "}"
pair: STRING ":" value
array: "[" [value ("," value)*] "]"

NUMBER: /-?\\d+(\\.\\d+)?/

%import (WS, STRING)
%ignore WS
`,
		text: `{
  "bird": "swiftlet",
  "wings": 2,
  "nests": ["cave", "cliff"]
}`
	},
	{
		id: 'sql',
		title: 'SQL query',
		start: 'start',
		algorithm: 'clr',
		ambiguity: 'resolve',
		grammar: `start: select

select: "SELECT"i columns "FROM"i table where?
columns: NAME ("," NAME)*
table: NAME | "(" select ")"

where: "WHERE"i NAME comparator INT
comparator: "=" -> eq
          | ">=" -> ge
          | "<=" -> le

NAME: /[a-zA-Z_][a-zA-Z0-9_]*/

%import (INT, WS)
%ignore WS
`,
		text: 'SELECT name, speed FROM (select name, speed from birds) WHERE speed >= 120'
	},
	{
		id: 'config',
		title: 'Config file',
		start: 'start',
		algorithm: 'clr',
		ambiguity: 'resolve',
		grammar: `// Names starting with "_" are left out of the tree.
start: line*
?line: assignment _NL
     | _NL

assignment: KEY "=" value
?value: STRING | BARE

KEY: /[A-Z_][A-Z0-9_]*/
BARE: /[^\\s#"]+/
_NL: NEWLINE

%import (WS_INLINE, STRING, SH_COMMENT, NEWLINE)
%ignore WS_INLINE
%ignore SH_COMMENT
`,
		text: `# service settings
HOST=127.0.0.1
PORT=8080
GREETING="hello world"
`
	},
	{
		id: 'ambiguous',
		title: 'Ambiguous grammar',
		start: 'start',
		algorithm: 'earley',
		ambiguity: 'explicit',
		grammar: `// Is it (1 - 2) - 3 or 1 - (2 - 3)? This grammar allows both,
// and "Show all" lists both under _ambiguity.
start: expr
expr: expr "-" expr
    | INT

%import (WS, INT)
%ignore WS
`,
		text: '1 - 2 - 3'
	},
	{
		id: 'clr-not-lalr',
		title: 'CLR but not LALR',
		start: 'start',
		algorithm: 'clr',
		ambiguity: 'resolve',
		grammar: `// Is "x" a name or a number? That depends on both brackets.
// CLR remembers which one opened. LALR merges the two cases,
// so it cannot decide: change the algorithm to see its conflict.
start: "(" name ")"
     | "[" name "]"
     | "(" number "]"
     | "[" number ")"

name: "x"
number: "x"
`,
		text: '(x)'
	}
];
