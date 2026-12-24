<script>
	import { resolve } from '$app/paths';
	import { formatDate } from '../../../blog/date.js';

	let { data } = $props();
</script>

<svelte:head>
	<title>{data.title} - Swiftlet</title>
	<meta name="description" content={data.description} />
</svelte:head>

<header class="band">
	<div class="column">
		<h1>{data.title}</h1>
		<p><time datetime={data.date}>{formatDate(data.date)}</time> · {data.minutes} min read</p>
	</div>
</header>
<main class="band">
	<div class="column">
		<article class="prose">
			<!-- Rendered at build time from src/blog/posts in this repository. -->
			{@html data.html}
		</article>
		<p class="more"><a href={resolve('/blog')}>All posts</a></p>
	</div>
</main>

<style>
	header {
		padding-block: 28px 36px;
		background: linear-gradient(var(--sky), var(--sky-low));
	}
	.column > * {
		max-width: 760px;
	}
	h1 {
		margin-block: 0 12px;
		font-size: clamp(32px, 5vw, 46px);
	}
	header p {
		margin: 0;
	}
	.more {
		margin-top: 48px;
	}
	article :global(.example) {
		margin-block: 24px;
		padding: 18px;
		border: 1px solid var(--line);
		border-radius: 12px;
	}
	article :global(.example p) {
		margin: 0 0 6px;
		font-weight: 600;
	}
	article :global(.example pre) {
		margin: 0 0 16px;
		font: 15px/1.6 var(--mono);
	}
	article :global(.string) {
		color: var(--code-literal);
	}
	article :global(:is(.directive, .alias)) {
		color: var(--code-directive);
	}
	article :global(.terminal) {
		color: var(--code-terminal);
	}
	article :global(.rule) {
		color: var(--code-rule);
	}
	article :global(.comment) {
		color: var(--muted);
	}
</style>
