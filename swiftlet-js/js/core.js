import initWasm, { initSync, last_panic, Parser } from '../wasm/swiftlet.js';

const ALGORITHMS = ['earley', 'clr', 'lalr'];
const AMBIGUITIES = ['resolve', 'explicit'];

export class SwiftletError extends Error {
	/** @param {{ kind: string, message: string, offset?: number, line?: number, column?: number, expected?: string[] }} failure */
	constructor({ kind, message, offset, line, column, expected }) {
		super(message);
		this.name = 'SwiftletError';
		this.kind = kind;
		this.offset = offset;
		this.line = line;
		this.column = column;
		this.expected = expected;
	}
}

/** Set once the WebAssembly module has crashed, after which its memory cannot be trusted. */
let crash = '';

/**
 * Calls into WebAssembly, and turns what it throws into a SwiftletError.
 * @template T
 * @param {() => T} call
 * @returns {T}
 */
function guard(call) {
	if (crash) {
		throw new SwiftletError({
			kind: 'crash',
			message: `Swiftlet cannot be used after a crash. Reload the page or worker. (${crash})`
		});
	}
	try {
		return call();
	} catch (error) {
		// Rust throws its failures as JSON. Anything else is a panic or a full stack.
		if (typeof error === 'string') throw new SwiftletError(JSON.parse(error));
		crash = String(error);
		try {
			crash = last_panic() || crash;
		} catch {
			// Keep the original error.
		}
		throw new SwiftletError({ kind: 'crash', message: `Swiftlet crashed: ${crash}` });
	}
}

/**
 * Builds the nested tree from the flat list of nodes.
 * @param {(string | number)[][]} nodes
 * @param {string} text
 */
function build(nodes, text) {
	const root = { children: [] };
	/** The children of the last tree at each depth, starting with the root's parent. */
	const open = [root.children];
	for (const [depth, name, start = null, end = null, line = null, column = null, count] of nodes) {
		// Only trees have a number of children, or no position.
		if (name === undefined) {
			// A part that the text left out.
			open[depth].push(null);
		} else if (count !== undefined || start === null) {
			const children = [];
			open[depth].push({ type: 'tree', name, children, start, end, line, column });
			open[depth + 1] = children;
		} else {
			open[depth].push({ type: 'token', name, text: text.slice(start, end), start, end, line, column });
		}
	}
	return root.children[0];
}

/** @param {string} name @param {unknown} value */
function requireString(name, value) {
	if (typeof value !== 'string') throw new TypeError(`${name} must be a string`);
}

/** @param {string} name @param {unknown} value @param {string[]} options */
function requireOneOf(name, value, options) {
	if (!options.includes(/** @type {string} */ (value))) {
		throw new TypeError(`${name} must be one of: ${options.join(', ')}`);
	}
}

/**
 * Makes the public API for one platform.
 * @param {() => any | Promise<any>} loadDefault Gives the WebAssembly file, if not chosen by the user.
 */
export function createApi(loadDefault) {
	/** @type {Promise<void> | undefined} */
	let loading;

	/** @param {any} [source] */
	function init(source) {
		loading ??= (async () => {
			const module = source ?? (await loadDefault());
			if (module instanceof WebAssembly.Module || ArrayBuffer.isView(module) || module instanceof ArrayBuffer) {
				initSync({ module });
			} else {
				await initWasm({ module_or_path: module });
			}
		})().catch((error) => {
			// Allow another try, for example after the network failed.
			loading = undefined;
			throw error;
		});
		return loading;
	}

	class Swiftlet {
		#parser;

		/** @param {Parser} parser */
		constructor(parser) {
			if (!(parser instanceof Parser)) throw new TypeError('Use `await Swiftlet.create(grammar)`');
			this.#parser = parser;
		}

		static async create(grammar, { start = 'start', algorithm = 'earley', ambiguity = 'resolve', maxMemory, keepAllTokens = true, maybePlaceholders = false, imports = {} } = {}) {
			requireString('grammar', grammar);
			requireString('start', start);
			requireOneOf('algorithm', algorithm, ALGORITHMS);
			requireOneOf('ambiguity', ambiguity, AMBIGUITIES);
			if (maxMemory !== undefined && !(Number.isSafeInteger(maxMemory) && maxMemory >= 0)) {
				throw new TypeError('maxMemory must be a whole number of bytes');
			}
			if (typeof imports !== 'object' || imports === null) throw new TypeError('imports must be an object');
			const texts = Object.entries(imports).flat();
			for (const [name, text] of Object.entries(imports)) requireString(`imports.${name}`, text);
			if (typeof keepAllTokens !== 'boolean') {
				throw new TypeError('keepAllTokens must be true or false');
			}
			if (typeof maybePlaceholders !== 'boolean') {
				throw new TypeError('maybePlaceholders must be true or false');
			}
			await init();
			return new Swiftlet(guard(() => new Parser(grammar, start, algorithm, ambiguity === 'explicit', maxMemory, keepAllTokens, maybePlaceholders, texts)));
		}

		parse(text) {
			requireString('text', text);
			return build(JSON.parse(guard(() => this.#open().parse(text))), text);
		}

		parseAllErrors(text, { maxErrors = 100 } = {}) {
			requireString('text', text);
			if (!(Number.isSafeInteger(maxErrors) && maxErrors > 0)) {
				throw new TypeError('maxErrors must be a whole number that is at least 1');
			}
			// WebAssembly has 32 bits for it, and no text has more errors than that.
			const limit = Math.min(maxErrors, 0xffffffff);
			const { nodes, errors } = JSON.parse(guard(() => this.#open().parse_all_errors(text, limit)));
			return { tree: build(nodes, text), errors: errors.map((error) => new SwiftletError(error)) };
		}

		check() {
			guard(() => this.#open().check());
		}

		free() {
			this.#parser?.free();
			this.#parser = undefined;
		}

		#open() {
			if (!this.#parser) throw JSON.stringify({ kind: 'freed', message: 'This parser has been freed' });
			return this.#parser;
		}
	}

	return { init, Swiftlet };
}
