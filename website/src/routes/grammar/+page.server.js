import { readFileSync } from 'node:fs';
import { Marked } from 'marked';

const REPOSITORY = 'https://github.com/jmishra01/Swiftlet/blob/main/';

/** Builds the page from grammar_reference.md, so the site cannot drift from the repository. */
export function load() {
	const source = readFileSync('../grammar_reference.md', 'utf8')
		.replace(/^# .*\n/, '')
		.replace(/^-{3,}$/gm, '');

	/** @type {{ id: string, title: string }[]} */
	const sections = [];
	const marked = new Marked({
		renderer: {
			heading({ tokens, depth, text }) {
				const id = text.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^\d*-|-$/g, '');
				if (depth === 1) sections.push({ id, title: text.replace(/^\d+\.\s*/, '') });
				// The page has its own h1.
				const level = depth === 1 ? 2 : 3;
				const label = this.parser.parseInline(tokens).replace(/^\d+\.\s*/, '');
				return `<h${level} id="${id}">${label}</h${level}>\n`;
			},
			link({ href, tokens }) {
				// GitHub's heading ids keep the section number, and this page's do not.
				const url = href.startsWith('#')
					? href.replace(/^#\d+-/, '#')
					: /^https?:/.test(href) ? href : REPOSITORY + href;
				return `<a href="${url}">${this.parser.parseInline(tokens)}</a>`;
			}
		}
	});
	const html = /** @type {string} */ (marked.parse(source))
		.replaceAll('<table>', '<div class="scroll"><table>')
		.replaceAll('</table>', '</table></div>');
	return { html, sections };
}
