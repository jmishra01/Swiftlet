import { guides } from '../../guides/guides.js';

export function load() {
	return { guides: guides.map(({ slug, title, description }) => ({ slug, title, description })) };
}
