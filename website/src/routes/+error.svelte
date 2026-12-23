<script>
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
</script>

<svelte:head><title>Page not found - Swiftlet</title></svelte:head>

<main class="band">
	<h1>{page.status === 404 ? 'This page does not exist' : 'Something went wrong'}</h1>
	<p><a href={resolve('/')}>Go to the Swiftlet home page</a></p>
</main>
