import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { listPosts, loadPost } from '../src/blog/blog.js';
import { decode } from '../src/playground/share.js';

const posts = listPosts();

/** @param {string} html */
const toPlain = (html) =>
	html
		.replace(/<[^>]*>/g, '')
		.replaceAll('&lt;', '<')
		.replaceAll('&gt;', '>')
		.replaceAll('&quot;', '"')
		.replaceAll('&#x27;', "'")
		.replaceAll('&amp;', '&');

test('posts are listed from new to old', () => {
	assert.ok(posts.length > 0);
	const dates = posts.map(({ date }) => date);
	for (const date of dates) assert.match(date, /^\d{4}-\d\d-\d\d$/);
	assert.deepEqual(dates, dates.toSorted().reverse());
});

for (const { slug } of posts) {
	// Loading a post also parses its examples, and throws if one does not do what it says.
	test(`post "${slug}" works below any path`, () => {
		const { html } = loadPost(slug, '/Swiftlet/');
		for (const [, href] of html.matchAll(/ href="([^"]*)"/g)) {
			assert.match(href, /^(https:\/\/|\/Swiftlet\/|#)/);
			const [, input] = href.split('playground#');
			if (input) assert.ok(decode(input)?.grammar);
		}
	});
}

test('Rust, Python and JavaScript code is highlighted without losing text', () => {
	const languages = new Set();
	for (const { slug } of posts) {
		const source = readFileSync(`src/blog/posts/${slug}.md`, 'utf8');
		const { html } = loadPost(slug, '/');
		const blocks = [...html.matchAll(/<pre><code>(.*?)<\/code><\/pre>/gs)].map(([, block]) => block);
		for (const [, language, code] of source.matchAll(/^```(rust|python|js)\n(.*?)\n```$/gms)) {
			const block = blocks.find((block) => toPlain(block) === code);
			assert.ok(block, `${slug} lost some of its ${language} code:\n${code}`);
			assert.match(block, /<span class="hljs-/);
			languages.add(language);
		}
	}
	assert.deepEqual([...languages].sort(), ['js', 'python', 'rust']);
});

test('an unknown post is not found', () => {
	assert.equal(loadPost('nope', '/'), null);
	assert.equal(loadPost('../../../README', '/'), null);
});
