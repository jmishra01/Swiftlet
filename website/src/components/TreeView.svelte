<script>
	/** @import { Row } from '../playground/types.js' */
	import { hasChildren, terminalName, visible } from '../playground/tree.js';

	const PAGE = 1000;

	/** @type {{ rows: Row[], active: number | null }} */
	let { rows, active = $bindable() } = $props();

	/** @type {Set<number>} */
	let folded = $state.raw(new Set());
	let limit = $state(PAGE);
	let focused = $state(0);
	/** @type {HTMLElement | undefined} */
	let list = $state();

	$effect.pre(() => {
		// A new tree starts unfolded.
		rows;
		folded = new Set();
		limit = PAGE;
		focused = 0;
	});

	const indexes = $derived(visible(rows, folded));

	/** @param {number} index */
	function toggle(index) {
		if (!hasChildren(rows, index)) return;
		const next = new Set(folded);
		if (!next.delete(index)) next.add(index);
		folded = next;
	}

	/** @param {number | undefined} index */
	function focus(index) {
		if (index === undefined) return;
		focused = index;
		/** @type {HTMLElement | null | undefined} */
		const row = list?.querySelector(`[data-index="${index}"]`);
		row?.focus();
	}

	/** @param {KeyboardEvent} event */
	function onkeydown(event) {
		const at = indexes.indexOf(focused);
		const open = hasChildren(rows, focused) && !folded.has(focused);
		if (event.key === 'ArrowDown') focus(indexes[at + 1]);
		else if (event.key === 'ArrowUp') focus(indexes[at - 1]);
		else if (event.key === 'Home') focus(indexes[0]);
		else if (event.key === 'End') focus(indexes[Math.min(limit, indexes.length) - 1]);
		else if (event.key === 'ArrowRight') open ? focus(focused + 1) : toggle(focused);
		else if (event.key === 'ArrowLeft') {
			if (open) toggle(focused);
			else focus(rows.findLastIndex((row, i) => i < focused && row.depth < rows[focused].depth));
		} else if (event.key === 'Enter' || event.key === ' ') toggle(focused);
		else return;
		event.preventDefault();
	}
</script>

<div class="tree" role="tree" aria-label="Syntax tree" tabindex="-1" bind:this={list} {onkeydown} onmouseleave={() => (active = null)}>
	{#each indexes.slice(0, limit) as index (index)}
		{const row = $derived(rows[index])}
		{const parent = $derived(hasChildren(rows, index))}
		<!-- svelte-ignore a11y_click_events_have_key_events (the tree handles keys) -->
		<div
			class={['row', active === index && 'active']}
			role="treeitem"
			aria-level={row.depth + 1}
			aria-expanded={parent ? !folded.has(index) : undefined}
			aria-selected={active === index}
			tabindex={focused === index ? 0 : -1}
			data-index={index}
			style:--depth={row.depth}
			onclick={() => {
				focused = index;
				toggle(index);
			}}
			onfocus={() => {
				focused = index;
				active = index;
			}}
			onmouseenter={() => (active = index)}
		>
			<span class={['fold', folded.has(index) && 'folded']}>{parent ? '▾' : ''}</span>
			{#if row.kind === 'tree'}
				<span class="name">{row.name}</span>
			{:else if row.kind === 'missing'}
				<span class="missing">None</span>
			{:else}
				<span class="text">{row.text}</span>
				<span class="terminal">{terminalName(row)}</span>
			{/if}
		</div>
	{/each}
	{#if indexes.length > limit}
		<button class="more" onclick={() => (limit += PAGE)}>
			Show more ({indexes.length - limit} rows left)
		</button>
	{/if}
</div>

<style>
	.tree {
		width: max-content;
		min-width: 100%;
		padding: 10px 0;
		font: var(--code-size) / 1.5 var(--mono);
	}
	.row {
		--indent: calc(var(--depth) * 20px);
		display: flex;
		align-items: center;
		gap: 8px;
		min-height: 30px;
		padding: 0 16px 0 calc(10px + var(--indent));
		background: repeating-linear-gradient(to right, transparent 0 19px, var(--line) 19px 20px) 0 0 / var(--indent) 100% no-repeat;
		white-space: pre;
		cursor: default;
	}
	.row[aria-expanded] {
		cursor: pointer;
	}
	.row.active {
		background-color: var(--mark);
	}
	.row:focus-visible {
		outline: 2px solid var(--blue);
		outline-offset: -2px;
	}
	.fold {
		width: 12px;
		color: var(--muted);
	}
	.folded {
		rotate: -90deg;
	}
	.name {
		font-weight: 650;
		color: var(--code-rule);
	}
	.text {
		padding: 0 7px;
		border-radius: 5px;
		background: var(--token);
		color: var(--token-ink);
	}
	.missing {
		padding: 0 7px;
		border: 1px dashed var(--muted);
		border-radius: 5px;
		color: var(--muted);
	}
	.terminal {
		color: var(--muted);
		font-size: 13px;
	}
	.more {
		margin: 10px 16px;
	}
</style>
