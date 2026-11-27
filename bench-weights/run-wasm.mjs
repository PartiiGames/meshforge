// Runs the weights_bench example (built for wasm32-wasip1) under node's WASI,
// headless, single thread. Usage:
//   node bench-weights/run-wasm.mjs <weights_bench.wasm> <testdata/hlab> [/hlab/<char>/<tier>.glb ...]
// Paths given to the program are inside the WASI sandbox, where <testdata/hlab>
// is mounted at /hlab. Prints the program's table, then the final size of the
// wasm linear memory (it only grows, so it is the run's high-water mark).
import { WASI } from 'node:wasi';
import { readFile } from 'node:fs/promises';

const [wasmPath, dataDir, ...args] = process.argv.slice(2);
const wasi = new WASI({
  version: 'preview1',
  args: ['weights_bench', ...args],
  env: {},
  preopens: { '/hlab': dataDir },
  returnOnExit: true,
});
const module = await WebAssembly.compile(await readFile(wasmPath));
const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
const code = wasi.start(instance);
const mb = instance.exports.memory.buffer.byteLength / (1 << 20);
console.log(`wasm linear memory at exit: ${mb.toFixed(1)} MB`);
process.exitCode = code;
