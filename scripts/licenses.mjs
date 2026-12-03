#!/usr/bin/env node
// Lists the licence of every crate the published packages depend on (normal
// and build dependencies, all features of the shipped builds, every target the
// release builds for) from `cargo metadata`, checks each licence expression
// against the permissive allow-list, and checks that NOTICE names each crate.
//
//   node scripts/licenses.mjs            # table + checks; exit 1 on a problem
//   node scripts/licenses.mjs --md       # the table as Markdown
//
// No extra tools: reads Cargo metadata only. Dev-dependencies (tests, benches)
// are not shipped and are left out; NOTICE lists them separately.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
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
console.error('licences: all permissive, all named in NOTICE');
