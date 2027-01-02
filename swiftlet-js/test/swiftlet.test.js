import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Swiftlet, SwiftletError } from 'swiftlet-wasm';

const GRAMMAR = `
start: expr
expr: expr "+" INT -> add
    | INT
%import (WS, INT)
%ignore WS
`;

const token = (name, text, start) => ({
	type: 'token',
	name,
	text,
	start,
	end: start + text.length,
	line: 1,
	column: start + 1
});

for (const algorithm of ['earley', 'clr', 'lalr']) {
	test(`${algorithm} builds a nested tree`, async () => {
		const parser = await Swiftlet.create(GRAMMAR, { algorithm });
		const place = { start: 0, end: 6, line: 1, column: 1 };
		assert.deepEqual(parser.parse('1 + 23'), {
			type: 'tree',
			name: 'start',
			...place,
			children: [
				{
					type: 'tree',
					name: 'add',
					...place,
					children: [
						{ type: 'tree', name: 'expr', ...place, end: 1, children: [token('INT', '1', 0)] },
						token('+', '+', 2),
						token('INT', '23', 4)
					]
				}
			]
		});
	});

	test(`${algorithm} handles deep trees`, async () => {
		const parser = await Swiftlet.create('start: "(" start ")" | "x"', { algorithm });
		// Freeing a tree this deep level by level would overflow the stack.
		const depth = 100_000;
		let node = parser.parse('('.repeat(depth) + 'x' + ')'.repeat(depth));
		let count = 0;
		for (; node.children?.length === 3; node = node.children[1]) count++;
		assert.equal(count, depth);
	});
}

test('one parser handles many texts, also after an error', async () => {
	const parser = await Swiftlet.create(GRAMMAR);
	assert.throws(() => parser.parse('1 +'), SwiftletError);
	for (let i = 0; i < 100; i++) assert.equal(parser.parse(`${i}`).name, 'start');
});

test('syntax errors say where and what', async () => {
	const parser = await Swiftlet.create(GRAMMAR);
	assert.throws(() => parser.parse('1 +\n x'), {
		name: 'SwiftletError',
		kind: 'syntax',
		message: 'Unexpected "x" at line 2, column 2. Expected INT',
		offset: 5,
		line: 2,
		column: 2,
		expected: ['\\d+']
	});
	assert.throws(() => parser.parse('1 +'), /Unexpected end of the text/);
});

test('grammar errors reject', async () => {
	await assert.rejects(Swiftlet.create('start: ('), { name: 'SwiftletError', kind: 'grammar' });
	await assert.rejects(Swiftlet.create(GRAMMAR, { start: 'nope' }), /no rule named "nope"/);
});

test('conflicts are reported by check', async () => {
	const grammar = 'start: "(" name ")" | "[" name "]" | "(" number "]" | "[" number ")"\nname: "x"\nnumber: "x"';
	const clr = await Swiftlet.create(grammar, { algorithm: 'clr' });
	clr.check();
	assert.equal(clr.parse('(x]').children[1].name, 'number');
	const lalr = await Swiftlet.create(grammar, { algorithm: 'lalr' });
	assert.throws(() => lalr.check(), { kind: 'grammar', message: /conflict.*name.*number/ });
	assert.throws(() => lalr.parse('(x]'), { kind: 'grammar', message: /conflict/ });
});

test('explicit ambiguity lists every tree', async () => {
	const parser = await Swiftlet.create('start: e\ne: e "-" e | "1"', { ambiguity: 'explicit' });
	const tree = parser.parse('1-1-1');
	assert.equal(tree.name, '_ambiguity');
	assert.equal(tree.children.length, 2);
});

test('maxMemory stops a parse, and the parser still works', async () => {
	const options = { ambiguity: 'explicit', maxMemory: 2 ** 24 };
	const parser = await Swiftlet.create('start: e\ne: e "-" e | "1"', options);
	const text = Array(20).fill('1').join('-');
	assert.throws(() => parser.parse(text), { kind: 'memory', message: /limit of 16777216 bytes/ });
	assert.equal(parser.parse('1-1-1').children.length, 2);
	for (const maxMemory of [-1, 0.5, '9', null]) {
		await assert.rejects(Swiftlet.create('start: "a"', { maxMemory }), TypeError);
	}
});

test('keepAllTokens: false leaves out strings in rules', async () => {
	const grammar = 'start: INT "+" INT\n%import INT';
	const words = (parser) => parser.parse('1+2').children.map((token) => token.text);
	assert.deepEqual(words(await Swiftlet.create(grammar)), ['1', '+', '2']);
	assert.deepEqual(words(await Swiftlet.create(grammar, { keepAllTokens: false })), ['1', '2']);
	await assert.rejects(Swiftlet.create(grammar, { keepAllTokens: 0 }), TypeError);
});

test('parseAllErrors goes on after an error', async () => {
	const grammar = 'start: item+\nitem: NAME "=" NUMBER ";"\nNAME: /[a-z😀]+/\nNUMBER: /[0-9]+/\n%recover ";"\n%ignore " "';
	const parser = await Swiftlet.create(grammar, { algorithm: 'lalr' });
	// Offsets count UTF-16 code units, and an emoji has two of them.
	const { tree, errors } = parser.parseAllErrors('😀 = 1; b = ; c 3;');
	assert.deepEqual(
		tree.children.map(({ name, start, end }) => [name, start, end]),
		[['item', 0, 7], ['_error', 8, 13], ['_error', 14, 18]]
	);
	assert.ok(errors.every((error) => error instanceof SwiftletError && error.kind === 'syntax'));
	assert.deepEqual(errors.map(({ offset, expected }) => [offset, expected]), [[12, ['[0-9]+']], [16, ['=']]]);

	assert.equal(parser.parseAllErrors('a; '.repeat(200)).errors.length, 100);
	assert.equal(parser.parseAllErrors('a; '.repeat(200), { maxErrors: 3 }).errors.length, 3);
	assert.equal(parser.parseAllErrors('a; '.repeat(200), { maxErrors: 2 ** 40 }).errors.length, 200);
	for (const maxErrors of [0, -1, 0.5, '9', null]) {
		assert.throws(() => parser.parseAllErrors('a', { maxErrors }), TypeError);
	}
	const earley = await Swiftlet.create(grammar);
	assert.throws(() => earley.parseAllErrors('a'), { kind: 'grammar', message: /CLR or LALR/ });
});

test('maybePlaceholders: true puts null where a part is missing', async () => {
	const grammar = 'start: NAME [":" TYPE] "=" VALUE\nTYPE: "int"\nNAME: /[a-z]+/\nVALUE: /[0-9]+/';
	const words = (parser) => parser.parse('x=5').children.map((node) => node && node.text);
	const options = { keepAllTokens: false };
	assert.deepEqual(words(await Swiftlet.create(grammar, options)), ['x', '5']);
	assert.deepEqual(words(await Swiftlet.create(grammar, { ...options, maybePlaceholders: true })), ['x', null, '5']);
	const empty = await Swiftlet.create('?start: ["a"]', { maybePlaceholders: true });
	assert.equal(empty.parse(''), null);
	await assert.rejects(Swiftlet.create(grammar, { maybePlaceholders: 1 }), TypeError);
});

test('imports gives the texts of other grammars', async () => {
	const grammar = 'start: x\n%import other (x)';
	const parser = await Swiftlet.create(grammar, { imports: { other: 'x: "a"' } });
	assert.equal(parser.parse('a').children[0].name, 'x');
	await assert.rejects(Swiftlet.create(grammar), { kind: 'grammar', message: /it was not given/ });
	for (const imports of [1, null, 'x', { other: 1 }]) {
		await assert.rejects(Swiftlet.create(grammar, { imports }), TypeError);
	}
});

test('offsets work with emoji', async () => {
	const text = '😀 é';
	const parser = await Swiftlet.create('start: WORD+\nWORD: /[^ ]+/\n%ignore " "');
	for (const { text: word, start, end } of parser.parse(text).children) {
		assert.equal(text.slice(start, end), word);
	}
});

test('wrong arguments are type errors', async () => {
	await assert.rejects(Swiftlet.create(1), TypeError);
	await assert.rejects(Swiftlet.create(GRAMMAR, { algorithm: 'CLR' }), /earley, clr, lalr/);
	const parser = await Swiftlet.create(GRAMMAR);
	assert.throws(() => parser.parse(undefined), TypeError);
	assert.throws(() => new Swiftlet(), /Swiftlet.create/);
});

test('a freed parser says so, and others keep working', async () => {
	const [first, second] = await Promise.all([Swiftlet.create(GRAMMAR), Swiftlet.create(GRAMMAR)]);
	first.free();
	first.free();
	assert.throws(() => first.parse('1'), { kind: 'freed' });
	assert.equal(second.parse('1').name, 'start');
});
