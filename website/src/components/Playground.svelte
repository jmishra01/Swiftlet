<script>
	/** @import { Input, Outcome } from '../playground/types.js' */
	import { onMount } from 'svelte';
	import { ParserClient } from '../playground/client.js';
	import { examples } from '../playground/examples.js';
	import { errorRange, highlightGrammar, highlightRange, ruleNames } from '../playground/highlight.js';
	import { decode, encode } from '../playground/share.js';
	import { span, toText } from '../playground/tree.js';
	import Editor from './Editor.svelte';
	import TreeDiagram from './TreeDiagram.svelte';
	import TreeView from './TreeView.svelte';

	const DRAFT = 'swiftlet-playground';
	const DELAY_MS = 200;
	const DIAGRAM_LIMIT = 500;
	const views = /** @type {const} */ (['Tree', 'Diagram', 'Text']);

	/** @type {Input} */
	const input = $state(pick(examples[0]));
	/** @type {Outcome | null} */
	let outcome = $state.raw(null);
	/** @type {(typeof views)[number]} */
	let view = $state('Tree');
	/** @type {number | null} */
	let active = $state(null);
	let mounted = $state(false);
	let notice = $state('');
	/** @type {ParserClient | undefined} */
	let client;

	const rules = $derived(ruleNames(input.grammar));
	const example = $derived(
		examples.find((item) => encode(item) === current)?.id ?? ''
	);
	/** The input that the outcome belongs to, which can be older than what is in the editors. */
	let parsed = $state('');
	const current = $derived(encode(input));
	const mark = $derived.by(() => {
		if (!outcome || parsed !== current) return null;
		if (outcome.error) {
			const { source, offset } = outcome.error;
			return source === 'text' && offset != null ? errorRange(input.text, offset) : null;
		}
		const range = active === null ? null : span(outcome.rows, active);
		return range && { ...range, type: 'node' };
	});

	/** @param {Input} from @returns {Input} */
	function pick({ grammar, text, start, algorithm, ambiguity, keepAllTokens = true, maybePlaceholders = false }) {
		return { grammar, text, start, algorithm, ambiguity, keepAllTokens, maybePlaceholders };
	}

	onMount(() => {
		client = new ParserClient((next, from) => {
			outcome = next;
			parsed = from ? encode(from) : '';
			active = null;
		});
		const load = () => {
			const shared = decode(location.hash.slice(1));
			if (shared) Object.assign(input, shared);
			return shared !== null;
		};
		if (!load()) {
			try {
				const draft = decode(localStorage.getItem(DRAFT) ?? '');
				if (draft) Object.assign(input, draft);
			} catch {
				// Storage can be turned off; the playground works without it.
			}
		}
		addEventListener('hashchange', load);
		mounted = true;
		return () => {
			removeEventListener('hashchange', load);
			client?.close();
		};
	});

	$effect(() => {
		const next = pick(input);
		if (!mounted) return;
		const timer = setTimeout(() => {
			client?.parse(next);
			try {
				localStorage.setItem(DRAFT, encode(next));
			} catch {
				// See above.
			}
		}, DELAY_MS);
		return () => clearTimeout(timer);
	});

	/** @type {HTMLElement | undefined} */
	let result = $state();
	$effect(() => {
		// The root of a diagram is in the middle.
		if (outcome?.rows && view === 'Diagram' && result) {
			result.scrollLeft = (result.scrollWidth - result.clientWidth) / 2;
		}
	});

	/** @param {string} text @param {string} done */
	async function copy(text, done) {
		try {
			await navigator.clipboard.writeText(text);
			notice = done;
		} catch {
			notice = 'The browser did not allow copying';
		}
		setTimeout(() => (notice = ''), 2500);
	}

	function share() {
		const url = new URL(location.href);
		url.hash = encode(input);
		// Not a navigation: the address only has to match what was copied.
		location.replace(url);
		copy(url.href, 'Link copied');
	}
</script>

<div class="bar">
	<label>
		Example
		<select
			id="example"
			value={example}
			onchange={({ currentTarget }) => {
				const chosen = examples.find((item) => item.id === currentTarget.value);
				if (chosen) Object.assign(input, pick(chosen));
			}}
		>
			<option value="" disabled>Your own</option>
			{#each examples as { id, title } (id)}<option value={id}>{title}</option>{/each}
		</select>
	</label>
	<label>
		Algorithm
		<select id="algorithm" bind:value={input.algorithm}>
			<option value="earley">Earley</option>
			<option value="clr">CLR</option>
			<option value="lalr">LALR</option>
		</select>
	</label>
	<label>
		If ambiguous
		<select id="ambiguity" bind:value={input.ambiguity} disabled={input.algorithm !== 'earley'}>
			<option value="resolve">Pick one</option>
			<option value="explicit">Show all</option>
		</select>
	</label>
	<label title="Strings written in a rule, such as &quot;+&quot;. The option is called keep_all_tokens.">
		Strings in rules
		<select id="keep-all-tokens" bind:value={input.keepAllTokens}>
			<option value={true}>Keep</option>
			<option value={false}>Leave out</option>
		</select>
	</label>
	<label title="What a part in square brackets, such as [&quot;:&quot; TYPE], leaves in the tree if the text does not have it. The option is called maybe_placeholders.">
		Missing [parts]
		<select id="maybe-placeholders" bind:value={input.maybePlaceholders}>
			<option value={false}>Leave out</option>
			<option value={true}>Show None</option>
		</select>
	</label>
	<label>
		Start rule
		<input id="start" bind:value={input.start} list="rules" size="10" autocapitalize="off" autocomplete="off" spellcheck="false" />
		<datalist id="rules">{#each rules as rule (rule)}<option value={rule}></option>{/each}</datalist>
	</label>
	<button class="share" onclick={share}>Copy link</button>
	<span class="notice" role="status">{notice}</span>
</div>

<div class="panes">
	<section class="grammar">
		<h2><label for="grammar">Grammar</label></h2>
		<div class="fill"><Editor id="grammar" bind:value={input.grammar} segments={highlightGrammar(input.grammar)} /></div>
	</section>

	<section class="input">
		<h2><label for="text">Text to parse</label></h2>
		<div class="fill"><Editor id="text" bind:value={input.text} segments={highlightRange(input.text, mark)} /></div>
	</section>

	<section class="result">
		<header>
			<h2>Syntax tree{#if outcome && parsed !== current}<span class="working">Working…</span>{/if}</h2>
			<div class="views" role="group" aria-label="Show the tree as">
				{#each views as name (name)}
					<button aria-pressed={view === name} onclick={() => (view = name)}>{name}</button>
				{/each}
			</div>
		</header>
		<div class="fill scroll" bind:this={result}>
			{#if !outcome}
				<p class="message">Loading the parser…</p>
			{:else if outcome.error}
				{const { source, message, line, column, expected } = $derived(outcome.error)}
				{const [summary, ...details] = $derived(message.split('\n'))}
				<div class="message" role="alert">
					<h3>
						{#if source === 'grammar'}Problem in the grammar{:else if source === 'text'}Line {line}, column {column}{:else}No result{/if}
					</h3>
					<p>{summary}{source === 'text' ? '.' : ''}</p>
					{#if details.length}<pre class="scroll">{details.join('\n')}</pre>{/if}
					{#if expected?.length}
						<p>Expected {expected.length > 1 ? 'one of' : ''}:</p>
						<ul>{#each expected as item (item)}<li><code>{item}</code></li>{/each}</ul>
					{/if}
				</div>
			{:else if view === 'Tree'}
				<TreeView rows={outcome.rows} bind:active />
			{:else if view === 'Text'}
				<pre class="plain">{toText(outcome.rows)}</pre>
			{:else if outcome.rows.length > DIAGRAM_LIMIT}
				<p class="message">This tree has {outcome.rows.length} nodes, too many to draw. Use the Tree view.</p>
			{:else}
				<div class="diagram"><TreeDiagram rows={outcome.rows} bind:active /></div>
			{/if}
		</div>
		{#if outcome?.rows}
			{const { rows, ms } = $derived(outcome)}
			<footer>
				<span>{rows.length} nodes, parsed in {ms < 1 ? 'under 1' : Math.round(ms)} ms</span>
				<button onclick={() => copy(toText(rows), 'Tree copied')}>Copy tree</button>
			</footer>
		{/if}
	</section>
</div>

<style>
	.bar {
		display: flex;
		flex-wrap: wrap;
		align-items: end;
		gap: 12px 16px;
		padding-bottom: 16px;
	}
	.bar label {
		display: grid;
		gap: 4px;
		font-size: 14px;
	}
	.share {
		margin-left: auto;
	}
	.notice {
		position: fixed;
		inset: auto 16px 16px auto;
		z-index: 2;
		padding: 10px 16px;
		border-radius: 8px;
		background: var(--ink);
		color: var(--bg);
	}
	.notice:empty {
		display: none;
	}
	.panes {
		display: grid;
		flex: 1;
		grid-template: 'grammar result' minmax(260px, 1.7fr) 'input result' minmax(160px, 1fr) / minmax(0, 1fr) minmax(0, 1fr);
		gap: 14px;
		min-height: 0;
	}
	section {
		display: flex;
		flex-direction: column;
		overflow: hidden;
		border-radius: 12px;
		background: var(--panel);
	}
	.grammar {
		grid-area: grammar;
	}
	.input {
		grid-area: input;
	}
	.result {
		grid-area: result;
	}
	h2 {
		margin: 0;
		padding: 12px 16px;
		font-size: 16px;
		line-height: 24px;
	}
	header,
	footer {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		padding-right: 8px;
		border-bottom: 1px solid var(--line);
	}
	footer {
		padding: 6px 8px 6px 16px;
		border: 0;
		border-top: 1px solid var(--line);
		color: var(--muted);
		font-size: 14px;
	}
	.grammar h2,
	.input h2 {
		border-bottom: 1px solid var(--line);
	}
	/* Only shows when the parser takes noticeably long. */
	.working {
		margin-left: 10px;
		color: var(--muted);
		font-weight: 400;
		animation: appear 0s 0.6s both;
	}
	@keyframes appear {
		from {
			visibility: hidden;
		}
	}
	.views {
		display: flex;
		gap: 2px;
	}
	.views button,
	footer button {
		min-height: 36px;
		padding: 0 12px;
		background: transparent;
		color: var(--ink);
	}
	.views button[aria-pressed='true'] {
		background: var(--node);
		color: var(--node-ink);
	}
	.fill {
		flex: 1;
		min-height: 0;
	}
	.scroll {
		overflow: auto;
	}
	.message {
		padding: 16px;
		margin: 0;
	}
	.message h3 {
		margin: 0 0 6px;
		color: var(--error);
		font-size: 18px;
	}
	.message p {
		margin: 0 0 10px;
		overflow-wrap: anywhere;
	}
	.message ul {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		margin: 0;
		padding: 0;
		list-style: none;
	}
	.plain,
	.message pre {
		margin: 0;
		padding: 14px 16px;
		font: var(--code-size) / 1.6 var(--mono);
	}
	.message pre {
		padding: 0 0 12px;
	}
	.diagram {
		display: flex;
		width: max-content;
		min-width: 100%;
		justify-content: center;
		padding: 24px;
	}
	@media (max-width: 760px) {
		.panes {
			grid-template: 'grammar' 340px 'input' 200px 'result' minmax(380px, auto) / minmax(0, 1fr);
		}
		.result {
			max-height: 80vh;
		}
		.share {
			margin-left: 0;
		}
	}
</style>
