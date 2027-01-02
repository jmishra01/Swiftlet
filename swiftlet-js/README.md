# swiftlet-wasm

**[Website](https://jmishra01.github.io/Swiftlet/)** |
**[Playground](https://jmishra01.github.io/Swiftlet/playground/)** |
**[GitHub](https://github.com/jmishra01/Swiftlet)** |
**[crates.io](https://crates.io/crates/swiftlet)** |
**[PyPI](https://pypi.org/project/swiftlet/)** |
**[npm](https://www.npmjs.com/package/swiftlet-wasm)** |
**[API docs](https://docs.rs/swiftlet)**

Parse text with an EBNF grammar and get its syntax tree, in the browser or Node.js. This is
[Swiftlet](https://github.com/jmishra01/Swiftlet), a parsing library written in Rust and inspired
by Python's Lark, compiled to WebAssembly.

Try grammars in the [playground](https://jmishra01.github.io/Swiftlet/playground/), and see the
[grammar reference](https://jmishra01.github.io/Swiftlet/grammar/) for the syntax.

```bash
npm install swiftlet-wasm
```

## Performance

![Bar charts of the time to parse about 25 KB in Python. Swiftlet takes 1.61 ms for JSON and 2.22 ms for arithmetic, the shortest times of the parsing libraries shown.](https://raw.githubusercontent.com/jmishra01/Swiftlet/main/images/medium/benchmark-chart.png)

The graph shows version 0.10.0 of the [Python package](https://pypi.org/project/swiftlet/), which uses the same Rust
parser. It was not measured in JavaScript, where the times are different.
[swiftlet-benchmarks](https://github.com/jmishra01/swiftlet-benchmarks) has the code and all results.

## Use

```js
import { Swiftlet } from 'swiftlet-wasm';

const parser = await Swiftlet.create(`
  start: expr
  expr: expr "+" INT -> add
      | expr "-" INT -> sub
      | INT
  %import (WS, INT)
  %ignore WS
`);

function calculate(node) {
  if (node.type === 'token') return Number(node.text);
  const [left, , right] = node.children;
  switch (node.name) {
    case 'add': return calculate(left) + calculate(right);
    case 'sub': return calculate(left) - calculate(right);
    default: return calculate(left);
  }
}

calculate(parser.parse('10 - 2 + 5')); // 13
```

Create a parser once and use it for many texts: loading the grammar is the slow part.

A tree is made of plain objects:

```js
{ type: 'tree', name: 'add', children: [...], start: 0, end: 6, line: 1, column: 1 }
{ type: 'token', name: 'INT', text: '10', start: 0, end: 2, line: 1, column: 1 }
```

`start` and `end` are string indexes, so `input.slice(start, end)` is the text of the token, or everything that the rule
matched. This includes strings that were left out of the tree. All four are `null` if the rule matched nothing.

## Options

```js
await Swiftlet.create(grammar, { start: 'start', algorithm: 'earley', ambiguity: 'resolve' });
```

| Option | Values |
|---|---|
| `start` | The rule to start from. Default: `'start'` |
| `algorithm` | `'earley'` (default) handles any grammar. `'clr'` is faster, but some grammars have conflicts. `'lalr'` is like `'clr'` with smaller tables and slightly more conflicts |
| `ambiguity` | For Earley: `'resolve'` (default) picks one tree, `'explicit'` lists all of them under `_ambiguity` |
| `maxMemory` | About how many bytes one parse may use, such as `256 * 1024 * 1024`. Default: no limit. Set it if you do not trust the text or the grammar |
| `keepAllTokens` | `false` leaves strings written in a rule, such as `"+"`, out of the tree. Named terminals and regexes stay. Default: `true` |
| `maybePlaceholders` | `true` puts a `null` in the tree for each symbol of a `[...]` that the text does not have, so the other children keep their place. Default: `false` |
| `imports` | The names and texts of other grammars, such as `{ numbers: '...' }` for `%import numbers (INT, expr)` |

With `maybePlaceholders`, you can unpack the children without checking how many there are:

```js
const parser = await Swiftlet.create(
  `start: NAME [":" TYPE] "=" VALUE
   TYPE: "int" | "str"
   NAME: /[a-z]+/
   VALUE: /[0-9]+/
   %import WS
   %ignore WS`,
  { keepAllTokens: false, maybePlaceholders: true }
);
const [name, type, value] = parser.parse('x = 5').children;
type; // null, and for 'x: int = 4' the token `int`
```

The [grammar reference](https://github.com/jmishra01/Swiftlet/blob/main/grammar_reference.md#parts-that-are-missing) explains how
many `null` a part leaves.

[An example](https://github.com/jmishra01/Swiftlet/blob/main/swiftlet-js/examples/import_from_grammars.js) shows how two grammars share rules with `imports`.

`parser.check()` throws if the grammar has a conflict that `'clr'` or `'lalr'` cannot settle.
`parser.free()` releases memory early; otherwise that happens on garbage collection.

## Errors

```js
import { SwiftletError } from 'swiftlet-wasm';

try {
  parser.parse('10 - x');
} catch (error) {
  if (error instanceof SwiftletError && error.kind === 'syntax') {
    console.log(error.message); // Unexpected "x" at line 1, column 6. Expected INT
    console.log(error.offset, error.line, error.column, error.expected);
  }
}
```

`error.kind` is `'syntax'` for a text that does not match, and `'grammar'` for a problem in the
grammar. It is `'memory'` for a parse that needs more than `maxMemory`. After the rare `'crash'`, reload the page or worker before parsing again.

To get all errors of a text and not only the first, list the tokens that end a part in the grammar, and use `parseAllErrors` with
`'clr'` or `'lalr'`:

```js
const parser = await Swiftlet.create(
  String.raw`
   start: set+
   set: NAME "=" NUMBER ";"
   NAME: /[a-z]+/
   NUMBER: /[0-9]+/
   %recover ";"
   %import WS
   %ignore WS`,
  { algorithm: 'lalr' }
);
const { tree, errors } = parser.parseAllErrors('a = 1; b = ; c = 3; d 4;');
errors.map((error) => error.column); // [12, 23]
tree.children.map((node) => node.name); // ['set', '_error', 'set', '_error']
```

There are at most 100 errors, or `{ maxErrors }` as the second argument. What is wrong is in the nodes `_error`. The
[grammar reference](https://github.com/jmishra01/Swiftlet/blob/main/grammar_reference.md#finding-all-errors) explains both.

## Bundlers

The WebAssembly file (about 1.6 MB, or 0.6 MB compressed) loads on the first `Swiftlet.create`.

**Vite 8** and **webpack 5** need no setup. **Vite 7** needs this in `vite.config.js`, because its dev
server otherwise moves the JavaScript away from the WebAssembly file:

```js
export default { optimizeDeps: { exclude: ['swiftlet-wasm'] } };
```

**Anything else**, or a file on your own server: copy `swiftlet-wasm/swiftlet.wasm` and say where it
is before creating a parser.

```js
import { init } from 'swiftlet-wasm';

await init('/assets/swiftlet.wasm');
```

## Grammars from users

Parsing runs on the calling thread, and some grammars are very slow on some texts. If people can
enter their own grammars, parse in a
[web worker](https://developer.mozilla.org/en-US/docs/Web/API/Web_Workers_API) and terminate it when
it takes too long.

## Develop

You need Rust with the `wasm32-unknown-unknown` target,
[`wasm-pack`](https://drager.github.io/wasm-pack/) and Node.js 22 or later.

```bash
npm run build
npm test
```
