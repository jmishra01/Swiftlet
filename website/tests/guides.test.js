import assert from 'node:assert/strict';
import { test } from 'node:test';
import { loadDocument } from '../src/guides/document.js';
import { guides, loadGuide } from '../src/guides/guides.js';

const ROOT = '/Swiftlet/';
const pages = new Map([
	['grammar/', loadDocument('grammar_reference.md', ROOT, { depth: 1 })],
	...guides.map(({ slug }) => /** @type {const} */ ([`guides/${slug}/`, loadGuide(slug, ROOT)]))
]);

for (const [path, page] of pages) {
	test(`${path} has sections, and its links work`, () => {
		assert.ok(page && page.sections.length > 3);
		assert.doesNotMatch(page.html, /\[Website\]/);
		for (const [, href] of page.html.matchAll(/ href="([^"]*)"/g)) {
			if (/^https?:/.test(href)) continue;
			const [target, id] = href.split('#');
			assert.ok(target === '' || target.startsWith(ROOT), href);
			const other = target === '' ? page : pages.get(target.slice(ROOT.length));
			if (id) assert.ok(other?.html.includes(` id="${id}"`), `${href} leads nowhere`);
		}
	});
}

test('files with a page on the site are linked there', () => {
	assert.match(pages.get('guides/python/')?.html ?? '', /href="\/Swiftlet\/guides\/lark\/"/);
	assert.match(pages.get('guides/lark/')?.html ?? '', /href="\/Swiftlet\/grammar\/"/);
});

test('notes for contributors are left out', () => {
	assert.doesNotMatch(pages.get('guides/javascript/')?.html ?? '', /id="develop"/);
});

test('an unknown guide is not found', () => {
	assert.equal(loadGuide('nope', ROOT), null);
});
