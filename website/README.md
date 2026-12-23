# Swiftlet website

The project site and playground, built with [SvelteKit](https://svelte.dev/docs/kit) and published
to GitHub Pages by [`website.yml`](../.github/workflows/website.yml) on every push to `main`.

The playground runs the Rust parser from this repository, compiled to WebAssembly by
[`crates/swiftlet-playground`](../crates/swiftlet-playground). The grammar reference page is made from
[`grammar_reference.md`](../grammar_reference.md).

## Develop

You need Node.js 22 or later, [`wasm-pack`](https://drager.github.io/wasm-pack/) and the
`wasm32-unknown-unknown` Rust target.

```bash
npm install
npm run wasm    # again after each change to the Rust code
npm run dev
```

`npm test` checks the examples against the parser, and `npm run check` checks types.
