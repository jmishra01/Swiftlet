import { resolve } from '$app/paths';
import { error } from '@sveltejs/kit';
import { loadGuide } from '../../../guides/guides.js';

/** @type {import('./$types').PageServerLoad} */
export function load({ params }) {
	return loadGuide(params.slug, resolve('/')) ?? error(404);
}
