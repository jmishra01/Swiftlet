import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

test('the example of imports works', () => {
	const file = fileURLToPath(new URL('../examples/import_from_grammars.js', import.meta.url));
	const output = execFileSync(process.execPath, [file], { encoding: 'utf8' });
	assert.equal(output, 'width = 14\nheight = 10.5\n7\n');
});
