#!/usr/bin/env node
// The largest functions of a wasm file, and a limit on them.
//
//   node scripts/wasm-functions.mjs FILE.wasm [--max BYTES]
//
// Engines compile a function whole, the first time it is called. When the
// command dispatch or the readers of commands melt into one function of half a
// megabyte, the first command takes twice as long and Node needs up to six
// times the memory. A limit on the file's size does not notice: the file can
// even be smaller. Exits 1 when the largest body is over BYTES.
import { readFileSync } from 'node:fs';

const args = process.argv.slice(2);
const at = args.indexOf('--max');
const max = at < 0 ? Infinity : Number(args.splice(at, 2)[1]);
const file = args[0];
if (args.length !== 1 || !(max > 0)) {
  console.error('usage: wasm-functions.mjs FILE.wasm [--max BYTES]');
  process.exit(2);
}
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
const bodies = [];
let imported = 0;
const names = new Map();
const text = () => {
  const n = leb();
  i += n;
  return b.toString('utf8', i - n, i);
};
const limits = () => {
  const flags = b[i++];
  leb();
  if (flags & 1) leb();
};
while (i < b.length) {
  const id = b[i++];
  const end = leb() + i;
  if (id === 2) {
    for (let n = leb(); n > 0; n--) {
      text();
      text();
      const kind = b[i++];
      if (kind === 0) { imported++; leb(); }
      else if (kind === 1) { i++; limits(); }
      else if (kind === 2) limits();
      else if (kind === 3) i += 2;
      else { i++; leb(); }
    }
  } else if (id === 10) {
    for (let n = leb(); n > 0; n--) {
      const size = leb();
      bodies.push([size, bodies.length]);
      i += size;
    }
  } else if (id === 0 && text() === 'name') {
    while (i < end) {
      const sub = b[i++];
      const stop = leb() + i;
      if (sub === 1) for (let n = leb(); n > 0; n--) { const f = leb(); names.set(f, text()); }
      i = stop;
    }
  }
  i = end;
}
if (bodies.length === 0) {
  console.error(`${file} has no functions`);
  process.exit(2);
}
bodies.sort((p, q) => q[0] - p[0]);
for (const [size, n] of bodies.slice(0, 5)) {
  console.log(`${String(size).padStart(9)}  ${(names.get(n + imported) ?? `function ${n + imported}`).slice(0, 120)}`);
}
const largest = bodies[0][0];
console.log(`wasm-functions: largest ${largest} bytes${at < 0 ? '' : ` (limit ${max})`}, ${bodies.length} functions`);
if (largest > max) {
  console.error(`wasm-functions: the largest function is over the limit. Split it, do not raise the limit:
- Session::dispatch: move long arms (7 or more lines) into functions of their own,
  #[inline(never)] fn op_<name>(&mut self, op, tx, cmd), in crates/meshforge/src/command;
- another function that has grown by inlining: mark the long functions it calls #[inline(never)].`);
  process.exit(1);
}
