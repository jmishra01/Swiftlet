import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { examples } from '../src/playground/examples.js';
import { errorRange, highlightGrammar, ruleNames } from '../src/playground/highlight.js';
import { decode, encode } from '../src/playground/share.js';
import { layout, span, toText, visible } from '../src/playground/tree.js';
import { initSync, parse } from '../src/wasm/swiftlet_playground.js';

initSync({ module: readFileSync(new URL('../src/wasm/swiftlet_playground_bg.wasm', import.meta.url)) });

/** @param {import('../src/playground/types.js').Input} input */
const run = ({ grammar, text, start, algorithm, ambiguity, keepAllTokens = true, maybePlaceholders = false }) =>
	JSON.parse(parse(grammar, text, start, algorithm, ambiguity === 'explicit', keepAllTokens, maybePlaceholders));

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
	const input = { grammar: 'start: "é😀"', text: 'é😀', start: 'start', ambiguity: 'resolve' };
	for (const algorithm of ['earley', 'clr', 'lalr']) {
		for (const keepAllTokens of [true, false]) {
			for (const maybePlaceholders of [true, false]) {
				const all = { ...input, algorithm, keepAllTokens, maybePlaceholders };
				assert.deepEqual(decode(encode(all)), all);
			}
		}
	}
	assert.equal(decode('not a link'), null);
});

test('a link from before keepAllTokens and maybePlaceholders has their defaults', () => {
	const old = { grammar: 'start: "a"', text: 'a', start: 'start', algorithm: 'clr', ambiguity: 'resolve' };
	assert.deepEqual(decode(btoa(JSON.stringify(old))), { ...old, keepAllTokens: true, maybePlaceholders: false });
	assert.equal(encode(old), encode({ ...old, keepAllTokens: true }));
});

test('strings in rules can be left out of the tree', () => {
	const { rows } = run({ ...examples[0], text: '(1 + 2)', keepAllTokens: false });
	assert.equal(toText(rows), 'start\n  add\n    INT "1"\n    INT "2"');
});

test('the tree can show what is missing', () => {
	const grammar = 'start: NAME [":" TYPE] "=" VALUE\nTYPE: "int"\nNAME: /[a-z]+/\nVALUE: /[0-9]+/';
	const input = { ...examples[0], grammar, text: 'x=5', keepAllTokens: false };
	assert.equal(toText(run(input).rows), 'start\n  NAME "x"\n  VALUE "5"');
	const { rows } = run({ ...input, maybePlaceholders: true });
	assert.equal(toText(rows), 'start\n  NAME "x"\n  None\n  VALUE "5"');
	assert.deepEqual(span(rows, 0), { start: 0, end: 3 });
	assert.equal(span(rows, 2), null);
	assert.equal(layout(rows).nodes[2].text, 'None');
});

test('LALR builds the same trees as CLR', () => {
	for (const example of examples.filter(({ id, algorithm }) => algorithm === 'clr' && id !== 'clr-not-lalr')) {
		assert.deepEqual(run({ ...example, algorithm: 'lalr' }), run(example));
	}
});

test('LALR rejects the grammar that only CLR and Earley can parse', () => {
	const example = examples.find(({ id }) => id === 'clr-not-lalr');
	for (const text of ['(x)', '[x]', '(x]', '[x)']) {
		assert.ok(run({ ...example, text }).rows);
		assert.ok(run({ ...example, text, algorithm: 'earley' }).rows);
		assert.match(run({ ...example, text, algorithm: 'lalr' }).error.message, /conflict.*name.*number/);
	}
});

test('an unknown algorithm is an error', () => {
	assert.match(run({ ...examples[0], algorithm: 'nope' }).error.message, /nope/);
});

test('an error marks the character it was reported at', () => {
	const text = '1 + x + 2';
	const { error } = run({ ...examples[0], text });
	const { start, end } = errorRange(text, error.offset);
	assert.equal(text.slice(start, end), 'x');
});

test('the grammar reference lists every common terminal', () => {
	const read = (path) => readFileSync(new URL(`../../${path}`, import.meta.url), 'utf8');
	const table = read('grammar_reference.md').split('. Common Terminals\n')[1].split('\n---')[0];
	const listed = [...table.matchAll(/^\| `([A-Z_]+)` /gm)].map(([, name]) => name);
	const defined = [...read('crates/swiftlet/src/common.rs').matchAll(/terminal_def!\(\s*"([A-Z_]+)"/g)];
	assert.deepEqual(listed.toSorted(), [...new Set(defined.map(([, name]) => name))].toSorted());
});

test('comments with # and marked rules are recognised', () => {
	const grammar = 'start: "#" x # one "two"\n!x: /#/ // three\n!?y: "a"\n';
	const comments = highlightGrammar(grammar).filter((segment) => segment.type === 'comment');
	assert.deepEqual(
		comments.map((segment) => segment.text),
		['# one "two"', '// three']
	);
	assert.deepEqual(ruleNames(grammar), ['start', 'x', 'y']);
});
