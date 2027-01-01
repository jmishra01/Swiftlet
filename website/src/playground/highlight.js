/** @typedef {{ text: string, type: string }} Segment */

const GRAMMAR_TOKEN = new RegExp(
	[
		/(?<comment>(?:\/\/|#)[^\n]*)/,
		/(?<string>"(?:[^"\\\n]|\\.)*"i?)/,
		/(?<regex>\/(?:[^/\\\n]|\\.)+\/[imsux]*)/,
		/(?<directive>%[a-z]+)/,
		/(?<alias>->\s*\w+)/,
		/(?<terminal>\b_*[A-Z][A-Z0-9_]*\b)/,
		/(?<rule>\b_*[a-z][a-z0-9_]*\b)/
	]
		.map((part) => part.source)
		.join('|'),
	'g'
);

/**
 * Splits a grammar into coloured pieces that add up to the original text.
 * @param {string} grammar
 * @returns {Segment[]}
 */
export function highlightGrammar(grammar) {
	const segments = [];
	let end = 0;
	for (const match of grammar.matchAll(GRAMMAR_TOKEN)) {
		if (match.index > end) segments.push({ text: grammar.slice(end, match.index), type: '' });
		const [type] = Object.entries(match.groups ?? {}).find(([, text]) => text !== undefined) ?? [''];
		segments.push({ text: match[0], type });
		end = match.index + match[0].length;
	}
	segments.push({ text: grammar.slice(end), type: '' });
	return segments;
}

/**
 * Marks one range of a text.
 * @param {string} text
 * @param {{ start: number, end: number, type: string } | null} range
 * @returns {Segment[]}
 */
export function highlightRange(text, range) {
	if (!range) return [{ text, type: '' }];
	return [
		{ text: text.slice(0, range.start), type: '' },
		{ text: text.slice(range.start, range.end), type: range.type },
		{ text: text.slice(range.end), type: '' }
	];
}

/**
 * The range to mark for an error: the character it was reported at.
 * @param {string} text
 * @param {number} offset
 */
export function errorRange(text, offset) {
	const [character = ''] = text.slice(offset);
	return { start: offset, end: offset + character.length, type: 'error' };
}

/**
 * Names of the rules a grammar defines, in order.
 * @param {string} grammar
 */
export function ruleNames(grammar) {
	const names = [...grammar.matchAll(/^[ \t]*[?!]{0,2}([a-z_][a-z0-9_]*)(?:\.-?\d+)?[ \t]*:/gm)];
	return [...new Set(names.map((match) => match[1]))];
}
