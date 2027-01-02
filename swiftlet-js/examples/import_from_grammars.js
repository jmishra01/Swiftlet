// Uses the rules of one grammar in two others.
//
// `arithmetic.lark` describes calculations. `settings.lark` and a grammar in a string import them.
// This program reads the files with Node.js. In a browser, use `fetch` or strings instead.

import { readFile } from 'node:fs/promises';
import { Swiftlet } from 'swiftlet-wasm';

const read = (name) => readFile(new URL(name, import.meta.url), 'utf8');

/** Calculates an imported rule. Names after `->` are the same as in `arithmetic.lark`. */
function calculate({ name, children }) {
	switch (name) {
		case 'add': return calculate(children[0]) + calculate(children[1]);
		case 'sub': return calculate(children[0]) - calculate(children[1]);
		case 'mul': return calculate(children[0]) * calculate(children[1]);
		case 'number': return Number(children[0].text);
		default: throw new Error(`arithmetic.lark has no '${name}'`);
	}
}

// The package does not read files itself, so every grammar gets the others by name.
const options = {
	algorithm: 'lalr',
	keepAllTokens: false,
	imports: { arithmetic: await read('arithmetic.lark') },
};

const settings = await Swiftlet.create(await read('settings.lark'), options);
for (const setting of settings.parse('width = 2 * (3 + 4); height = 12 - 1.5;').children) {
	const [name, sum] = setting.children;
	console.log(`${name.text} = ${calculate(sum)}`);
}

const printer = await Swiftlet.create(`
  start: "print" sum
  %import arithmetic (sum)
  %import WS
  %ignore WS
`, options);
console.log(String(calculate(printer.parse('print 1 + 2 * 3').children[0])));
