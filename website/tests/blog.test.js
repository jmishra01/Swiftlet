import assert from 'node:assert/strict';
import { test } from 'node:test';
import { listPosts, loadPost } from '../src/blog/blog.js';
import { decode } from '../src/playground/share.js';

const posts = listPosts();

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

test('an unknown post is not found', () => {
	assert.equal(loadPost('nope', '/'), null);
	assert.equal(loadPost('../../../README', '/'), null);
});
