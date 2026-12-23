<script>
	let { data } = $props();
</script>

<svelte:head>
	<title>Grammar reference - Swiftlet</title>
	<meta name="description" content="How to write Swiftlet grammars: rules, terminals, operators, priorities and directives." />
</svelte:head>

<header class="band"><h1>Grammar reference</h1></header>
<main class="band">
	<div class="columns">
		<nav aria-label="Sections">
			{#each data.sections as { id, title } (id)}<a href="#{id}">{title}</a>{/each}
		</nav>
		<article>
			<!-- Rendered at build time from grammar_reference.md in this repository. -->
			{@html data.html}
		</article>
	</div>
</main>

<style>
	header {
		padding-block: 28px 36px;
		background: linear-gradient(var(--sky), var(--sky-low));
	}
	h1 {
		margin-block: 0;
		font-size: clamp(34px, 5vw, 48px);
	}
	.columns {
		display: grid;
		grid-template-columns: 230px minmax(0, 1fr);
		gap: 56px;
	}
	nav {
		position: sticky;
		top: 16px;
		align-self: start;
		max-height: calc(100vh - 32px);
		overflow-y: auto;
	}
	nav a {
		display: block;
		padding: 5px 0;
		font-size: 15px;
		text-decoration: none;
	}
	nav a:hover {
		text-decoration: underline;
	}
	article {
		max-width: 760px;
	}
	article :global(h2) {
		margin: 56px 0 12px;
		font-size: 28px;
	}
	article :global(h3) {
		margin: 32px 0 8px;
		font-size: 20px;
	}
	article > :global(:first-child) {
		margin-top: 0;
	}
	article :global(pre) {
		overflow-x: auto;
		padding: 16px;
		border-radius: 10px;
		background: light-dark(#eaf7ff, #0a1650);
		font-size: 16px;
		line-height: 1.6;
	}
	article :global(table) {
		border-collapse: collapse;
	}
	article :global(:is(th, td)) {
		padding: 8px 20px 8px 0;
		border-bottom: 1px solid var(--line);
		text-align: left;
	}
	article :global(td code) {
		white-space: nowrap;
	}
	@media (max-width: 820px) {
		.columns {
			grid-template-columns: minmax(0, 1fr);
			gap: 28px;
		}
		nav {
			position: static;
			max-height: none;
			columns: 2;
		}
		nav a {
			padding: 9px 0;
		}
	}
</style>
