#!/usr/bin/env node
// Fails when a wasm file that ships holds function names, debug info, the list
// of the tools that made it, or a path of the machine that built it.
//
//   node scripts/wasm-clean.mjs FILE.wasm...
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const files = process.argv.slice(2);
if (files.length === 0) {
  console.error('usage: wasm-clean.mjs FILE.wasm...');
  process.exit(2);
}
// Usual home folders, and where this machine really has its own. /cargo is what
// the builds write instead (scripts/wasm-env.sh).
const text = (p) => Buffer.from(p).toString('latin1').replace(/[\\^$.*+?()[\]{}|]/g, '\\$&');
const own = [process.env.HOME, process.env.CARGO_HOME, process.env.RUSTUP_HOME, fileURLToPath(new URL('..', import.meta.url))]
  .map((p) => (p ?? '').replace(/[/\\]+$/, ''))
  .filter((p) => p !== '' && p !== '/cargo')
  // A short one like /src is part of other paths too: not after a name.
  .map((p) => (/^\/[^/]+$/.test(p) ? String.raw`(?<![\w.-])` : '') + text(p) + String.raw`[/\\]`);
const usual = String.raw`/home/|/root/|/Users/|[A-Za-z]:\\Users\\|\.cargo[/\\]|\.rustup[/\\]`;
const machine = new RegExp(`(?:${[usual, ...own].join('|')})` + String.raw`[\x20-\x7e]{0,60}`, 'g');
let bad = false;
for (const file of files) {
  const b = readFileSync(file);
  if (b.length < 8 || b.readUInt32LE(0) !== 0x6d736100) {
    console.error(`${file} is not a wasm file`);
    process.exit(2);
  }
  let i = 8;
  const leb = () => {
    let r = 0, scale = 1, c;
    do {
      c = b[i++];
      r += (c & 127) * scale;
      scale *= 128;
    } while (c & 128);
    return r;
  };
  const custom = [];
  while (i < b.length) {
    const id = b[i++];
    const size = leb();
    const end = i + size;
    if (id === 0) {
      const n = leb();
      custom.push([b.toString('utf8', i, i + n), size]);
    }
    i = end;
  }
  const extra = custom.filter(([n]) => n === 'name' || n === 'producers' || n.startsWith('.debug') || n === 'sourceMappingURL');
  const paths = b.toString('latin1').match(machine) ?? [];
  console.log(`wasm-clean: ${file}: ${b.length} bytes, sections ${custom.map(([n, s]) => `${n} (${s})`).join(', ') || 'without extras'}, ${paths.length} paths of a machine`);
  if (extra.length > 0) console.error(`  must not ship: ${extra.map(([n]) => n).join(', ')}`);
  for (const p of paths.slice(0, 5)) console.error(`  path: ${p}`);
  bad ||= extra.length > 0 || paths.length > 0;
}
process.exit(bad ? 1 : 0);
