import { resolve } from '$app/paths';
import { error } from '@sveltejs/kit';
import { loadPost } from '../../../blog/blog.js';

/** @type {import('./$types').PageServerLoad} */
export function load({ params }) {
	return loadPost(params.slug, resolve('/')) ?? error(404);
}
