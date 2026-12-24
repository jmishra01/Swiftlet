---
title: Add a search filter language to a web app
description: Let people type status >= 500 and not path = "/health" into a search box, and turn it into a JavaScript function in the browser.
date: 2026-12-24
---
Search boxes in log viewers and issue trackers often accept a small language, such as `status >= 500 and not
path = "/health"`. It is quicker than a row of menus, and you can share it as text. With a parser that runs in the
browser, it takes less than 100 lines.

`swiftlet-wasm` is the Rust library compiled to WebAssembly:

```bash
npm install swiftlet-wasm
```

## The language

A filter compares fields with values, and combines comparisons with `and`, `or` and `not`:

```example lalr
start: expr

?expr: expr "or" expr -> or
     | expr "and" expr -> and
     | unary

?unary: "not" unary -> not
      | "(" expr ")" -> group
      | FIELD OPERATOR value -> compare

?value: NUMBER | STRING

%left "or"
%left "and"

FIELD: /[a-z_]+/
OPERATOR: "=" | "!=" | ">=" | "<=" | ">" | "<" | "~"
NUMBER: /-?\d+(\.\d+)?/

%import (STRING, WS)
%ignore WS
---
status >= 500 and not path = "/health"
```

`and` is on a later line than `or`, so it binds tighter, as in most languages. A field called `order` is no problem
either, although it starts with `or`: Swiftlet does not split a longer name to find a keyword.

## From tree to function

Each node becomes a function that takes a record and returns true or false. We walk the tree once. After that, testing a
record needs no parsing:

```js
import { Swiftlet, SwiftletError } from 'swiftlet-wasm';

const parser = await Swiftlet.create(String.raw`
	start: expr

	?expr: expr "or" expr -> or
	     | expr "and" expr -> and
	     | unary

	?unary: "not" unary -> not
	      | "(" expr ")" -> group
	      | FIELD OPERATOR value -> compare

	?value: NUMBER | STRING

	%left "or"
	%left "and"

	FIELD: /[a-z_]+/
	OPERATOR: "=" | "!=" | ">=" | "<=" | ">" | "<" | "~"
	NUMBER: /-?\d+(\.\d+)?/

	%import (STRING, WS)
	%ignore WS
`, { algorithm: 'lalr' });

const operators = {
	'=': (a, b) => a === b,
	'!=': (a, b) => a !== b,
	'>=': (a, b) => a >= b,
	'<=': (a, b) => a <= b,
	'>': (a, b) => a > b,
	'<': (a, b) => a < b,
	'~': (a, b) => String(a).includes(b)
};

function compile({ name, children }) {
	switch (name) {
		case 'start':
			return compile(children[0]);
		case 'group':
			return compile(children[1]);
		case 'not': {
			const inner = compile(children[1]);
			return (record) => !inner(record);
		}
		case 'and':
		case 'or': {
			const [left, right] = [compile(children[0]), compile(children[2])];
			return name === 'and'
				? (record) => left(record) && right(record)
				: (record) => left(record) || right(record);
		}
		case 'compare': {
			const [field, operator, value] = children;
			const test = operators[operator.text];
			const expected = JSON.parse(value.text);
			return (record) => test(record[field.text], expected);
		}
	}
}
```

`JSON.parse` reads both kinds of values, because numbers and strings in this language look as they do in JSON. There is no
`eval`, so a filter can compare fields and nothing else.

```js
const logs = [
	{ status: 200, path: '/', ms: 12 },
	{ status: 503, path: '/health', ms: 3 },
	{ status: 500, path: '/orders', ms: 840 }
];

const matches = compile(parser.parse('status >= 500 and not path = "/health"'));
console.log(logs.filter(matches));
```

```output
[ { status: 500, path: '/orders', ms: 840 } ]
```

## Help people while they type

A filter is wrong most of the time while someone types it. The error says where, so you can mark the place in the search
box:

```js
try {
	parser.parse('status >= and ms > 100');
} catch (error) {
	if (!(error instanceof SwiftletError)) throw error;
	console.log(error.kind, error.column);
	console.log(error.message);
}
```

```output
syntax 11
Unexpected 'a' at line 1, column 11. Expected "(?:[^"\\\n]|\\.)*" or -?\d+(\.\d+)?
```

`error.offset` is an index into the string, which is what `setSelectionRange` needs. The message shows the patterns of
the terminals, so for people who do not read regular expressions, write your own from `error.column`.

## Before you ship it

- **Create the parser once** and keep it. Loading the WebAssembly and the grammar is the slow part.
- **Load it when it is needed**, such as when the search box gets the focus. The WebAssembly file is about 0.6 MB
  compressed.
- **Check field names.** This version compares an unknown field with `undefined`. A list of known fields lets you point
  out a typing error instead.

You can change the language in the [playground](/playground/) first, for example to add `in (1, 2, 3)`, and copy the
grammar when it works. The [grammar reference](/grammar/) explains each part.
