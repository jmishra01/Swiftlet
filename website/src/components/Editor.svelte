<script>
	/** @import { Segment } from '../playground/highlight.js' */

	/**
	 * A textarea that shows coloured text, by laying it over a copy that has the colours.
	 * @type {{ id: string, value: string, segments: Segment[] }}
	 */
	let { id, value = $bindable(), segments } = $props();

	let top = $state(0);
	let left = $state(0);
</script>

<div class="editor">
	<pre aria-hidden="true" style:transform="translate({-left}px, {-top}px)">{#each segments as { text, type }, i (i)}<span
				class={type}>{text}</span
			>{/each}{'\n'}</pre>
	<textarea
		{id}
		bind:value
		spellcheck="false"
		autocomplete="off"
		autocapitalize="off"
		wrap="off"
		onscroll={({ currentTarget }) => {
			top = currentTarget.scrollTop;
			left = currentTarget.scrollLeft;
		}}
	></textarea>
</div>

<style>
	.editor {
		position: relative;
		overflow: hidden;
		height: 100%;
	}
	pre,
	textarea {
		margin: 0;
		padding: 14px 16px;
		border: 0;
		font: var(--code-size) / 1.6 var(--mono);
		letter-spacing: 0;
		tab-size: 4;
		white-space: pre;
	}
	pre {
		position: absolute;
		top: 0;
		left: 0;
		min-width: 100%;
		overflow: visible;
		pointer-events: none;
	}
	textarea {
		position: relative;
		display: block;
		width: 100%;
		height: 100%;
		resize: none;
		background: transparent;
		color: transparent;
		caret-color: var(--ink);
	}
	textarea::selection {
		background: color-mix(in srgb, var(--blue) 30%, transparent);
	}
	textarea:focus-visible {
		outline: 2px solid var(--blue);
		outline-offset: -2px;
	}
	.comment {
		color: var(--muted);
	}
	.string,
	.regex {
		color: var(--code-literal);
	}
	.directive,
	.alias {
		color: var(--code-directive);
	}
	.terminal {
		color: var(--code-terminal);
	}
	.rule {
		color: var(--code-rule);
	}
	.node {
		border-radius: 3px;
		background: var(--mark);
	}
	.error {
		border-radius: 3px;
		background: var(--error-mark);
		box-shadow: 0 2px 0 var(--error);
	}
</style>
