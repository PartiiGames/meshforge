#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Set up one goal-5 agent run: a run folder with the `mf` wrapper and the agent's brief.

usage: make_run.py ASSET --root ROOT --bin MESHFORGE [--max-calls 40]
Writes ROOT/runs/ASSET/{mf,brief.md}; prints the brief path. The brief is the same for
every asset except the request text, paths and brief_extra/ sections (--critique adds
brief_extra/critique.md; brief_extra/ASSET.md is added when it exists): SKILL.md plus the modelling parts of
docs/partii-runtime.md (what Lindii reads).
"""
import argparse, os, pathlib, re, stat

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parent.parent
# Sections of docs/partii-runtime.md that are about modelling (not loading, three.js, workers, budgets).
RUNTIME_SECTIONS = ["## The 10 commands you will use most", "## Checking what you made",
                    "### The new ops at a glance", "### Tags and edge selectors: name faces, not ids",
                    "### Example: a vase (revolve, tags, bevel by rule)", "### Example: a fence (pipe, array grid, sweep)",
                    "### Example: a sign (create_text, load_font, loft)",
                    "### Checkpoints: try an edit, keep it or go back"]
CUT_AT = {"### Example: a sign (create_text, load_font, loft)": "Your own font:"}


def runtime_parts():
    text = (REPO / "docs/partii-runtime.md").read_text()
    lines = text.splitlines()
    heads = [i for i, l in enumerate(lines) if l.startswith("#")]
    out = []
    for want in RUNTIME_SECTIONS:
        i = lines.index(want)
        nxt = next((h for h in heads if h > i), len(lines))
        body = "\n".join(lines[i:nxt]).rstrip()
        if want in CUT_AT:
            body = body.split(CUT_AT[want])[0].rstrip()
        out.append(body.replace("## ", "#### ", 1) if body.startswith("## ") else body.replace("### ", "#### ", 1))
    return "\n\n".join(out)


def skill():
    t = (REPO / "SKILL.md").read_text()
    t = re.sub(r"^---\n.*?\n---\n", "", t, flags=re.S).strip()
    t = re.sub(r"^# .*\n", "", t).replace(" More: AGENTS.md.", "")
    t = t.replace("`meshforge apply --session S.mfs -e '[<json>,...]'`", "`mf apply` (JSON on stdin)")
    t = t.replace("`meshforge ops OP1 OP2`", "`mf ops OP1 OP2`").replace("`meshforge ops`", "`mf ops`")
    t = t.replace("Files: `meshforge weights --help`.", "")
    return re.sub(r"^## ", "##### ", t, flags=re.M).strip()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("asset"); ap.add_argument("--root", required=True); ap.add_argument("--bin", required=True)
    ap.add_argument("--max-calls", type=int, default=40)
    ap.add_argument("--critique", action="store_true", help="add the required self-critique loop (pass 2 on)")
    a = ap.parse_args()
    run = pathlib.Path(a.root).resolve() / "runs" / a.asset
    run.mkdir(parents=True, exist_ok=True)
    mf = run / "mf"
    mf.write_text((HERE / "mf.in").read_text().replace("@RUN@", str(run)).replace("@BIN@", str(pathlib.Path(a.bin).resolve()))
                 .replace("@HARNESS@", str(HERE)))
    mf.chmod(mf.stat().st_mode | stat.S_IXUSR)
    prompt = (HERE / "prompts" / f"{a.asset}.txt").read_text().strip()
    brief = ((HERE / "brief.md.in").read_text().replace("@MF@", str(mf)).replace("@MAXCALLS@", str(a.max_calls))
             .replace("@PROMPT@", prompt).replace("@SKILL@", skill()).replace("@RUNTIME@", runtime_parts()))
    extras = (["critique"] if a.critique else []) + [a.asset]
    extra = "\n\n".join((HERE / "brief_extra" / f"{e}.md").read_text().strip() for e in extras
                         if (HERE / "brief_extra" / f"{e}.md").exists())
    brief = brief.replace("@EXTRA@", extra.replace("@MF@", str(mf)) + "\n\n" if extra else "")
    (run / "brief.md").write_text(brief)
    print(run / "brief.md")


if __name__ == "__main__":
    main()
