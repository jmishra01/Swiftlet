<script>
	import { resolve } from '$app/paths';
	import { formatDate } from '../../blog/date.js';

	let { data } = $props();
</script>

<svelte:head>
	<title>Blog - Swiftlet</title>
	<meta name="description" content="Tutorials and explanations about grammars, parsing and Swiftlet, for Rust, Python and JavaScript." />
</svelte:head>

<header class="band">
	<h1>Blog</h1>
	<p>Tutorials and explanations about grammars, parsing and Swiftlet.</p>
</header>
<main class="band">
	<ul>
		{#each data.posts as { slug, title, description, date, minutes } (slug)}
			<li>
				<h2><a href={resolve('/blog/[slug]', { slug })}>{title}</a></h2>
				<p>{description}</p>
				<small><time datetime={date}>{formatDate(date)}</time> · {minutes} min read</small>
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
	small {
		display: block;
		margin-top: 8px;
		color: var(--muted);
		font-size: 15px;
	}
</style>
