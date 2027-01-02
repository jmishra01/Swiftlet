// Runs the cases in `tests/grammar`, which the Rust crate and the Python package run as well.

import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { Swiftlet } from 'swiftlet-wasm';

const FOLDER = new URL('../../tests/grammar/', import.meta.url);
const files = readdirSync(FOLDER).filter((name) => name.endsWith('.json'));

/** Writes a node like the cases do, and checks the position of every token. */
function toCase(node, text) {
	if (node === null) return null;
	if (node.type === 'tree') return [node.name, ...node.children.map((child) => toCase(child, text))];
	assert.equal(text.slice(node.start, node.end), node.text);
	const lines = text.slice(0, node.start).split('\n');
	assert.deepEqual([node.line, node.column], [lines.length, lines.at(-1).length + 1]);
	return { [node.name]: node.text };
}

/** Lists all trees with their positions, like the cases do. */
function positions(node, text) {
	if (node === null || node.type === 'token') return [];
	const { name, start, end, line, column } = node;
	const found = start === null ? [name, null] : [name, text.slice(start, end), line, column];
	return [found, ...node.children.flatMap((child) => positions(child, text))];
}

/** Returns what an error should have. */
function wanted({ line, column, unexpected, expected, problem, hint }) {
	const place = `at line ${line}, column ${column}`;
	const message = problem
		? `${problem[0].toUpperCase()}${problem.slice(1)} ${place}`
		: `Unexpected ${unexpected} ${place}. Expected ${expected}`;
	return { kind: 'syntax', line, column, message: hint ? `${message}\nHint: ${hint}` : message };
}

function checkText(parser, { text, tree, positions: expectedPositions, error, errors }) {
	if (errors) {
		const found = parser.parseAllErrors(text);
		assert.deepEqual(toCase(found.tree, text), tree, text);
		if (expectedPositions) assert.deepEqual(positions(found.tree, text), expectedPositions, text);
		const places = found.errors.map(({ kind, line, column, message }) => ({ kind, line, column, message }));
		assert.deepEqual(places, errors.map(wanted), text);
		return;
	}
	if (tree) {
		const node = parser.parse(text);
		assert.deepEqual(toCase(node, text), tree, text);
		if (expectedPositions) assert.deepEqual(positions(node, text), expectedPositions, text);
		return;
	}
	assert.throws(() => parser.parse(text), wanted(error));
}

async function run(shared, algorithm) {
	const grammar = [shared.grammar].flat().join('\n');
	const options = { algorithm };
	if ('start' in shared) options.start = shared.start;
	if ('imports' in shared) {
		const texts = Object.entries(shared.imports).map(([name, text]) => [name, [text].flat().join('\n')]);
		options.imports = Object.fromEntries(texts);
	}
	if ('ambiguity' in shared) options.ambiguity = shared.ambiguity;
	if ('keep_all_tokens' in shared) options.keepAllTokens = shared.keep_all_tokens;
	if ('maybe_placeholders' in shared) options.maybePlaceholders = shared.maybe_placeholders;

	if ('grammar_error' in shared) {
		await assert.rejects(Swiftlet.create(grammar, options), (error) => {
			assert.equal(error.kind, 'grammar');
			assert.ok(error.message.includes(shared.grammar_error), error.message);
			return true;
		});
		return;
	}
	const parser = await Swiftlet.create(grammar, options);
	if (shared.conflicts?.includes(algorithm)) {
		assert.throws(() => parser.check(), { kind: 'grammar', message: /conflict/ });
		return;
	}
	parser.check();
	for (const text of shared.texts) checkText(parser, text);
}

test('there are shared cases', () => assert.ok(files.length > 0));

for (const file of files) {
	for (const shared of JSON.parse(readFileSync(new URL(file, FOLDER), 'utf8'))) {
		for (const algorithm of shared.algorithms ?? ['earley', 'clr', 'lalr']) {
			test(`${file}: ${shared.name} (${algorithm})`, () => run(shared, algorithm));
		}
	}
}
