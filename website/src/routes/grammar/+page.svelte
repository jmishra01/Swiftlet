<script>
	import Document from '../../components/Document.svelte';

	let { data } = $props();
</script>

<Document
	title="Grammar reference"
	description="How to write Swiftlet grammars: rules, terminals, operators, priorities and directives."
	{...data}
/>
