#!/usr/bin/env bash
# Packs docs/command-api.md (the text of `meshforge ops OP --long` and
# `ops --all`) into the file the CLI crate ships, zlib-compressed.
#
#   scripts/pack-docs.sh           # writes the file if its text is out of date
#   scripts/pack-docs.sh --check   # fails if it is
#
# The unpacked text is what counts: another zlib may pack it differently.
set -euo pipefail
cd "$(dirname "$0")/.."
exec node - "${1:-}" <<'JS'
const fs = require("fs"), zlib = require("zlib");
const from = "docs/command-api.md", to = "crates/meshforge-cli/command-api.md.z";
const mode = process.argv[2];
if (mode && mode !== "--check") {
  console.error("usage: scripts/pack-docs.sh [--check]");
  process.exit(2);
}
const text = fs.readFileSync(from);
let same = false;
try {
  same = zlib.inflateSync(fs.readFileSync(to)).equals(text);
} catch {}
if (!same && mode) {
  console.error(`pack-docs: ${to} is not ${from}: run scripts/pack-docs.sh and commit it`);
  process.exit(1);
}
if (!same) fs.writeFileSync(to, zlib.deflateSync(text, { level: 9, memLevel: 9 }));
console.log(`pack-docs: ok (${text.length} bytes as ${fs.statSync(to).size})`);
JS
