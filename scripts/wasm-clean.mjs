#!/usr/bin/env node
// Fails when a wasm file that ships holds function names, debug info, the list
// of the tools that made it, or a path of the machine that built it.
//
//   node scripts/wasm-clean.mjs FILE.wasm...
import { readFileSync } from 'node:fs';

const files = process.argv.slice(2);
if (files.length === 0) {
  console.error('usage: wasm-clean.mjs FILE.wasm...');
  process.exit(2);
}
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
  const paths = b.toString('latin1').match(/(?:\/home\/|\/root\/|\/Users\/|[A-Za-z]:\\Users\\|\.cargo[/\\]|\.rustup[/\\])[\x20-\x7e]{0,60}/g) ?? [];
  console.log(`wasm-clean: ${file}: ${b.length} bytes, sections ${custom.map(([n, s]) => `${n} (${s})`).join(', ') || 'without extras'}, ${paths.length} paths of a machine`);
  if (extra.length > 0) console.error(`  must not ship: ${extra.map(([n]) => n).join(', ')}`);
  for (const p of paths.slice(0, 5)) console.error(`  path: ${p}`);
  bad ||= extra.length > 0 || paths.length > 0;
}
process.exit(bad ? 1 : 0);
