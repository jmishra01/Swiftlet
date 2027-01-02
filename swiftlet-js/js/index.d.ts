export interface SwiftletOptions {
	/** The rule to start from. Default: `"start"`. */
	start?: string;
	/**
	 * - `"earley"` (default) handles any context-free grammar.
	 * - `"clr"` is faster, but some grammars have conflicts.
	 * - `"lalr"` is like `"clr"` with smaller tables, and slightly more conflicts.
	 */
	algorithm?: 'earley' | 'clr' | 'lalr';
	/**
	 * What Earley does with a text that can be read in several ways: pick one tree (`"resolve"`,
	 * the default), or list all of them under a tree named `_ambiguity` (`"explicit"`).
	 */
	ambiguity?: 'resolve' | 'explicit';
	/**
	 * About how many bytes one parse may use. A parse that needs more fails with an error of kind
	 * `"memory"`, and the parser can still be used. Default: no limit, so a parse that runs out
	 * of memory is a `"crash"`.
	 */
	maxMemory?: number;
	/**
	 * Whether strings written in a rule, such as `"+"`, are part of the tree. With `false`, they are
	 * left out, but named terminals and regexes stay. Default: `true`.
	 */
	keepAllTokens?: boolean;
	/**
	 * Whether a `[...]` that is missing in the text leaves a `null` in the tree for each symbol in it,
	 * so that the children after it keep their position. Strings only count if they are part of the
	 * tree. Default: `false`.
	 */
	maybePlaceholders?: boolean;
	/**
	 * The names and texts of the grammars that this one imports from, such as `{ numbers: '...' }` for
	 * `%import numbers (INT, expr)`.
	 */
	imports?: Record<string, string>;
}

/** What a rule matched. `Missing` is `null` for parsers with `maybePlaceholders`. */
export interface Tree<Missing = never> {
	type: 'tree';
	/** The name of the rule, or its alias. */
	name: string;
	children: Node<Missing>[];
	/**
	 * Where the text that the rule matched starts, so that `input.slice(start, end)` is this text. It
	 * includes strings that were left out of the tree. All four are `null` if the rule matched no
	 * token.
	 */
	start: number | null;
	end: number | null;
	/** Counted from 1. */
	line: number | null;
	/** Counted from 1, in UTF-16 code units like `start`. */
	column: number | null;
}

/** A piece of the text. */
export interface Token {
	type: 'token';
	/** The name of the terminal. */
	name: string;
	text: string;
	/** Where the token starts, so that `input.slice(start, end)` is its text. */
	start: number;
	end: number;
	/** Counted from 1. */
	line: number;
	/** Counted from 1, in UTF-16 code units like `start`. */
	column: number;
}

export type Node<Missing = never> = Tree<Missing> | Token | Missing;

/**
 * - `"grammar"`: the grammar is wrong, or has a conflict.
 * - `"syntax"`: the text does not match the grammar. Only this kind has a position.
 * - `"memory"`: the parse needs more than `maxMemory`.
 * - `"freed"`: the parser was used after `free()`.
 * - `"crash"`: Swiftlet failed, and stays unusable until the page or worker is reloaded.
 */
export type SwiftletErrorKind = 'grammar' | 'syntax' | 'memory' | 'freed' | 'crash';

export class SwiftletError extends Error {
	private constructor();
	name: 'SwiftletError';
	kind: SwiftletErrorKind;
	/** Where the unexpected text starts, as an index into the input. */
	offset?: number;
	/** Counted from 1. */
	line?: number;
	/** Counted from 1. */
	column?: number;
	/** Patterns that could have come next. Empty if the text should have ended. */
	expected?: string[];
}

/** What `parseAllErrors` finds. */
export interface AllErrors<Missing = never> {
	tree: Node<Missing>;
	/** In the order of the text, at most `maxErrors`, which is 100 by default. */
	errors: SwiftletError[];
}

/** A parser for one grammar. */
export class Swiftlet<Missing = never> {
	private constructor();

	/**
	 * Loads a grammar, and the WebAssembly file on first use.
	 * @throws {SwiftletError} If the grammar is not valid.
	 */
	static create(grammar: string, options?: SwiftletOptions & { maybePlaceholders?: false }): Promise<Swiftlet>;
	static create(grammar: string, options: SwiftletOptions & { maybePlaceholders: boolean }): Promise<Swiftlet<null>>;
	static create(grammar: string, options?: SwiftletOptions): Promise<Swiftlet>;

	/**
	 * Parses a text.
	 * @throws {SwiftletError} If the text does not match the grammar, or runs into a conflict.
	 */
	parse(text: string): Node<Missing>;

	/**
	 * Parses a text and goes on after an error, to find all of them.
	 *
	 * The grammar lists the tokens that end a part, such as `%recover ";"`. After an error, the parser
	 * skips to the next one. The tree has a node `_error` with the tokens of each part that is wrong.
	 * Without `%recover`, there is at most one error.
	 * @throws {SwiftletError} For anything that is not an error in the text, such as a parser that uses
	 * Earley. Only `"clr"` and `"lalr"` can do this.
	 */
	parseAllErrors(text: string, options?: { maxErrors?: number }): AllErrors<Missing>;

	/**
	 * Reports conflicts that `parse` only shows for texts that run into them.
	 * @throws {SwiftletError} If the grammar has a conflict that CLR or LALR cannot settle.
	 */
	check(): void;

	/** Releases the parser's memory now, instead of when it is garbage collected. */
	free(): void;
}

/**
 * Loads the WebAssembly file ahead of time, or from somewhere else. Only the first call counts,
 * and `Swiftlet.create` does this by itself.
 * @param source A URL, a response, the bytes of the file, or a compiled module.
 */
export function init(
	source?: string | URL | Request | Response | ArrayBuffer | ArrayBufferView | WebAssembly.Module
): Promise<void>;
