import { readFileSync } from 'node:fs';
import { initSync, parse } from '../wasm/swiftlet_playground.js';

const grammar = `start: expr

expr: expr "+" INT -> add
    | expr "-" INT -> sub
    | INT

%import (WS, INT)
%ignore WS`;
const text = '10 - 2 + 5';

/** Runs the real parser while the site is built, so the tree on the page is its true output. */
export function load() {
	initSync({ module: readFileSync('src/wasm/swiftlet_playground_bg.wasm') });
	/** @type {{ rows: import('../playground/types.js').Row[] }} */
	const { rows } = JSON.parse(parse(grammar, text, 'start', 'earley', false, true, false));
	return { grammar, text, rows };
}
