<script>
	import '@fontsource-variable/hanken-grotesk/wght.css';
	import '@fontsource-variable/jetbrains-mono/wght.css';
	import '../app.css';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import favicon from '../assets/favicon.svg';
	import Bird from '../components/Bird.svelte';

	/** @type {{ children: import('svelte').Snippet }} */
	let { children } = $props();

	const links = /** @type {const} */ ([
		['/playground', 'Playground'],
		['/grammar', 'Grammar reference']
	]);
</script>

<svelte:head>
	<link rel="icon" href={favicon} />
</svelte:head>

<div class="page">
	<nav>
		<a class="home" href={resolve('/')}><Bird class="logo" />Swiftlet</a>
		{#each links as [path, title] (path)}
			<a href={resolve(path)} aria-current={page.route.id === path ? 'page' : undefined}>{title}</a>
		{/each}
		<a href="https://github.com/jmishra01/Swiftlet">GitHub</a>
	</nav>
	{@render children()}
</div>

<style>
	.page {
		display: flex;
		flex-direction: column;
		min-height: 100vh;
	}
	nav {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 0 22px;
		padding: 8px max(5vw, 16px);
		background: var(--sky);
	}
	nav a {
		display: inline-flex;
		align-items: center;
		min-height: 44px;
		text-decoration: none;
	}
	nav a:hover,
	nav a[aria-current] {
		text-decoration: underline;
		text-decoration-thickness: 2px;
	}
	.home {
		gap: 8px;
		margin-right: auto;
		font-size: 21px;
		font-weight: 700;
	}
	.home :global(.logo) {
		height: 34px;
	}
	@media (max-width: 600px) {
		.home {
			width: 100%;
		}
	}
</style>
