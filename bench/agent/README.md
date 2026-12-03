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

## Multi-step edit tasks (run 3) and the fairness rules

`tasks_ms/` holds 11 edit tasks (29 steps), written by `tasks_ms/build_tasks.py`. Each starts
from a synthetic model built in pure Python by `agentbench/starts.py` (`python3 -m
agentbench.starts DIR`; deterministic bytes, CC0-style synthetic shapes, nothing body-related)
and has 2-3 successive edits. Each step's GLB is checked on its own (`collect.py` passes a run
only when every step passes). Rules beyond the one-call set: `nodes` (per named object, case
ignored, Blender's `.001` suffix ignored, `absent`), `ranges` (bbox size/min/max/centre per
axis), `inside_points` / `outside_points` (ray-parity point-in-solid), `section_max` /
`section_min`, `skin` (all meshes skinned, weights sum to 1, dominant joint per region).

FAIRNESS (both surfaces, every multi-step run):
1. Same text: the start description, units/tolerance text and every step prompt are the same
   strings on both surfaces (`prompts.brief_edit`; the follow-up messages are byte-identical).
   The only per-surface parts are the tool reference (SKILL.md + `meshforge ops`, or the short
   Blender guide + Python introspection, as in run 2), one axis line (meshforge uses the file's
   +Y-up axes directly; Blender is told that a task point (x, y, z) is (x, -z, y)), and, for
   rigging tasks only, a one-line pointer to the surface's own automatic-weights command
   (`tool.py weights`, which runs the `meshforge weights` CLI, or Blender's
   `parent_set(type='ARMATURE_AUTO')`).
2. Same starting file: `make_plan.py` writes `starts/<task>.glb` once; `tool.py init --start`
   loads it before the agent starts: meshforge `apply --in START --session` (node names kept),
   Blender's bundled glTF importer then save as the scene (`blender/import_start.py`; the
   importer's extra bone-shape meshes are removed so the scene holds exactly the file's meshes
   and armature). Its sha256 is in run.json and the manifest; collect fails a run whose start
   differs.
3. Same step protocol: step 1 is the first prompt of a fresh subagent; each later step is sent
   to the SAME subagent (continued conversation) after it finished the step before. The model
   state persists between steps on both surfaces (meshforge session / saved .blend). No surface
   gets a fresh call per step.
4. Same limits: 8 tool calls per step, counted over the whole run (`max_calls` = 8 x steps;
   `ops` lookups and `weights` count as calls on meshforge, as introspection calls do on
   Blender). Every check's limit is stated in the step text; exact numbers have a stated
   minimum tolerance (2 mm / 0.2 mm, volumes 1%).
5. Tokens: a run's tokens are the whole conversation's; it is netted against control runs
   with the same number of turns (`--control-turns 2,3`). Record each turn's reported number
   in `turn_tokens`; if the last turn's number is cumulative it is the run's total, else the
   sum (check with the controls before the run and write down which).
6. Same checks: hand-made solutions on both surfaces (`tasks_ms/solutions/`) pass every step
   (`tasks_ms/dryrun.py --surface meshforge|blender`), and every unedited start fails step 1.
   Checks are not changed to favour a surface; a check found wrong is reported, then fixed for
   both.
