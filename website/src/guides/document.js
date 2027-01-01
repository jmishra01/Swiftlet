import { readFileSync } from 'node:fs';
import { Marked } from 'marked';
import { highlightCode } from '../blog/blog.js';

const REPOSITORY = 'https://github.com/jmishra01/Swiftlet/blob/main/';
const SITE = 'https://jmishra01.github.io/Swiftlet/';

/** Files that have a page on this site. */
const PAGES = new Map([
	['grammar_reference.md', 'grammar/'],
	['pyswiftlet/README.md', 'guides/python/'],
	['swiftlet-js/README.md', 'guides/javascript/'],
	['lark_migration.md', 'guides/lark/']
]);

/**
 * Builds a page from a Markdown file of the repository, so the site cannot drift from it.
 * @param {string} file  Its path in the repository.
 * @param {string} root  Where the site is mounted, with a slash at the end.
 * @param {{ depth?: number, skip?: string[] }} [options]  The heading level of the sections, and the titles of
 * sections to leave out.
 */
export function loadDocument(file, root, { depth: top = 2, skip = [] } = {}) {
	let source = readFileSync(`../${file}`, 'utf8')
		// The page has its own title and navigation.
		.replace(/^# .*\n/, '')
		.replace(/^\*\*\[Website\].*(?:\n.+)*\n/m, '')
		.replace(/^-{3,}$/gm, '');
	for (const title of skip) {
		const start = source.indexOf(`\n## ${title}\n`);
		if (start < 0) throw new Error(`${file} has no section "${title}"`);
		const end = source.indexOf('\n## ', start + 1);
		source = source.slice(0, start) + (end < 0 ? '' : source.slice(end));
	}

	/** @param {string} href */
	function resolveLink(href) {
		// GitHub's heading ids keep the section number, and these pages' ids do not.
		if (href.startsWith('#')) return href.replace(/^#\d+-/, '#');
		if (href.startsWith(SITE)) return root + href.slice(SITE.length);
		const path = href.startsWith(REPOSITORY) ? href.slice(REPOSITORY.length) : href;
		if (/^https?:/.test(path)) return path;
		const [name, hash] = path.split('#');
		const page = PAGES.get(name);
		return page ? root + page + (hash ? `#${hash}` : '') : REPOSITORY + path;
	}

	/** @type {{ id: string, title: string }[]} */
	const sections = [];
	const marked = new Marked({
		renderer: {
			heading({ tokens, depth, text }) {
				const id = text.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^\d*-|-$/g, '');
				if (depth === top) sections.push({ id, title: text.replace(/^\d+\.\s*/, '') });
				// The page has its own h1.
				const level = depth - top + 2;
				const label = this.parser.parseInline(tokens).replace(/^\d+\.\s*/, '');
				return `<h${level} id="${id}">${label}</h${level}>\n`;
			},
			link({ href, tokens }) {
				return `<a href="${resolveLink(href)}">${this.parser.parseInline(tokens)}</a>`;
			},
			code({ text, lang = '' }) {
				return `<pre><code>${highlightCode(text, lang)}</code></pre>\n`;
			}
		}
	});
	const html = /** @type {string} */ (marked.parse(source))
		.replaceAll('<table>', '<div class="scroll"><table>')
		.replaceAll('</table>', '</table></div>');
	return { html, sections };
}
