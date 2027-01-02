import init, { last_panic, parse } from '../wasm/swiftlet_playground.js';

const ready = init().then(
	() => postMessage({ ready: true }),
	(error) => postMessage({ ready: false, message: String(error) })
);

self.onmessage = async ({ data }) => {
	await ready;
	const { grammar, text, start, algorithm, ambiguity, keepAllTokens = true, maybePlaceholders = false } = data;
	try {
		const began = performance.now();
		const json = parse(grammar, text, start, algorithm, ambiguity === 'explicit', keepAllTokens, maybePlaceholders);
		const ms = performance.now() - began;
		postMessage({ outcome: { ...JSON.parse(json), ms } });
	} catch (error) {
		// A panic or stack overflow leaves the module unusable, so the page replaces this worker.
		let message = String(error);
		try {
			message = last_panic() || message;
		} catch {
			// Keep the original error.
		}
		postMessage({ crashed: message });
	}
};
