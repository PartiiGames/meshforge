// Runs the weights_bench example (built for wasm32-wasip1) under node's WASI,
// headless, single thread. Usage:
//   node bench-weights/run-wasm.mjs <weights_bench.wasm> <testdata/hlab> [/hlab/<char>/<tier>.glb ...]
// Paths given to the program are inside the WASI sandbox, where <testdata/hlab>
// is mounted at /hlab (and the sibling testdata/cc0 at /cc0). Prints the program's table, then the final size of the
// wasm linear memory (it only grows, so it is the run's high-water mark).
import { WASI } from 'node:wasi';
import { readFile } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { resolve } from 'node:path';

const [wasmPath, dataDir, ...args] = process.argv.slice(2);
const wasi = new WASI({
  version: 'preview1',
  args: ['weights_bench', ...args],
  // MF_TP (DIAG, design §20.14): the trunk profile's strength, passed through.
  env: process.env.MF_TP ? { MF_TP: process.env.MF_TP } : {},
  // testdata/cc0 (committed CC0 bodies) at /cc0 when present.
  preopens: Object.assign(
    existsSync(dataDir) ? { '/hlab': dataDir } : {},
    existsSync(resolve(dataDir, '../cc0')) ? { '/cc0': resolve(dataDir, '../cc0') } : {},
  ),
  returnOnExit: true,
});
const module = await WebAssembly.compile(await readFile(wasmPath));
const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
const code = wasi.start(instance);
const mb = instance.exports.memory.buffer.byteLength / (1 << 20);
console.log(`wasm linear memory at exit: ${mb.toFixed(1)} MB`);
process.exitCode = code;
