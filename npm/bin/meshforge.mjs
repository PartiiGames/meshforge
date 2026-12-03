#!/usr/bin/env node
// meshforge CLI for npm: the same `meshforge` binary as `cargo install meshforge-cli`,
// compiled to wasm32-wasip1 and run under Node's built-in WASI. Zero install, no
// native code, the same on Linux, macOS and Windows.
//
// Files: the host file system is mounted and the CLI starts in the current
// directory, so relative (`out/crate.png`), parent (`../x.glb`) and absolute
// paths work as they do natively. On Windows the current drive is mounted
// (as /c, /d, ...): use relative paths or forward-slash paths on that drive.
// Single-threaded (no rayon); everything else matches the native CLI.
// SPDX-License-Identifier: MIT OR Apache-2.0
import { readFile } from 'node:fs/promises';
import process from 'node:process';
import path from 'node:path';

// Node prints "ExperimentalWarning: WASI is an experimental feature" once; the
// CLI's own stderr is part of its contract (one line per command), so drop it.
const emit = process.emitWarning;
process.emitWarning = (w, ...rest) => {
  const type = typeof rest[0] === 'string' ? rest[0] : rest[0]?.type;
  if (type === 'ExperimentalWarning' && String(w?.message ?? w).includes('WASI')) return;
  return emit.call(process, w, ...rest);
};

const { WASI } = await import('node:wasi');

const cwd = process.cwd();
const preopens = {};
let guestCwd;
if (process.platform === 'win32') {
  const root = path.parse(cwd).root; // "C:\\"
  const drive = '/' + root[0].toLowerCase();
  preopens[drive] = root;
  guestCwd = drive + '/' + cwd.slice(root.length).replaceAll('\\', '/');
} else {
  preopens['/'] = '/';
  guestCwd = cwd;
}

const wasi = new WASI({
  version: 'preview1',
  args: ['meshforge', ...process.argv.slice(2)],
  env: { ...process.env, MESHFORGE_RUNTIME: 'wasi', MESHFORGE_WASI_CWD: guestCwd },
  preopens,
  returnOnExit: true,
});

const bytes = await readFile(new URL('../meshforge-cli.wasm', import.meta.url));
const module = await WebAssembly.compile(bytes);
const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
let code;
try {
  code = wasi.start(instance);
} catch (e) {
  // A Rust panic under panic=abort traps: report it like the native binary would.
  process.stderr.write(`meshforge: the WASI build stopped: ${e?.message ?? e}\n`);
  code = 101;
}
process.exitCode = code ?? 0;
