#!/usr/bin/env node
// Fails when a file that ships holds a path of the machine that built it; a
// wasm file also when it holds function names, debug info or the list of the
// tools that made it.
//
//   node scripts/release-clean.mjs FILE...
//
// FILE: a wasm file, a program (Linux, macOS, Windows), or an archive of a
// release (.tar.gz, .tgz, .zip), of which every file is looked at and at least
// one must be a program or a wasm file.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gunzipSync, inflateRawSync } from 'node:zlib';

const files = process.argv.slice(2);
if (files.length === 0) {
  console.error('usage: release-clean.mjs FILE...');
  process.exit(2);
}
// Usual home folders and cargo's, and where this machine really has its own.
// /cargo is what the builds write instead (scripts/release-env.sh). Programs
// run one text into the next, so nothing is asked of what comes before a path,
// but that /home/ and the like are no part of a web address.
const quote = (p) => p.replace(/[\\^$.*+?()[\]{}|]/g, '\\$&');
const anyCase = (p) => p.replace(/[a-z]/gi, (c) => `[${c.toLowerCase()}${c.toUpperCase()}]`);
const notWeb = (p) => String.raw`${p}(?<!https?://[\x21-\x7e]{0,200}${p})`;
const { HOME, USERPROFILE, CARGO_HOME, RUSTUP_HOME, CARGO_TARGET_DIR } = process.env;
const own = [HOME, USERPROFILE, CARGO_HOME, RUSTUP_HOME, CARGO_TARGET_DIR, fileURLToPath(new URL('..', import.meta.url))]
  .filter(Boolean)
  .map((p) => resolve(p).replace(/[/\\]+$/, ''))
  .filter((p) => p !== '' && p !== '/cargo');
// A short one like /src is part of other paths too: not after a name.
const folder = (p) => (/^\/[^/]+$/.test(p) ? String.raw`(?<![\w.-])` : '') + (/^[a-z]:/i.test(p) ? anyCase(quote(p)) : quote(p)) + String.raw`[/\\]`;
const usual = ['/home/', '/root/', '/Users/'].map(notWeb).concat(
  String.raw`[A-Za-z]:[/\\]${anyCase('users')}[/\\]`,
  String.raw`\.cargo[/\\]`,
  String.raw`\.rustup[/\\]`,
  String.raw`(?<!/cargo/)registry[/\\]src[/\\]`,
);
const paths = (list) => new RegExp(`(?:${list.join('|')})` + String.raw`[\x20-\x7e]{0,60}`, 'g');
// The bytes of a name that is not plain ASCII, as `latin1` shows them.
const bytes = (p) => Buffer.from(p).toString('latin1');
const inCode = paths([...usual, ...own.map(bytes).map(folder)]);
const inCode16 = paths([...usual, ...own.map(folder)]);
// A text may say "~/.cargo/bin".
const inText = paths(own.map(bytes).map(folder).map(notWeb));

/** The paths in `b`: in a program also those in UTF-16, as Windows has them. */
function find(b, code) {
  const found = b.toString('latin1').match(code ? inCode : inText) ?? [];
  for (const from of code ? [0, 1] : []) found.push(...(b.toString('utf16le', from).match(inCode16) ?? []));
  return found;
}

/** 'wasm', 'program', or '' for anything else. */
function kind(b) {
  const magic = b.length < 8 ? 0 : b.readUInt32BE(0);
  if (magic === 0x0061736d) return 'wasm';
  // ELF, Mach-O (64 bit, and several in one), PE.
  if ([0x7f454c46, 0xcffaedfe, 0xcafebabe].includes(magic) || magic >>> 16 === 0x4d5a) return 'program';
  return '';
}

/** The files in an archive as [name, bytes], or null if `b` is none. */
function unpack(b) {
  if (b.length > 2 && b.readUInt16BE(0) === 0x1f8b) return untar(gunzipSync(b));
  if (b.length > 4 && b.readUInt32BE(0) === 0x504b0304) return unzip(b);
  return null;
}

function untar(b) {
  const out = [];
  const field = (at, n) => b.toString('latin1', at, at + n).replace(/\0.*$/s, '');
  for (let i = 0; i + 512 <= b.length && b[i] !== 0; ) {
    const size = parseInt(field(i + 124, 12), 8);
    if (!(size >= 0) || i + 512 + size > b.length) throw new Error('not a whole tar file');
    // Other types (folders, long names) are read as they are.
    out.push([field(i, 100), b.subarray(i + 512, i + 512 + size)]);
    i += 512 + Math.ceil(size / 512) * 512;
  }
  return out;
}

function unzip(b) {
  const end = b.lastIndexOf('PK\x05\x06', undefined, 'latin1');
  if (end < 0) throw new Error('not a whole zip file');
  const out = [];
  let i = b.readUInt32LE(end + 16);
  for (let left = b.readUInt16LE(end + 10); left > 0; left--) {
    if (b.readUInt32BE(i) !== 0x504b0102) throw new Error('a broken zip file');
    const [method, packed, name, extra, note, at] = [b.readUInt16LE(i + 10), b.readUInt32LE(i + 20), b.readUInt16LE(i + 28), b.readUInt16LE(i + 30), b.readUInt16LE(i + 32), b.readUInt32LE(i + 42)];
    const from = at + 30 + b.readUInt16LE(at + 26) + b.readUInt16LE(at + 28);
    const data = b.subarray(from, from + packed);
    if (method !== 0 && method !== 8) throw new Error(`zip method ${method}`);
    out.push([b.toString('utf8', i + 46, i + 46 + name), method === 8 ? inflateRawSync(data) : data]);
    i += 46 + name + extra + note;
  }
  return out;
}

/** The custom sections of a wasm file as [name, size]. */
function customSections(b) {
  const out = [];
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
  while (i < b.length) {
    const id = b[i++];
    const size = leb();
    const end = i + size;
    if (id === 0) {
      const n = leb();
      out.push([b.toString('utf8', i, i + n), size]);
    }
    i = end;
  }
  return out;
}

/** Looks at one file, prints what it is and what must not ship. True if clean. */
function clean(name, b) {
  const is = kind(b);
  const custom = is === 'wasm' ? customSections(b) : [];
  const extra = custom.filter(([n]) => n === 'name' || n === 'producers' || n.startsWith('.debug') || n === 'sourceMappingURL');
  const found = find(b, is);
  if (is || found.length > 0) {
    const sections = is === 'wasm' ? `, sections ${custom.map(([n, s]) => `${n} (${s})`).join(', ') || 'without extras'}` : '';
    console.log(`release-clean: ${name}: ${is || 'text'}, ${b.length} bytes${sections}, ${found.length} paths of a machine`);
  }
  if (extra.length > 0) console.error(`  must not ship: ${extra.map(([n]) => n).join(', ')}`);
  for (const p of found.slice(0, 5)) console.error(`  path: ${p}`);
  return extra.length === 0 && found.length === 0;
}

let ok = true;
for (const file of files) {
  try {
    const b = readFileSync(file);
    const inside = unpack(b) ?? [['', b]];
    if (!inside.some(([, x]) => kind(x))) throw new Error('no program and no wasm file');
    for (const [name, x] of inside) ok = clean(name ? `${file}: ${name}` : file, x) && ok;
  } catch (e) {
    console.error(`release-clean: ${file}: ${e.message}`);
    process.exit(2);
  }
}
process.exit(ok ? 0 : 1);
