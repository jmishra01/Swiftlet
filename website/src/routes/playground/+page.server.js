import { readFileSync } from 'node:fs';
import { readTerminals } from '../../playground/terminals.js';

/** Takes the common terminals from the grammar reference, so there is one list to maintain. */
export function load() {
	return { terminals: readTerminals(readFileSync('../grammar_reference.md', 'utf8')) };
}
