import { loadDocument } from './document.js';

/** @typedef {{ slug: string, title: string, description: string, file: string, skip?: string[] }} Guide */

/** @type {Guide[]} */
export const guides = [
	{
		slug: 'python',
		title: 'Python guide',
		description: 'Install the package, turn a text into your own values with a Transformer, and handle errors.',
		file: 'pyswiftlet/README.md'
	},
	{
		slug: 'javascript',
		title: 'JavaScript guide',
		description: 'Use Swiftlet in the browser or Node.js: options, errors, bundlers and grammars from users.',
		file: 'swiftlet-js/README.md',
		skip: ['Develop']
	},
	{
		slug: 'lark',
		title: 'Moving from Lark',
		description: 'What to change in your grammar and your Python code, and what Swiftlet does not have.',
		file: 'lark_migration.md'
	}
];

/**
 * @param {string} slug
 * @param {string} root  Where the site is mounted, with a slash at the end.
 */
export function loadGuide(slug, root) {
	const guide = guides.find((guide) => guide.slug === slug);
	if (!guide) return null;
	const { title, description, file, skip } = guide;
	return { title, description, ...loadDocument(file, root, { skip }) };
}
