// Minimal Markdown -> HTML page converter for the meshforge site.
// Handles what the docs use: ATX headings, paragraphs, fenced code,
// pipe tables, nested * / - / 1. lists, `code`, **bold**, *em*, [links](..).
// No dependencies. Usage:
//   node md2html.mjs <in.md> <out.html> <title> <repo-relative path of in.md>
import { readFileSync, writeFileSync } from "node:fs";
import { posix as path } from "node:path";

const REPO = "https://github.com/PartiiGames/meshforge/blob/main/";
// docs that also exist as pages on the site
const LOCAL = {
  "docs/command-api.md": "commands.html",
  "docs/cli.md": "cli.html",
};

const [, , inFile, outFile, title, srcPath] = process.argv;
if (!outFile || !title || !srcPath) {
  console.error("usage: md2html.mjs in.md out.html title repo/path.md");
  process.exit(2);
}
const css = readFileSync(new URL("site.css", import.meta.url), "utf8").trim();
const md = readFileSync(inFile, "utf8").replace(/\r\n/g, "\n");

const esc = (s) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const attr = (s) => esc(s).replace(/"/g, "&quot;").replace(/'/g, "&#39;");
const slug = (s) =>
  s.toLowerCase().replace(/<[^>]+>/g, "").replace(/&[a-z]+;/g, "")
    .replace(/[^a-z0-9 _-]/g, "").trim().replace(/\s+/g, "-");

function href(url) {
  if (/^(https?:|mailto:|#)/.test(url)) return url;
  const [p, frag] = url.split("#");
  const resolved = path.normalize(path.join(path.dirname(srcPath), p));
  if (LOCAL[resolved]) return LOCAL[resolved] + (frag ? "#" + frag : "");
  return REPO + resolved + (frag ? "#" + frag : "");
}

function inline(text) {
  // code spans become placeholders first, so their contents stay literal
  // and bold/links may wrap them
  const codes = [];
  const t = text.replace(/(`+)([\s\S]*?[^`])\1(?!`)/g, (_, _f, c) => {
    codes.push("<code>" + esc(c.replace(/^ (.*) $/, "$1")) + "</code>");
    return "\u0000" + (codes.length - 1) + "\u0000";
  });
  return rich(t).replace(/\u0000(\d+)\u0000/g, (_, n) => codes[+n]);
}
function rich(s) {
  s = esc(s);
  s = s.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_, t, u) =>
    `<a href="${attr(href(u.replace(/&amp;/g, "&")))}">${t}</a>`);
  s = s.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  s = s.replace(/(^|[^*\w])\*([^*\s][^*]*?)\*(?!\w)/g, "$1<em>$2</em>");
  return s;
}

const lines = md.split("\n");
const html = [];
const toc = [];
let i = 0;
const isList = (l) => /^(\s*)([*-]|\d+\.)\s+/.exec(l);
const blockStart = (l) =>
  /^#{1,6}\s/.test(l) || /^```/.test(l) || /^\|/.test(l) || isList(l) ||
  /^\s*$/.test(l) || /^(---+|\*\*\*+)\s*$/.test(l);

function parseList(start) {
  // returns [html, nextIndex]
  const base = isList(lines[start])[1].length;
  const ordered = /\d/.test(isList(lines[start])[2]);
  const items = [];
  let j = start;
  while (j < lines.length) {
    const m = isList(lines[j]);
    if (!m || m[1].length !== base) break;
    const textIndent = m[0].length;
    const body = [lines[j].slice(textIndent)];
    j++;
    // continuation lines: indented deeper than base, or blank followed by indented
    while (j < lines.length) {
      const l = lines[j];
      if (/^\s*$/.test(l)) {
        const nx = lines[j + 1];
        if (nx !== undefined && /^\s+\S/.test(nx) &&
            nx.match(/^\s*/)[0].length > base) { body.push(""); j++; continue; }
        break;
      }
      const ind = l.match(/^\s*/)[0].length;
      if (ind > base) { body.push(l.slice(Math.min(ind, textIndent))); j++; continue; }
      if (!blockStart(l) && ind === 0 && base === 0) { body.push(l); j++; continue; }
      break;
    }
    items.push(body);
  }
  const tag = ordered ? "ol" : "ul";
  const inner = items.map((b) => "<li>" + renderBlocks(b, true) + "</li>").join("\n");
  return [`<${tag}>\n${inner}\n</${tag}>`, j];
}

function renderBlocks(blines, tight) {
  const saved = lines.slice();
  lines.length = 0; lines.push(...blines);
  const out = [];
  let k = 0;
  while (k < lines.length) k = block(k, out, tight);
  lines.length = 0; lines.push(...saved);
  return out.join("\n");
}

function block(k, out, tight) {
  const l = lines[k];
  if (/^\s*$/.test(l)) return k + 1;
  let m;
  if ((m = /^(#{1,6})\s+(.*?)\s*#*\s*$/.exec(l))) {
    const n = m[1].length, h = inline(m[2]), id = slug(h);
    if (n === 2 || n === 3) toc.push([n, id, h]);
    out.push(`<h${n} id="${id}">${h}</h${n}>`);
    return k + 1;
  }
  if ((m = /^(\s*)(```+)\s*(\S*)/.exec(l))) {
    const ind = m[1].length, fence = m[2];
    const code = [];
    k++;
    while (k < lines.length && !lines[k].trim().startsWith(fence)) {
      code.push(lines[k].slice(Math.min(ind, lines[k].match(/^\s*/)[0].length)));
      k++;
    }
    out.push(`<pre><code>${esc(code.join("\n"))}</code></pre>`);
    return k + 1;
  }
  if (/^(---+|\*\*\*+)\s*$/.test(l)) { out.push("<hr>"); return k + 1; }
  if (/^\|/.test(l) && k + 1 < lines.length && /^\|[\s:|-]+\|?\s*$/.test(lines[k + 1])) {
    const cells = (r) => {
      // split on | not inside backticks and not escaped
      const res = []; let cur = "", tick = false;
      const s = r.trim().replace(/^\|/, "").replace(/\|$/, "");
      for (let c = 0; c < s.length; c++) {
        const ch = s[c];
        if (ch === "\\" && s[c + 1] === "|") { cur += "|"; c++; continue; }
        if (ch === "`") tick = !tick;
        if (ch === "|" && !tick) { res.push(cur.trim()); cur = ""; continue; }
        cur += ch;
      }
      res.push(cur.trim());
      return res;
    };
    const align = cells(lines[k + 1]).map((c) =>
      c.endsWith(":") ? (c.startsWith(":") ? "center" : "right") : "");
    const head = cells(l);
    let t = "<div class=\"table\"><table>\n<thead><tr>" + head.map((c, x) =>
      `<th${align[x] ? ` class="${align[x]}"` : ""}>${inline(c)}</th>`).join("") + "</tr></thead>\n<tbody>\n";
    k += 2;
    while (k < lines.length && /^\|/.test(lines[k])) {
      t += "<tr>" + cells(lines[k]).map((c, x) =>
        `<td${align[x] ? ` class="${align[x]}"` : ""}>${inline(c)}</td>`).join("") + "</tr>\n";
      k++;
    }
    out.push(t + "</tbody></table></div>");
    return k;
  }
  if (isList(l)) {
    const [h, nk] = parseList(k);
    out.push(h);
    return nk;
  }
  // paragraph
  const para = [l.trim()];
  k++;
  while (k < lines.length && !blockStart(lines[k])) { para.push(lines[k].trim()); k++; }
  const body = inline(para.join("\n"));
  out.push(tight && out.length === 0 ? body : `<p>${body}</p>`);
  return k;
}

const body = renderBlocks(lines.slice(), false);
const nav = toc.filter(([n]) => n === 2 || n === 3)
  .map(([n, id, h]) => `<li class="l${n}"><a href="#${id}">${h}</a></li>`).join("\n");

const page = `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(title)} - meshforge</title>
<meta name="description" content="${esc(title)} for meshforge, a pure-Rust CPU 3D modelling kernel driven by JSON commands.">
<style id="css">${css}</style>
</head>
<body class="doc">
<header class="top"><a class="brand" href="./">meshforge</a>
<nav><a href="quickstart.html">Quick start</a> <a href="commands.html">Commands</a> <a href="cli.html">CLI</a> <a href="llms.txt">llms.txt</a> <a href="https://github.com/PartiiGames/meshforge">GitHub</a></nav></header>
<main>
<p class="gen"><strong>This reference documents main, which is ahead of the 0.4.0 release.</strong> Features marked "since 0.5.0" are not in 0.4.0 yet. Generated from <a href="${REPO}${srcPath}">${esc(srcPath)}</a>. The same text, as plain text for agents: <a href="llms-full.txt">llms-full.txt</a>.</p>
${toc.length > 6 ? `<details class="toc"><summary>Contents</summary><ul>\n${nav}\n</ul></details>` : ""}
${body}
</main>
<footer><p>meshforge is built with AI coding agents. MIT OR Apache-2.0. <a href="https://partii.games">made by Partii</a></p></footer>
</body>
</html>
`;
writeFileSync(outFile, page);
