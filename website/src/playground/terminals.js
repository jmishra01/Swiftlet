/** @typedef {{ name: string, description: string }} Terminal */

/**
 * Reads the table of common terminals from grammar_reference.md.
 * @param {string} reference
 * @returns {Terminal[]}
 */
export function readTerminals(reference) {
	const table = reference.split('**List of Common Terminals**')[1]?.split('\nExample')[0] ?? '';
	return [...table.matchAll(/^\| ([A-Z_]+) *\| (.+?) *\|$/gm)].map(([, name, text]) => ({
		name,
		description: text.replace(/^Match /, '').replaceAll('`', '')
	}));
}

/** @param {string} grammar */
function imported(grammar) {
	const imports = [...grammar.matchAll(/^[ \t]*%import\s*(?:\(([^)]*)\)|(\w+))/gm)];
	return imports.flatMap(([, list, single]) => (list ?? single).split(',').map((name) => name.trim()));
}

/** @param {string} grammar */
function ignored(grammar) {
	return [...grammar.matchAll(/^[ \t]*%ignore[ \t]+(\w+)/gm)].map(([, name]) => name);
}

/**
 * Which common terminals a grammar uses already.
 * @param {string} grammar
 */
export function used(grammar) {
	return { imported: new Set(imported(grammar)), ignored: new Set(ignored(grammar)) };
}

/** @param {string} grammar @param {string} line */
function append(grammar, line) {
	const end = grammar.trimEnd();
	return `${end}${end && '\n'}${line}\n`;
}

/**
 * Imports a terminal, in the grammar's list of imports if it has one.
 * @param {string} grammar
 * @param {string} name
 */
export function addImport(grammar, name) {
	if (used(grammar).imported.has(name)) return grammar;
	const list = /^([ \t]*%import\s*\([^)]*?)\s*\)/m;
	if (list.test(grammar)) return grammar.replace(list, (_, start) => `${start}, ${name})`);
	return append(grammar, `%import ${name}`);
}

/**
 * Ignores a terminal, and imports it if needed.
 * @param {string} grammar
 * @param {string} name
 */
export function addIgnore(grammar, name) {
	const next = addImport(grammar, name);
	return used(next).ignored.has(name) ? next : append(next, `%ignore ${name}`);
}
