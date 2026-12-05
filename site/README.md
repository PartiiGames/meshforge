# meshforge website

Static files for the meshforge site (intended host: meshforge.partii.games).
No framework, no JavaScript, no external fonts, scripts or trackers; every
link inside the site is relative, so any static host works.

| file | made how |
|---|---|
| `index.html` | by hand; its `<style id="css">` block is filled by the build |
| `quickstart.html` | by hand; the session output was pasted from a real run of `meshforge` 0.4.0, and `img/quickstart-crate.png` is that run's `crate.png` |
| `commands.html` | generated from `docs/command-api.md` |
| `cli.html` | generated from `docs/cli.md` |
| `llms.txt` | by hand (the llms.txt convention: a short summary for agents) |
| `llms-full.txt` | generated: `llms.txt` + AGENTS.md, SKILL.md, docs/cli.md, docs/command-api.md, docs/partii-runtime.md |
| `img/board.png`, `img/hero.png` | copied from `bench-results/blender-568f752/` and `docs/img/` |
| `robots.txt` | allows all |

## Build

```sh
scripts/build-site.sh          # regenerate pages, llms-full.txt, assets, inline CSS
scripts/build-site.sh --check  # the same, then fail if site/ changed (for CI)
```

Needs only `node` (18 or newer). The shared stylesheet is
`scripts/site/site.css`; the Markdown converter is `scripts/site/md2html.mjs`
(links to other repo files become GitHub URLs).

When the docs change, run the build and commit `site/`. When a new benchmark
board lands, update the numbers and the board path in `index.html` and the
`board=` line in `scripts/build-site.sh`; every number on the page comes from
that board's `board.md` and `footprint.md`. When the CLI changes its output,
re-run the quick-start session and paste the new output.

## Deploy

Upload the `site/` folder as it is to any static host (Cloudflare Pages,
GitHub Pages, S3, nginx). No build step runs on the host.
