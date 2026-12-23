import { readFile } from 'node:fs/promises';
import { createApi } from './core.js';

export const { init, Swiftlet } = createApi(() => readFile(new URL('../wasm/swiftlet_bg.wasm', import.meta.url)));
export { SwiftletError } from './core.js';
