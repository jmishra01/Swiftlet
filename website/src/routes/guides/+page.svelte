<script>
	import { resolve } from '$app/paths';

	let { data } = $props();
</script>

<svelte:head>
	<title>Guides - Swiftlet</title>
	<meta name="description" content="How to use Swiftlet from Python and JavaScript, and how to move from Lark." />
</svelte:head>

<header class="band">
	<h1>Guides</h1>
	<p>
		For Rust, see the <a href="https://docs.rs/swiftlet">API documentation</a> and the
		<a href="https://docs.rs/swiftlet-macros"><code>grammar!</code> macro</a>.
	</p>
</header>
<main class="band">
	<ul>
		{#each data.guides as { slug, title, description } (slug)}
			<li>
				<h2><a href={resolve('/guides/[slug]', { slug })}>{title}</a></h2>
				<p>{description}</p>
			</li>
		{/each}
	</ul>
</main>

<style>
	header {
		padding-block: 28px 36px;
		background: linear-gradient(var(--sky), var(--sky-low));
	}
	h1 {
		margin-block: 0 8px;
		font-size: clamp(34px, 5vw, 48px);
	}
	p {
		margin-block: 0;
	}
	ul {
		padding: 0;
		list-style: none;
	}
	li {
		max-width: 760px;
		padding-block: 28px;
		border-bottom: 1px solid var(--line);
	}
	li:first-child {
		padding-top: 0;
	}
	li:last-child {
		border: 0;
	}
	h2 {
		margin: 0 0 8px;
		font-size: 26px;
	}
	h2 a {
		text-decoration: none;
	}
	h2 a:hover {
		text-decoration: underline;
	}
</style>
