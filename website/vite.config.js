import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';

/** Where the site is mounted, such as "/Swiftlet" on GitHub Pages. */
const base = /** @type {'' | `/${string}`} */ (process.env.BASE_PATH ?? '');

export default defineConfig({
	plugins: [
		sveltekit({
			adapter: adapter({ fallback: '404.html' }),
			paths: { base }
		})
	],
	worker: { format: 'es' }
});
