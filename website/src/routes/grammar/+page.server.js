import { resolve } from '$app/paths';
import { loadDocument } from '../../guides/document.js';

export function load() {
	return loadDocument('grammar_reference.md', resolve('/'), { depth: 1 });
}
