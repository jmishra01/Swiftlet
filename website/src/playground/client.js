/** @import { Input, Outcome } from './types.js' */

const TIME_LIMIT_MS = 5000;

/**
 * Runs the parser in a worker, so a slow grammar can be stopped without freezing the page.
 * Only the newest input matters: one that arrives while the worker is busy replaces any
 * other that is waiting.
 */
export class ParserClient {
	/** @type {Worker | undefined} */ #worker;
	/** @type {ReturnType<typeof setTimeout> | undefined} */ #timer;
	/** @type {Input | undefined} */ #waiting;
	/** @type {Input | undefined} */ #current;
	#ready = false;
	#busy = false;
	#onOutcome;

	/** @param {(outcome: Outcome, input?: Input) => void} onOutcome */
	constructor(onOutcome) {
		this.#onOutcome = onOutcome;
		this.#open();
	}

	/** @param {Input} input */
	parse(input) {
		this.#waiting = input;
		this.#next();
	}

	close() {
		clearTimeout(this.#timer);
		this.#worker?.terminate();
	}

	#open() {
		this.#ready = false;
		this.#busy = false;
		this.#worker = new Worker(new URL('./parser.worker.js', import.meta.url), { type: 'module' });
		this.#worker.onmessage = ({ data }) => {
			if (data.ready) {
				this.#ready = true;
				this.#next();
			} else if (data.outcome) {
				this.#busy = false;
				clearTimeout(this.#timer);
				if (!this.#waiting) this.#onOutcome(data.outcome, this.#current);
				this.#next();
			} else if (data.crashed) {
				this.#restart(`The parser crashed: ${data.crashed}`);
			} else {
				this.#fail(`The parser could not be loaded: ${data.message}`);
			}
		};
		this.#worker.onerror = () => this.#fail('The parser could not be loaded.');
	}

	#next() {
		if (!this.#ready || this.#busy || !this.#waiting) return;
		this.#busy = true;
		this.#current = this.#waiting;
		this.#worker?.postMessage(this.#current);
		this.#waiting = undefined;
		this.#timer = setTimeout(
			() => this.#restart(`Stopped after ${TIME_LIMIT_MS / 1000} seconds without a result.`),
			TIME_LIMIT_MS
		);
	}

	/** @param {string} message */
	#restart(message) {
		this.close();
		if (!this.#waiting) this.#fail(message);
		this.#open();
	}

	/** @param {string} message */
	#fail(message) {
		this.#onOutcome({ error: { source: 'engine', message } }, this.#current);
	}
}
