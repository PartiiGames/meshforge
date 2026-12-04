# Goal 5: assets from text, judged blind

Can an agent make game assets from a plain-words request with meshforge alone? Each asset is made
by a fresh agent and scored 1-10 by three blind judges; the goal is a median of 8 or more on all ten.

| file | what |
|---|---|
| `prompts/<asset>.txt` | the request, as a game designer would write it (10 assets) |
| `brief.md.in` | the agent's brief, the same for every asset: rules, the `mf` tool, the request, SKILL.md and the modelling parts of docs/partii-runtime.md (what Lindii reads) |
| `make_run.py` | `make_run.py ASSET --root ROOT --bin MESHFORGE`: run folder with the brief and `mf` |
| `mf.in` | the agent's CLI (`apply`, `preview`, `info`, `ops`, `export`) on one session; logs every call (input, reply, time) under the run folder |
| `check.py` | `check.py ROOT/runs/ASSET`: triangles vs budget, shells, open / inside-out / tiny shells, calls (glb.py, geom.py: GLB reader and shell analysis) |
| `render.py` | judges' pictures into anonymous folders (`sheet`, `hero`, `distance`, `wire` PNGs + `request.txt`); the id-to-asset key goes outside the judges' reach |
| `rubric.md`, `judge_prompt.py` | the judges' rubric and prompt (pictures and request only; no tool name, no agent reasoning) |
| `tally.py` | the results table: checks, the three scores, the median, the lowest judge's critique |

## A pass

1. `make_run.py` per asset; start one fresh agent per asset with "read ROOT/runs/ASSET/brief.md and follow it".
2. `check.py` per run, then `render.py --judge-root JDIR --key KEY` (KEY in a private folder).
3. Three fresh judges per asset, each given `judge_prompt.py JDIR/<id>`; save their JSON lines
   (`{"id", "judge", "answer"}`) privately, never in this repo.
4. `tally.py --root ROOT --key KEY --scores SCORES.jsonl [--agents AGENTS.jsonl]`.

Judges never see the run folders, the key, the agents' transcripts or each other's answers.
All content is for all ages; any figure is clothed and neutral.
