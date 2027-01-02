/**
 * @typedef {{ kind: 'tree', depth: number, name: string }} TreeRow
 * @typedef {{ kind: 'token', depth: number, name: string, text: string, start: number, end: number }} TokenRow
 * @typedef {{ kind: 'missing', depth: number }} MissingRow  A `[...]` that the text left out.
 * @typedef {TreeRow | TokenRow | MissingRow} Row  One node; a tree is a list of these in reading order.
 *
 * @typedef {object} Failure
 * @property {'grammar' | 'text' | 'engine'} source
 * @property {string} message
 * @property {number | null} [offset]
 * @property {number | null} [line]
 * @property {number | null} [column]
 * @property {string[]} [expected]
 *
 * @typedef {object} Input
 * @property {string} grammar
 * @property {string} text
 * @property {string} start
 * @property {'earley' | 'clr' | 'lalr'} algorithm
 * @property {'resolve' | 'explicit'} ambiguity
 * @property {boolean} [keepAllTokens]  Whether strings in rules are part of the tree. Default: true.
 * @property {boolean} [maybePlaceholders]  Whether the tree shows where a `[...]` is missing. Default: false.
 *
 * @typedef {{ rows: Row[], error?: undefined, ms: number } | { rows?: undefined, error: Failure, ms?: number }} Outcome
 */
export {};
