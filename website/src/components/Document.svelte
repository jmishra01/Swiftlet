<script>
	/** @type {{ title: string, description: string, html: string, sections: { id: string, title: string }[] }} */
	let { title, description, html, sections } = $props();
</script>

<svelte:head>
	<title>{title} - Swiftlet</title>
	<meta name="description" content={description} />
</svelte:head>

<header class="band"><h1>{title}</h1></header>
<main class="band">
	<div class="columns">
		<nav aria-label="Sections">
			{#each sections as section (section.id)}<a href="#{section.id}">{section.title}</a>{/each}
		</nav>
		<article class="prose">
			<!-- Rendered at build time from a Markdown file in this repository. -->
			{@html html}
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
	article :global(h2) {
		padding-bottom: 10px;
		border-bottom: 1px solid var(--line);
	}
	article :global(img) {
		max-width: 100%;
		height: auto;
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
