import { readdirSync, readFileSync } from 'node:fs';
import hljs from 'highlight.js/lib/core';
import javascript from 'highlight.js/lib/languages/javascript';
import python from 'highlight.js/lib/languages/python';
import rust from 'highlight.js/lib/languages/rust';
import { Marked } from 'marked';
import { highlightGrammar } from '../playground/highlight.js';
import { encode } from '../playground/share.js';
import { toText } from '../playground/tree.js';
import { initSync, parse } from '../wasm/swiftlet_playground.js';

/** @import { Input, Row, Failure } from '../playground/types.js' */
/** @typedef {{ slug: string, title: string, description: string, date: string, minutes: number }} Summary */

const POSTS = 'src/blog/posts/';

hljs.registerLanguage('rust', rust);
hljs.registerLanguage('python', python);
// Also registers its aliases, such as `js`.
hljs.registerLanguage('javascript', javascript);

/** @param {string} text */
const escape = (text) => text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

/** @param {string} grammar */
const highlight = (grammar) =>
	highlightGrammar(grammar)
		.map(({ text, type }) => (type ? `<span class="${type}">${escape(text)}</span>` : escape(text)))
		.join('');

/**
 * Colours a code block, or only escapes it if its language is not known.
 * @param {string} code
 * @param {string} language
 */
export function highlightCode(code, language) {
	if (language === 'grammar') return highlight(code);
	return hljs.getLanguage(language) ? hljs.highlight(code, { language }).value : escape(code);
}

/**
 * Reads a post: `name: value` lines between two `---` lines, then Markdown.
 * @param {string} slug
 */
function read(slug) {
	const source = readFileSync(`${POSTS}${slug}.md`, 'utf8');
	const [, head, body] = /^---\n(.*?)\n---\n(.*)$/s.exec(source) ?? [];
	if (!head) throw new Error(`${slug}.md does not start with its title, description and date`);
	const fields = Object.fromEntries(head.split('\n').map((line) => line.split(/:\s+(.*)/s, 2)));
	for (const name of ['title', 'description', 'date']) {
		if (!fields[name]) throw new Error(`${slug}.md has no ${name}`);
	}
	/** @type {Summary} */
	const summary = {
		slug,
		title: fields.title,
		description: fields.description,
		date: fields.date,
		minutes: Math.max(1, Math.round(body.split(/\s+/).length / 200))
	};
	return { summary, body };
}

const slugs = () =>
	readdirSync(POSTS)
		.filter((file) => file.endsWith('.md'))
		.map((file) => file.slice(0, -3));

/** All posts, the newest first. */
export function listPosts() {
	return slugs()
		.map((slug) => read(slug).summary)
		.sort((a, b) => b.date.localeCompare(a.date) || a.slug.localeCompare(b.slug));
}

/**
 * Shows an `example` block: a grammar, a `---` line and a text. The parser runs here, while the site is
 * built, so the output is always what Swiftlet really returns. The words after `example` are options:
 * an algorithm, `explicit` to list all trees, and `error` if parsing is meant to fail.
 * @param {string} code
 * @param {string[]} options
 * @param {string} root
 */
function example(code, options, root) {
	const [grammar, text] = code.split('\n---\n');
	if (text === undefined) throw new Error(`An example has no "---" line:\n${code}`);
	/** @type {Input} */
	const input = {
		grammar,
		text,
		start: 'start',
		algorithm: options.includes('lalr') ? 'lalr' : options.includes('clr') ? 'clr' : 'earley',
		ambiguity: options.includes('explicit') ? 'explicit' : 'resolve'
	};
	initSync({ module: readFileSync('src/wasm/swiftlet_playground_bg.wasm') });
	/** @type {{ rows?: Row[], error?: Failure }} */
	const { rows, error } = JSON.parse(
		parse(grammar, text, input.start, input.algorithm, input.ambiguity === 'explicit', true, false)
	);
	if (options.includes('error') !== Boolean(error)) {
		throw new Error(`An example ${error ? `failed: ${error.message}` : 'was meant to fail'}\n${code}`);
	}
	const where = error?.line ? ` (line ${error.line}, column ${error.column})` : '';
	const output = rows ? toText(rows) : `${error?.message}${where}`;
	// No slash before the "#": the build would look for an element with that id on the page.
	return `<div class="example">
<p>Grammar</p><pre>${highlight(grammar)}</pre>
<p>Text</p><pre>${escape(text)}</pre>
<p>${rows ? 'Tree' : 'Error'}</p><pre>${escape(output)}</pre>
<a href="${root}playground#${encode(input)}">Open in the playground</a>
</div>\n`;
}

/**
 * @param {string} slug
 * @param {string} root  Where the site is mounted, with a slash at the end.
 * @returns {(Summary & { html: string }) | null}
 */
export function loadPost(slug, root) {
	if (!slugs().includes(slug)) return null;
	const { summary, body } = read(slug);
	const marked = new Marked({
		renderer: {
			heading({ tokens, depth, text }) {
				const id = text.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
				return `<h${depth} id="${id}">${this.parser.parseInline(tokens)}</h${depth}>\n`;
			},
			link({ href, tokens }) {
				const url = href.startsWith('/') ? root + href.slice(1) : href;
				return `<a href="${url}">${this.parser.parseInline(tokens)}</a>`;
			},
			code({ text, lang = '' }) {
				const [name, ...options] = lang.split(' ');
				if (name === 'example') return example(text, options, root);
				return `<pre><code>${highlightCode(text, name)}</code></pre>\n`;
			}
		}
	});
	const html = /** @type {string} */ (marked.parse(body))
		.replaceAll('<table>', '<div class="scroll"><table>')
		.replaceAll('</table>', '</table></div>');
	return { ...summary, html };
}
