#!/usr/bin/env node
// Lists the licence of every crate the published packages depend on (normal
// and build dependencies, all features of the shipped builds, every target the
// release builds for) from `cargo metadata`, checks each licence expression
// against the permissive allow-list, and checks that NOTICE names each crate.
// It also reads the licence files inside each crate's source: one that holds a
// licence the crate's Cargo.toml does not name (code ported from elsewhere)
// must be named in NOTICE, as `crate: path/of/the/file`.
//
//   node scripts/licenses.mjs            # table + checks; exit 1 on a problem
//   node scripts/licenses.mjs --md       # the table as Markdown
//
// No extra tools: reads Cargo metadata only. Dev-dependencies (tests, benches)
// are not shipped and are left out; NOTICE lists them separately.
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const ROOTS = ['meshforge', 'meshforge-cli', 'meshforge-wasm'];
const TARGETS = [
  'x86_64-unknown-linux-gnu',
  'aarch64-unknown-linux-gnu',
  'aarch64-apple-darwin',
  'x86_64-apple-darwin',
  'x86_64-pc-windows-gnu',
  'wasm32-unknown-unknown',
  'wasm32-wasip1',
];
const ALLOWED = new Set([
  'MIT', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', 'Zlib', 'ISC', '0BSD',
  'Unlicense', 'Unicode-3.0', 'Unicode-DFS-2016', 'BSL-1.0', 'CC0-1.0',
  'Apache-2.0 WITH LLVM-exception',
]);

// A tiny SPDX expression evaluator: OR = any side allowed, AND = both.
function allowed(expr) {
  const toks = expr.replace(/\//g, ' OR ').replace(/\(/g, ' ( ').replace(/\)/g, ' ) ').split(/\s+/).filter(Boolean);
  let i = 0;
  const primary = () => {
    if (toks[i] === '(') { i++; const v = or(); i++; return v; }
    let id = toks[i++];
    if (toks[i] === 'WITH') { id = `${id} WITH ${toks[i + 1]}`; i += 2; }
    return ALLOWED.has(id) || ALLOWED.has(id.split(' WITH ')[0]);
  };
  const and = () => { let v = primary(); while (toks[i] === 'AND') { i++; const r = primary(); v = v && r; } return v; };
  const or = () => { let v = and(); while (toks[i] === 'OR') { i++; const r = and(); v = v || r; } return v; };
  return or();
}

// Which licences a text holds, by phrases of their own.
const TEXTS = [
  ['MIT', /Permission is hereby granted, free of charge/],
  ['Apache-2.0', /Apache License|apache\.org\/licenses/],
  ['BSD', /Redistribution and use in source and binary forms/],
  ['Zlib', /misrepresent(ed)? (as being )?the original software/],
  ['ISC', /Permission to use, copy, modify, and(\/or)? distribute/],
  ['BSL-1.0', /Boost Software License/],
  ['Unlicense', /free and unencumbered software/],
  ['CC0-1.0', /CC0 1\.0|Creative Commons Legal Code/],
  ['Unicode', /Unicode, Inc|UNICODE LICENSE/],
  ['MPL-2.0', /Mozilla Public License/i],
  ['GPL', /GNU (Lesser |Affero |Library )?General Public License/i],
];
const FILE = /^(un)?licen[cs]e|^copying|^copyright|^notices?([-_.]|$)|third[-_ ]?party/i;

function licenceFiles(dir) {
  const out = [];
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) out.push(...licenceFiles(p));
    else if (FILE.test(e.name) && !/\.(rs|c|h|py|js|json|html)$/i.test(e.name)) out.push(p);
  }
  return out.sort();
}

// Files of the crate with a licence that `expr` does not name: [path, licences].
function unnamed(dir, expr) {
  const known = (id) => (id === 'ISC' ? /\b(ISC|0BSD)\b/ : id === 'BSD' ? /\bBSD-/ : id === 'Unicode' ? /\bUnicode-/ : new RegExp(`(^|[^A-Za-z0-9])${id.replace('.', '\\.')}([^A-Za-z0-9]|$)`)).test(expr);
  const out = [];
  for (const f of licenceFiles(dir)) {
    const text = readFileSync(f, 'utf8').replace(/\s+/g, ' ');
    const ids = TEXTS.filter(([, re]) => re.test(text)).map(([id]) => id);
    // A pointer to files that are read themselves ("see LICENSE-MIT") holds none.
    const extra = ids.length ? ids.filter((id) => !known(id)) : text.length > 600 ? ['unknown text'] : [];
    if (extra.length) out.push([relative(dir, f), extra]);
  }
  return out;
}

const pkgs = new Map();
const used = new Map(); // id -> Set(target)
for (const t of TARGETS) {
  const meta = JSON.parse(execFileSync('cargo', ['metadata', '--format-version', '1', '--all-features', '--filter-platform', t], { cwd: root, maxBuffer: 1 << 28 }));
  for (const p of meta.packages) pkgs.set(p.id, p);
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const stack = meta.packages.filter((p) => ROOTS.includes(p.name) && !p.source).map((p) => p.id);
  const seen = new Set();
  while (stack.length) {
    const id = stack.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    if (!used.has(id)) used.set(id, new Set());
    used.get(id).add(t);
    for (const d of nodes.get(id)?.deps ?? []) {
      if (d.dep_kinds.some((k) => k.kind !== 'dev')) stack.push(d.pkg);
    }
  }
}

const notice = readFileSync(resolve(root, 'NOTICE'), 'utf8');
const rows = [];
const files = [];
const problems = [];
for (const [id, targets] of used) {
  const p = pkgs.get(id);
  if (!p.source) continue; // our own crates
  const lic = p.license ?? (p.license_file ? `file: ${p.license_file}` : 'NONE');
  const ok = p.license ? allowed(p.license) : false;
  const inNotice = new RegExp(`(^|[^A-Za-z0-9_-])${p.name.replace(/[-]/g, '[-_]')}([^A-Za-z0-9_-]|$)`).test(notice);
  rows.push({ name: p.name, version: p.version, license: lic, ok, inNotice, targets: targets.size === TARGETS.length ? 'all' : [...targets].join(',') });
  if (!ok) problems.push(`${p.name} ${p.version}: licence "${lic}" is not on the allow-list`);
  if (!inNotice) problems.push(`${p.name} ${p.version}: not named in NOTICE`);
  for (const [file, ids] of unnamed(dirname(p.manifest_path), lic)) {
    files.push(`${p.name}: ${file}`);
    if (!notice.includes(`${p.name}: ${file}`)) problems.push(`${p.name} ${p.version}: ${file} holds a licence its Cargo.toml ("${lic}") does not name: ${ids.join(', ')}; NOTICE must say "${p.name}: ${file}"`);
  }
}
rows.sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));

if (process.argv.includes('--md')) {
  console.log('| crate | version | licence | targets |\n|---|---|---|---|');
  for (const r of rows) console.log(`| ${r.name} | ${r.version} | ${r.license} | ${r.targets} |`);
} else {
  for (const r of rows) {
    console.log(`${r.ok ? 'ok ' : 'BAD'} ${r.inNotice ? '   ' : 'N? '} ${r.name.padEnd(28)} ${r.version.padEnd(10)} ${r.license.padEnd(40)} ${r.targets}`);
  }
}
const byLic = {};
for (const r of rows) byLic[r.license] = (byLic[r.license] ?? 0) + 1;
console.error(`\n${rows.length} third-party crates in the shipped builds of ${ROOTS.join(', ')} (${TARGETS.length} targets).`);
for (const [l, n] of Object.entries(byLic).sort((a, b) => b[1] - a[1])) console.error(`  ${String(n).padStart(3)}  ${l}`);
if (problems.length) {
  console.error(`\n${problems.length} problem(s):`);
  for (const p of problems) console.error(`  ${p}`);
  process.exit(1);
}
console.error(`licence files beyond the crates' own licences: ${files.length}, all named in NOTICE`);
console.error('licences: all permissive, all named in NOTICE');
