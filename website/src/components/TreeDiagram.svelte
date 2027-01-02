<script>
	/** @import { Row } from '../playground/types.js' */
	import { layout, NODE_HEIGHT } from '../playground/tree.js';

	/** @type {{ rows: Row[], active?: number | null }} */
	let { rows, active = $bindable(null) } = $props();

	const drawing = $derived(layout(rows));

	/** @param {(typeof drawing.nodes)[number]} node */
	function link(node) {
		const parent = drawing.nodes[node.parent];
		const top = parent.y + NODE_HEIGHT;
		const middle = (top + node.y) / 2;
		return `M${parent.x} ${top}C${parent.x} ${middle} ${node.x} ${middle} ${node.x} ${node.y}`;
	}
</script>

<svg
	width={drawing.width + 4}
	height={drawing.height + 4}
	viewBox="-2 -2 {drawing.width + 4} {drawing.height + 4}"
	role="img"
	aria-label="Diagram of the syntax tree"
>
	{#each drawing.nodes as node (node.index)}
		{#if node.parent >= 0}<path d={link(node)} />{/if}
	{/each}
	{#each drawing.nodes as node (node.index)}
		<g
			class={[node.row.kind, active === node.index && 'active']}
			role="presentation"
			onmouseenter={() => (active = node.index)}
			onmouseleave={() => (active = null)}
		>
			<title>{node.row.kind === 'missing' ? 'Missing in the text' : node.row.name}{node.row.kind === 'token' ? `: ${node.row.text}` : ''}</title>
			<rect x={node.x - node.width / 2} y={node.y} width={node.width} height={NODE_HEIGHT} rx={node.row.kind === 'tree' ? 15 : 6} />
			<text x={node.x} y={node.y + NODE_HEIGHT / 2}>{node.text}</text>
		</g>
	{/each}
</svg>

<style>
	svg {
		display: block;
		flex: none;
	}
	path {
		fill: none;
		stroke: var(--branch);
		stroke-width: 2;
	}
	text {
		font: 500 14px var(--mono);
		text-anchor: middle;
		dominant-baseline: central;
		white-space: pre;
	}
	.tree rect {
		fill: var(--node);
	}
	.tree text {
		fill: var(--node-ink);
	}
	.token rect {
		fill: var(--token);
	}
	.token text {
		fill: var(--token-ink);
	}
	.missing rect {
		fill: none;
		stroke: var(--muted);
		stroke-dasharray: 4 3;
	}
	.missing text {
		fill: var(--muted);
	}
	.active rect {
		stroke: var(--coral);
		stroke-width: 2.5;
	}
</style>
