import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { examples } from '../src/playground/examples.js';
import { errorRange, highlightGrammar, ruleNames } from '../src/playground/highlight.js';
import { decode, encode } from '../src/playground/share.js';
import { addIgnore, addImport, readTerminals, used } from '../src/playground/terminals.js';
import { layout, span, toText, visible } from '../src/playground/tree.js';
import { initSync, parse } from '../src/wasm/swiftlet_wasm.js';

initSync({ module: readFileSync(new URL('../src/wasm/swiftlet_wasm_bg.wasm', import.meta.url)) });

/** @param {import('../src/playground/types.js').Input} input */
const run = ({ grammar, text, start, algorithm, ambiguity }) =>
	JSON.parse(parse(grammar, text, start, algorithm === 'clr', ambiguity === 'explicit'));

for (const example of examples) {
	test(`example "${example.title}" parses`, () => {
		const { rows, error } = run(example);
		assert.equal(error, undefined);
		assert.ok(rows.length > 3);
		assert.ok(ruleNames(example.grammar).includes(example.start));
		for (const row of rows) {
			if (row.kind === 'token') assert.equal(example.text.slice(row.start, row.end), row.text);
		}
	});

	test(`example "${example.title}" is highlighted without losing text`, () => {
		const text = highlightGrammar(example.grammar).map((segment) => segment.text);
		assert.equal(text.join(''), example.grammar);
	});

	test(`nodes of "${example.title}" do not overlap in the drawing`, () => {
		const { nodes, width } = layout(run(example).rows);
		const edges = new Map();
		for (const node of nodes) {
			const left = node.x - node.width / 2;
			assert.ok(left >= (edges.get(node.y) ?? 0) - 0.01, `${node.text} overlaps`);
			edges.set(node.y, left + node.width);
			assert.ok(left + node.width <= width + 0.01);
		}
	});
}

test('the ambiguous example shows both readings', () => {
	const { rows } = run(examples.find((example) => example.id === 'ambiguous'));
	assert.ok(rows.some((row) => row.name === '_ambiguity'));
});

test('folding hides everything below a node', () => {
	const { rows } = run({ ...examples[0], text: '1 + 2' });
	assert.equal(toText(rows), 'start\n  add\n    INT "1"\n    "+"\n    INT "2"');
	assert.deepEqual(visible(rows, new Set([1])), [0, 1]);
	assert.deepEqual(span(rows, 1), { start: 0, end: 5 });
});

test('a shared link restores the input', () => {
	const input = { grammar: 'start: "é😀"', text: 'é😀', start: 'start', algorithm: 'clr', ambiguity: 'resolve' };
	assert.deepEqual(decode(encode(input)), input);
	assert.equal(decode('not a link'), null);
});

test('an error marks the character it was reported at', () => {
	const text = '1 + x + 2';
	const { error } = run({ ...examples[0], text });
	const { start, end } = errorRange(text, error.offset);
	assert.equal(text.slice(start, end), 'x');
});

test('every common terminal in the reference can be imported and ignored', () => {
	const reference = readFileSync(new URL('../../grammar_reference.md', import.meta.url), 'utf8');
	const source = readFileSync(new URL('../../crates/swiftlet/src/common.rs', import.meta.url), 'utf8');
	const defined = [...source.matchAll(/terminal_def!\(\s*"([A-Z_]+)"/g)].map((match) => match[1]);
	const names = readTerminals(reference).map((terminal) => terminal.name);
	assert.deepEqual(names.toSorted(), [...new Set(defined)].toSorted());

	let grammar = 'start: "?"';
	for (const name of names) {
		assert.ok(run({ ...examples[0], grammar: addIgnore('start: "?"', name), text: '?' }).rows, name);
		grammar = addImport(grammar, name);
	}
	assert.ok(run({ ...examples[0], grammar, text: '?' }).rows);
});

test('imports join an existing list and are not repeated', () => {
	const grammar = 'start: INT\n%import (WS, INT)\n%ignore WS\n';
	const next = addIgnore(grammar, 'SH_COMMENT');
	assert.equal(next, 'start: INT\n%import (WS, INT, SH_COMMENT)\n%ignore WS\n%ignore SH_COMMENT\n');
	assert.equal(addIgnore(next, 'SH_COMMENT'), next);
	assert.equal(addImport('start: "a"', 'INT'), 'start: "a"\n%import INT\n');
	assert.ok(used(next).ignored.has('WS'));
});
