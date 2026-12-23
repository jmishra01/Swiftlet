import { createApi } from './core.js';

// Bundlers find the file through this exact form of `new URL`.
export const { init, Swiftlet } = createApi(() => new URL('../wasm/swiftlet_bg.wasm', import.meta.url));
export { SwiftletError } from './core.js';
