// SPDX-License-Identifier: MIT OR Apache-2.0
// node run-wasi.mjs <module.wasm> [args...]: runs a wasm32-wasip1 program, single thread.
import { WASI } from 'node:wasi';
import { readFile } from 'node:fs/promises';
const [wasmPath, ...args] = process.argv.slice(2);
const wasi = new WASI({ version: 'preview1', args: ['prog', ...args], env: {}, preopens: {}, returnOnExit: true });
const m = await WebAssembly.compile(await readFile(wasmPath));
const inst = await WebAssembly.instantiate(m, wasi.getImportObject());
const code = wasi.start(inst);
console.log(`wasm linear memory at exit: ${(inst.exports.memory.buffer.byteLength / (1 << 20)).toFixed(1)} MB`);
process.exitCode = code;
