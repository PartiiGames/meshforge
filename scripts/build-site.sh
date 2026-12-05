#!/usr/bin/env bash
# Regenerate the static site in site/ from the docs, so it stays in sync.
#   scripts/build-site.sh            # regenerate
#   scripts/build-site.sh --check    # regenerate, then fail if site/ changed (CI)
# Needs node (>= 18). No network, no npm packages.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
site=site
board=bench-results/blender-568f752   # the board the numbers on index.html come from

for f in docs/command-api.md docs/cli.md AGENTS.md SKILL.md docs/partii-runtime.md "$board/board.png"; do
  [ -f "$f" ] || { echo "build-site: missing $f" >&2; exit 1; }
done

# 1. assets
mkdir -p "$site/img"
cp "$board/board.png" "$site/img/board.png"
cp docs/img/hero.png "$site/img/hero.png"

# 2. doc pages, generated from the Markdown
node scripts/site/md2html.mjs docs/command-api.md "$site/commands.html" "Command reference" docs/command-api.md
node scripts/site/md2html.mjs docs/cli.md "$site/cli.html" "CLI guide" docs/cli.md

# 3. inline the shared CSS into the hand-written pages (between <style id="css"> and </style>)
node -e '
const fs = require("fs");
const css = fs.readFileSync("scripts/site/site.css", "utf8").trim();
for (const f of process.argv.slice(1)) {
  const s = fs.readFileSync(f, "utf8");
  const t = s.replace(/<style id="css">[\s\S]*?<\/style>/, () => `<style id="css">${css}</style>`);
  if (t === s && !s.includes(css)) { console.error("build-site: no <style id=\"css\"> in " + f); process.exit(1); }
  fs.writeFileSync(f, t);
}' "$site/index.html" "$site/quickstart.html"

# 4. llms-full.txt: everything an agent needs, in one fetch
{
  cat "$site/llms.txt"
  for f in AGENTS.md SKILL.md docs/cli.md docs/command-api.md docs/partii-runtime.md; do
    printf '\n\n================================================================\n'
    printf 'FILE: %s\n' "$f"
    printf 'SOURCE: https://github.com/PartiiGames/meshforge/blob/main/%s\n' "$f"
    printf '================================================================\n\n'
    cat "$f"
  done
} > "$site/llms-full.txt"

echo "build-site: ok ($(du -sh "$site" | cut -f1) in $site/)"

if [ "${1:-}" = "--check" ]; then
  if [ -n "$(git status --porcelain -- "$site")" ]; then
    git status --short -- "$site" >&2
    echo "build-site: site/ is out of date or has untracked files; run scripts/build-site.sh and commit" >&2
    exit 1
  fi
fi
