# Swiftlet website

The project site and playground, built with [SvelteKit](https://svelte.dev/docs/kit) and published
to GitHub Pages by [`website.yml`](../.github/workflows/website.yml) on every push to `main`.

The playground runs the Rust parser from this repository, compiled to WebAssembly by
[`crates/swiftlet-playground`](../crates/swiftlet-playground). The grammar reference page is made from
[`grammar_reference.md`](../grammar_reference.md), and the
guides from the Python and JavaScript READMEs and [`lark_migration.md`](../lark_migration.md). Edit those files to change
the pages. [`guides.js`](src/guides/guides.js) lists the guides.

## Write a blog post

Add a Markdown file to [`src/blog/posts`](src/blog/posts). Its name becomes the address, and it starts with a title, a
description and a date:

```
---
title: Earley, CLR or LALR?
description: One sentence for the list of posts and for search engines.
date: 2026-12-24
---
```

Links to other pages of the site start with `/`, such as `/grammar/#precedence`. `grammar`, `rust`, `python` and `js` code blocks are coloured.
An `example` block has a grammar, a `---` line and a text. The site parses it while it is built, shows the tree and
links to the playground. It uses Earley, or the options after its name: `clr` or `lalr`, `explicit` to list all trees,
and `error` if parsing is meant to fail. If an example does not do what it says, the build fails.

## Develop

You need Node.js 22 or later, [`wasm-pack`](https://drager.github.io/wasm-pack/) and the
`wasm32-unknown-unknown` Rust target.

```bash
npm install
npm run wasm    # again after each change to the Rust code
npm run dev
```

`npm test` checks the examples and blog posts against the parser, and `npm run check` checks types.
