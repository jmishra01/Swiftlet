/** @import { Input } from './types.js' */

/**
 * Packs an input into a URL fragment, which browsers never send to the server.
 * @param {Input} input
 */
export function encode({ grammar, text, start, algorithm, ambiguity, keepAllTokens = true, maybePlaceholders = false }) {
	const bytes = new TextEncoder().encode(
		JSON.stringify({ grammar, text, start, algorithm, ambiguity, keepAllTokens, maybePlaceholders })
	);
	let binary = '';
	for (const byte of bytes) binary += String.fromCharCode(byte);
	return btoa(binary).replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '');
}

/**
 * Reads an input packed by `encode`. Returns null for anything else.
 * @param {string} code
 * @returns {Input | null}
 */
export function decode(code) {
	try {
		const binary = atob(code.replaceAll('-', '+').replaceAll('_', '/'));
		const bytes = Uint8Array.from(binary, (char) => char.charCodeAt(0));
		const { grammar, text, start, algorithm, ambiguity, keepAllTokens, maybePlaceholders } = JSON.parse(
			new TextDecoder().decode(bytes)
		);
		if (![grammar, text, start].every((value) => typeof value === 'string')) return null;
		return {
			grammar,
			text,
			start,
			algorithm: algorithm === 'clr' || algorithm === 'lalr' ? algorithm : 'earley',
			ambiguity: ambiguity === 'explicit' ? 'explicit' : 'resolve',
			// Links from before these options do not have them.
			keepAllTokens: keepAllTokens !== false,
			maybePlaceholders: maybePlaceholders === true
		};
	} catch {
		return null;
	}
}
