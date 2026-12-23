<script>
	/** @import { Terminal } from '../playground/terminals.js' */
	import { addIgnore, addImport, used } from '../playground/terminals.js';

	/** @type {{ id: string, terminals: Terminal[], grammar: string }} */
	let { id, terminals, grammar = $bindable() } = $props();

	const present = $derived(used(grammar));
</script>

<ul {id}>
	{#each terminals as { name, description } (name)}
		<li>
			<code>{name}</code>
			<span>{description}</span>
			<button
				disabled={present.imported.has(name)}
				aria-label="Import {name}"
				onclick={() => (grammar = addImport(grammar, name))}
			>
				{present.imported.has(name) ? 'Imported' : 'Import'}
			</button>
			<button
				disabled={present.ignored.has(name)}
				aria-label="Ignore {name}"
				onclick={() => (grammar = addIgnore(grammar, name))}
			>
				{present.ignored.has(name) ? 'Ignored' : 'Ignore'}
			</button>
		</li>
	{/each}
</ul>

<style>
	ul {
		flex: 0 1 auto;
		max-height: 55%;
		margin: 0;
		padding: 4px 8px 4px 16px;
		overflow-y: auto;
		border-bottom: 1px solid var(--line);
		list-style: none;
	}
	li {
		display: grid;
		grid-template-columns: 8.5em minmax(0, 1fr) 6em 5.5em;
		align-items: center;
		gap: 0 8px;
		font-size: 15px;
	}
	code {
		color: var(--code-terminal);
	}
	span {
		color: var(--muted);
	}
	button {
		justify-content: center;
		min-height: 36px;
		padding: 0 8px;
		background: transparent;
		color: var(--blue);
		font-size: 15px;
	}
	button:disabled {
		color: var(--muted);
		font-weight: 400;
		cursor: default;
	}
	@media (max-width: 760px) {
		li {
			grid-template-columns: minmax(0, 1fr) 6em 5.5em;
			padding: 6px 0;
		}
		span {
			grid-row: 2;
			grid-column: 1 / -1;
		}
		button {
			min-height: 44px;
		}
	}
</style>
