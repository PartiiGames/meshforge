# Agent benchmark (goal 5b): tokens per passed task, meshforge vs Blender

Two tool surfaces, the same tasks, the same agents: fresh Claude subagents drive either
meshforge's JSON command API or headless Blender (bpy), and we measure pass rate and
tokens per passed task. The subagents are launched by a person or a manager agent;
their token usage comes from each subagent run's reported usage. This kit makes no API
calls of its own.

Blender is GPL: it is only run as an external program (`blender -b`); none of its code
is read, copied or committed. The kit is Python 3 standard library only (no new
dependencies).

## Layout

| path | what |
|---|---|
| `tasks/*.json` | 16 tasks: 6 hard-surface parts with exact dimensions (mm) and 10 game props (m). Each has the `prompt` the agent sees and the `score` rules. |
| `agentbench/score.py`, `geom.py`, `glb.py` | the scorer: reads the GLB (node transforms applied), welds per mesh primitive, checks closed/outward parts, genus (through-holes), volume, bbox, sections, part count, ground contact, triangle budget. Same code for both surfaces. |
| `subagent/common.md`, `meshforge.md`, `blender.md` | brief templates: shared rules/commands/task, then the surface reference. meshforge's is `docs/command-api.md` (minus import/export, UV and limits sections); Blender's is a bpy modelling reference written for this benchmark at comparable depth (about 33 k vs 28 k characters). |
| `subagent/tool.py` | the one command an agent uses: `tool.py --run RUN call` (input on stdin) and `tool.py --run RUN export --out X.glb`. Enforces 12 calls, logs every call, writes an export receipt. |
| `agentbench/surfaces.py` | meshforge (local CLI with a `.mfs` session), Blender local, and Blender on the farm (one `k2 compute run` job per call, scene kept in the `agentbench` job cache). |
| `make_plan.py` | creates run dirs, briefs, GLB targets, a manifest to fill in and PLAN.md. |
| `collect.py` | scores runs from a manifest, renders props (4 views, meshforge CPU renderer, blind file names) and writes `runs.jsonl`, `summary.json`, `summary.md`. |
| `selftest.py` | model-free end-to-end test: scripted replays drive `tool.py` on both surfaces (2 tasks pass, 1 fails on purpose), `collect.py` scores them, the Blender reference's own examples are run. |
| `farm/setup.sh` | farm job: builds the meshforge CLI (artifact), installs Blender 5.0.1 into the job cache (sha256-verified), runs the unit tests and the self-test. |
| `tests/` | scorer, spec, GLB, summary and brief unit tests (`python3 -m unittest discover -s bench/agent/tests`). |

## Fairness

- Same task text, the same rules block, the same two commands and the same output limit (8000 characters per step) on both surfaces; only the reference section differs.
- Same limit: 12 tool calls in total (the agent's own count, reported with its usage; `tool.py` also refuses a 13th `call`). Same model for every run of a comparison.
- State persists and a failed step changes nothing on both surfaces (meshforge batches are atomic; Blender scenes are saved only after a script finishes cleanly).
- The harness exports and scores; the agent cannot write the GLB itself (the receipt's sha256 must match).
- Wall time differs (meshforge runs locally in milliseconds; a farm Blender call is a job), but the metric is tokens.

## Metrics

Per model and surface: pass@1 (mean over tasks of passes/seeds), pass@3 (unbiased
estimator, needs 3 seeds per task), tokens per passed task (all tokens of the group
divided by passed runs, so failures cost), mean tokens of passed runs, and the
meshforge / Blender ratios.

## Setup (once)

```sh
git push origin agent-bench
k2 compute run --no-source --avoid z13flow --cache agentbench --cpus 4 --mem 8G \
  --needs "rust@1.100.1+target:wasm32-unknown-unknown+target:wasm32-wasip1" --stall-timeout off \
  --artifact meshforge/out/meshforge --artifact meshforge/out/selftest.log --detach -- \
  bash -c 'set -o pipefail; git clone -q --depth 1 -b agent-bench https://github.com/PartiiGames/meshforge && cd meshforge && bash bench/agent/farm/setup.sh'
k2 compute fetch <job> --out ~/k2-agents/modelii/agentbench/bin   # gets the meshforge binary
grep -E 'FAILED|panicked|SELFTEST' <selftest.log>                   # must say SELFTEST OK
```

The node that ran setup holds the `agentbench` cache (Blender + run scenes); farm
Blender calls use `--cache-required` and go to that node.

## Dry run (2 tasks x 2 surfaces x 1 seed)

```sh
python3 bench/agent/make_plan.py --root ~/k2-agents/modelii/agentbench/dry1 \
  --tasks part_plate_4holes,prop_chair --seeds 1 \
  --meshforge-bin ~/k2-agents/modelii/agentbench/bin/meshforge --blender-exec farm
```

Then launch the four briefs listed in `dry1/PLAN.md`, each as a fresh general-purpose
subagent whose whole prompt is the brief file. When each finishes, copy its reported
total tokens and tool uses into `manifest.todo.jsonl`, save it as `manifest.jsonl` and run
the `collect.py` line from PLAN.md.

## Full set

Same, with all 16 tasks and `--seeds 3` (96 runs per model). With local Blender
(`--blender-exec local --blender-bin PATH`) runs are much faster; with farm Blender every
call is a farm job and waits for that node's queue.
