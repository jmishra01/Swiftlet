<script>
	import { resolve } from '$app/paths';
	import Bird from '../components/Bird.svelte';
	import TreeDiagram from '../components/TreeDiagram.svelte';
	import { highlightGrammar } from '../playground/highlight.js';
	import { encode } from '../playground/share.js';

	let { data } = $props();

	const link = $derived(
		encode({ grammar: data.grammar, text: data.text, start: 'start', algorithm: 'earley', ambiguity: 'resolve' })
	);

	const rust = `use swiftlet::preclude::*;

let grammar = Swiftlet::from_str(GRAMMAR)?;
let parser = grammar.parser(ParserConfig::default());

let tree = parser.parse("10 - 2 + 5")?;
tree.pretty_print();`;

	const python = `from swiftlet import Swiftlet

parser = Swiftlet(GRAMMAR)

tree = parser.parse("10 - 2 + 5")
tree.pretty_print()`;
</script>

<svelte:head>
	<title>Swiftlet - text parsing for Rust and Python</title>
	<meta
		name="description"
		content="Swiftlet turns a grammar into a parser that builds syntax trees. For Rust and Python, with an online playground."
	/>
</svelte:head>

<main>
	<div class="hero band">
		<div class="words">
			<h1>Describe a language, get its syntax tree</h1>
			<p>
				Swiftlet is a text-parsing library for Rust and Python, inspired by Lark. Give it an EBNF grammar and it
				parses any matching text.
			</p>
			<a class="button" href={resolve('/playground')}>Open the playground</a>
			<pre class="scroll"><code>cargo add swiftlet
pip install swiftlet</code></pre>
		</div>
		<Bird class="bird" />
		<svg class="cloud" viewBox="0 0 1440 150" preserveAspectRatio="none" aria-hidden="true">
			<path class="far" d="M0 90C180 20 330 40 470 75C640 5 850 0 1010 62C1160 15 1320 20 1440 70V150H0Z" />
			<path class="near" d="M0 128C160 80 300 88 430 116C620 66 780 72 930 112C1100 74 1290 78 1440 118V151H0Z" />
		</svg>
	</div>

	<section class="band">
		<h2>From grammar to tree</h2>
		<div class="steps">
			<div>
				<h3>Your grammar</h3>
				<pre class="scroll">{#each highlightGrammar(data.grammar) as { text, type }, i (i)}<span class={type}>{text}</span>{/each}</pre>
				<h3>Your text</h3>
				<pre class="scroll">{data.text}</pre>
				<a href="{resolve('/playground')}#{link}">Try this one in the playground</a>
			</div>
			<div class="output">
				<h3>The tree</h3>
				<div class="drawing scroll"><TreeDiagram rows={data.rows} /></div>
			</div>
		</div>
	</section>

	<section class="band deep">
		<h2>Three parsers for the same grammar</h2>
		<div class="pair three">
			<div>
				<h3>Earley</h3>
				<p>
					The default. It handles any context-free grammar. When a text can be read in several ways, it picks one or shows you
					all of them.
				</p>
			</div>
			<div>
				<h3>CLR</h3>
				<p>
					Canonical LR. It builds a table from the grammar and is faster and lighter on memory. If the grammar has a conflict,
					it tells you.
				</p>
			</div>
			<div>
				<h3>LALR</h3>
				<p>
					Like CLR with much smaller tables, so the parser is quicker to create. A few grammars that work with CLR have a
					conflict here.
				</p>
			</div>
		</div>
	</section>

	<section class="band">
		<h2>Use it from Rust or Python</h2>
		<div class="pair">
			<div>
				<h3>Rust</h3>
				<pre class="scroll">{rust}</pre>
				<a href="https://docs.rs/swiftlet">API documentation on docs.rs</a>
			</div>
			<div>
				<h3>Python</h3>
				<pre class="scroll">{python}</pre>
				<a href="https://pypi.org/project/swiftlet/">Package on PyPI</a>
			</div>
		</div>
	</section>
</main>

<footer class="band">
	<div>
		<span>Swiftlet is open source under the MIT license.</span>
		<a href={resolve('/grammar')}>Grammar reference</a>
		<a href={resolve('/blog')}>Blog</a>
		<a href="https://github.com/jmishra01/Swiftlet">GitHub</a>
		<a href="https://crates.io/crates/swiftlet">crates.io</a>
	</div>
</footer>

<style>
	.hero {
		position: relative;
		display: grid;
		grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
		align-items: center;
		min-height: min(680px, calc(100vh - 60px));
		padding-block: 24px 130px;
		overflow: hidden;
		background: linear-gradient(var(--sky), var(--sky-low));
	}
	.words {
		position: relative;
		z-index: 1;
		margin-right: 0;
	}
	h1 {
		margin: 0 0 18px;
		font-size: clamp(36px, 5vw, 60px);
		letter-spacing: -0.02em;
	}
	.words p {
		max-width: 32em;
		margin: 0 0 24px;
		font-size: 19px;
	}
	.words pre {
		margin: 24px 0 0;
		line-height: 1.7;
	}
	.hero :global(.bird) {
		width: min(100%, 480px);
		max-height: 540px;
	}
	.cloud {
		position: absolute;
		inset: auto 0 -1px;
		width: 100%;
		max-width: none;
		height: 130px;
	}
	.far {
		fill: color-mix(in srgb, var(--bg) 55%, transparent);
	}
	.near {
		fill: var(--bg);
	}
	h2 {
		margin-block: 0 28px;
		font-size: clamp(28px, 3.6vw, 40px);
	}
	h3 {
		margin: 0 0 10px;
		font-size: 20px;
	}
	section pre {
		margin: 0 0 20px;
		padding: 18px;
		border-radius: 12px;
		background: var(--code-bg);
		font: 15px/1.65 var(--mono);
	}
	.steps {
		display: grid;
		grid-template-columns: minmax(0, 5fr) minmax(0, 7fr);
		gap: 32px;
	}
	.output {
		display: flex;
		flex-direction: column;
	}
	.drawing {
		display: flex;
		flex: 1;
		align-items: center;
		padding: 28px;
		border-radius: 12px;
		background: var(--sky-low);
	}
	.drawing :global(svg) {
		margin: auto;
	}
	.pair {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 32px;
	}
	.three {
		grid-template-columns: repeat(3, minmax(0, 1fr));
	}
	.deep {
		background: var(--deep);
		color: var(--deep-ink);
	}
	.deep h3 {
		font-size: 28px;
	}
	.deep p {
		max-width: 34em;
		margin: 0;
		font-size: 18px;
	}
	.string {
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
	footer {
		padding-block: 28px;
		background: var(--sky);
	}
	footer div {
		display: flex;
		flex-wrap: wrap;
		gap: 10px 24px;
	}
	footer span {
		margin-right: auto;
	}
	@media (max-width: 760px) {
		.steps,
		.pair {
			grid-template-columns: minmax(0, 1fr);
		}
	}
	@media (max-width: 600px) {
		.hero {
			grid-template-columns: minmax(0, 1fr);
			padding-block: 8px 90px;
		}
		.hero :global(.bird) {
			height: 230px;
			order: -1;
		}
		.cloud {
			height: 80px;
		}
	}
</style>
