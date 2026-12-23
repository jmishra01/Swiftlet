<script>
	import Playground from '../../components/Playground.svelte';

	let { data } = $props();
</script>

<svelte:head>
	<title>Playground - Swiftlet</title>
	<meta name="description" content="Write a grammar and a text, and see the syntax tree that Swiftlet builds, in your browser." />
</svelte:head>

<main>
	<div class="intro">
		<h1>Playground</h1>
		<p>Edit the grammar or the text and the tree follows. Everything runs in your browser.</p>
	</div>
	<Playground terminals={data.terminals} />
</main>

<style>
	main {
		display: flex;
		flex: 1;
		flex-direction: column;
		padding: 12px max(2vw, 16px) 20px;
		background: linear-gradient(var(--sky), var(--sky-low));
	}
	.intro {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: 4px 20px;
		padding-bottom: 14px;
	}
	h1 {
		margin: 0;
		font-size: 34px;
	}
	p {
		margin: 0;
	}
	@media (min-width: 761px) {
		main {
			height: calc(100vh - 60px);
			min-height: 640px;
			flex: none;
		}
	}
</style>
