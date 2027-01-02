/** @import { Row } from './types.js' */

/**
 * The part of the text that a node covers, or null if it holds no tokens.
 * @param {Row[]} rows
 * @param {number} index
 */
export function span(rows, index) {
	const row = rows[index];
	if (row.kind === 'token') return { start: row.start, end: row.end };
	let start = Infinity;
	let end = -1;
	for (let i = index + 1; i < rows.length && rows[i].depth > row.depth; i++) {
		const child = rows[i];
		if (child.kind !== 'token') continue;
		start = Math.min(start, child.start);
		end = Math.max(end, child.end);
	}
	return end < 0 ? null : { start, end };
}

/**
 * Indexes of the rows to show when some trees are folded.
 * @param {Row[]} rows
 * @param {Set<number>} folded
 */
export function visible(rows, folded) {
	const indexes = [];
	let hiddenBelow = Infinity;
	for (let i = 0; i < rows.length; i++) {
		if (rows[i].depth > hiddenBelow) continue;
		indexes.push(i);
		hiddenBelow = folded.has(i) ? rows[i].depth : Infinity;
	}
	return indexes;
}

/**
 * @param {Row[]} rows
 * @param {number} index
 */
export function hasChildren(rows, index) {
	return rows[index + 1]?.depth > rows[index].depth;
}

/**
 * The name to show for a node. A literal such as "+" is named after itself, so it needs none.
 * @param {Row} row
 */
export function terminalName(row) {
	if (row.kind === 'missing') return 'None';
	return row.kind === 'token' && row.name === row.text ? '' : row.name;
}

/**
 * The tree as indented text.
 * @param {Row[]} rows
 */
export function toText(rows) {
	return rows
		.map((row) => {
			const name = terminalName(row);
			const text = row.kind === 'token' ? JSON.stringify(row.text) : '';
			return '  '.repeat(row.depth) + [name, text].filter(Boolean).join(' ');
		})
		.join('\n');
}

const CHAR = 8.5;
const PADDING = 22;
const GAP = 14;
const LEVEL = 66;
export const NODE_HEIGHT = 30;

/** @param {Row} row */
function label(row) {
	if (row.kind === 'missing') return 'None';
	const text = row.kind === 'token' ? row.text.replace(/\s+/g, ' ') : row.name;
	return text.length > 24 ? text.slice(0, 23) + '…' : text;
}

/**
 * Places every node of the tree for a drawing, with parents centred above their children.
 * @param {Row[]} rows
 */
export function layout(rows) {
	const nodes = rows.map((row, index) => {
		const text = label(row);
		const width = Math.max(NODE_HEIGHT, text.length * CHAR + PADDING);
		return { index, row, text, width, x: 0, y: row.depth * LEVEL, parent: -1 };
	});

	/** Width of everything below each node, and of the node with everything below it. */
	const below = nodes.map(() => 0);
	const total = nodes.map((node) => node.width);
	/** @type {number[]} */
	const path = [];
	for (const node of nodes) {
		path.length = node.row.depth;
		node.parent = path.at(-1) ?? -1;
		path.push(node.index);
	}
	for (let i = nodes.length - 1; i >= 0; i--) {
		total[i] = Math.max(nodes[i].width, below[i]);
		const { parent } = nodes[i];
		if (parent >= 0) below[parent] += total[i] + (below[parent] ? GAP : 0);
	}

	/** Left edge of the next child of each node. */
	const next = nodes.map(() => 0);
	for (const node of nodes) {
		const { index, parent } = node;
		const left = parent < 0 ? 0 : next[parent];
		if (parent >= 0) next[parent] += total[index] + GAP;
		node.x = left + total[index] / 2;
		next[index] = left + (total[index] - below[index]) / 2;
	}

	return {
		nodes,
		width: total[0] ?? 0,
		height: nodes.reduce((most, node) => Math.max(most, node.y), 0) + NODE_HEIGHT
	};
}
