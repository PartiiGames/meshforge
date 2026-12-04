# Goal 5b: agent benchmark, meshforge vs headless Blender (final)

Status: closed as **parity met**. The 2x token target was not reached on this task set and is not
reachable with these tasks. Token work ends after round 4 of the cuts; no run 6.

## Method

- **Agent:** fresh Claude subagents (general-purpose, claude-opus-5-5). No API spend.
- **Surfaces, both driven by the same `tool.py`:**
  - meshforge: JSON command batches through `meshforge apply --session`, plus `meshforge ops` lookups and the `weights` CLI step.
  - Blender 5.0.1: Python scripts in `blender -b` on a persistent scene.
- **Calls and checks:** each `call` is one tool call; lookups count toward the same call limit. Results are scored by `collect.py` and `score.py`, the same code for both surfaces.
- **Tokens:** the completion notice's `subagent_tokens` is the cumulative context size of the run. A run's tokens are its last turn's notice.
- **Net tokens:** the run's tokens minus control runs (agents that only reply "ok"), with the same number of turns (1, 2 or 3).
- **Tool uses:** counted from the `tool.py` log (`calls.jsonl`). The notices' own tool-use counts are not reliable across resumed turns.
- **Seeds and batching:** one seed per task and surface, launched in batches of at most 8 agents.
- **Gate:** pass rate no worse than Blender, and at least 2x fewer tokens per passed task.

## Task sets

- **One-call set (runs 2, 2 after, 4, 5): 16 tasks.**
  - 6 mechanical parts: box with lid, filleted bracket, flanged pipe, hex nut, plate with 4 holes, stepped shaft.
  - 10 game props: barrel, chair, fence, house, lamp post, potion bottle, shield, sword, table, tree.
  - One brief per task, 12 tool calls allowed.
- **Multi-step set (runs 3, 3 after, 4, 5): 11 tasks, 29 steps.**
  - Box/lid, bracket, cabinet, chair, fence, house, mug, pipe, robot arm (re-rig with automatic weights), sword, table.
  - Each task starts from a deterministic synthetic .glb. Later steps arrive as new messages in the same conversation.
  - 8 tool calls per step on average.
- **Content:** all synthetic, nothing body-related, all ages.

## Results

| Run | meshforge build | Set | Pass mf / Bl | Tokens per passed task mf / Bl | Ratio | Net per passed task mf / Bl | Net ratio |
|---|---|---|---|---|---|---|---|
| 2 | b68f5ab | one-call | 15/16, 16/16 | 49,083 / 41,048 | 1.20 | 13,686 / 7,864 | 1.74 |
| 3 before | b68f5ab | multi-step | 11/11, 11/11 | 49,990 / 45,282 | 1.10 | 16,260 / 11,552 | 1.41 |
| 2 after | b4dd8f0 | one-call | 15/16, 16/16 | 47,058 / 41,391 | 1.14 | 8,000 / 4,774 | 1.68 |
| 3 after | b4dd8f0 | multi-step | 11/11, 11/11 | 48,120 / 45,962 | 1.05 | 10,877 / 8,719 | 1.25 |
| 4 | 48c4a1e | one-call | 16/16, 16/16 | 43,396 / 42,189 | 1.03 | 6,112 / 4,905 | 1.25 |
| 4 | 48c4a1e | multi-step | 11/11, 11/11 | 48,665 / 46,949 | 1.04 | 10,813 / 9,097 | 1.19 |
| 5 | a148581 | one-call | 16/16, 16/16 | 43,350 / 42,043 | 1.03 | 6,041 / 4,734 | 1.28 |
| 5 | a148581 | multi-step | 11/11, 11/11 | 48,104 / 47,084 | 1.02 | 10,178 / 9,159 | 1.11 |

A ratio above 1 means meshforge used more tokens. Run 1 (the original kit) was 16/16 on both surfaces, at 1.04 total and 1.13 net.

**Failed calls (meshforge / Blender):**

| Run | One-call | Multi-step |
|---|---|---|
| 2 / 3 before | 0 / 0 | 11 / 0 |
| 2 after / 3 after | 15 / 0 | 11 / 0 |
| 4 | 1 / 1 | 1 / 0 |
| 5 | 1 / 0 | 0 / 0 |

**meshforge pass failures:**
- **Run 2, sword:** depth 0.09 m against 0.08, a limit not yet stated in the task text at the time.
- **Run 2 after, house:** 4 parts against at least 5, a parts count not stated in the task text. Both limits were stated from 11f2a67 on, after which there were no failures.

## What changed each round

1. **Run 2 before (b68f5ab).** meshforge replies were full, and agents looked ops up often:
   - 27 lookups on the multi-step set, 88.7k reply characters;
   - 36 lookups on the one-call set.
2. **Round 1, agent-tokens (b4dd8f0).**
   - `meshforge ops` gives a short index of names, takes several names, and has `--sig` and `--all`.
   - Brief replies leave out lines that only echo the request.
   - SKILL.md gained a "Common ops" block.
   - Also: cube `size:[x,y,z]`; transform on an empty selection moves the whole object; `query` returns volume, area and closed.
   - Lookups fell to 4 and 0. A new failure appeared: `query include ["closed"]` (25 of 26 failed calls), because SKILL.md read as if `closed` were an include value.
3. **Round 2 (48c4a1e).**
   - `closed` and `valid` accepted as query includes.
   - Slim errors, and a failed batch now returns only the failure.
   - Rounding (bbox outward, query to 7 digits); replies list only changed objects; trimmed SKILL.md.
   - Failed calls fell to 1 per line.
4. **Round 3 and the bevel clamp (a148581).**
   - Leaner query: bbox only when it isn't already in `objects`, counts without edges.
   - Several op names give signatures by default (`--long` for full).
   - The selector hint carries the corrected command; SKILL.md has a `select` example.
   - Bevel clamp worked out per cluster, and bevel replies give `"edges": N`.
   - In run 5 the ms_bracket agent never tried `bevel`; it used a boolean cut instead.
5. **Harness and task changes, same on both surfaces.**
   - `tool.py ops` passes the new flags through.
   - meshforge guide lines made stale by each new SKILL.md were removed.
   - From 11f2a67, every checked limit is stated in the task text.

## Where meshforge still spends more (run 5)

- **Brief:** about 2.3k bytes longer than Blender's (SKILL.md plus the guide), roughly half the remaining gap.
- **Replies:** 590 characters per call against 270 on multi-step, and 703 against 170 on one-call. Most of it is per-object `query` results and the `objects` summary.
- **Calls per run:** 3.09 against 2.64 on multi-step, and 1.38 against 1.00 on one-call. The causes:
  - verification queries made in a separate call after the build;
  - 4 op lookups (`pipe`/`sweep`, and bevel with an edge selection);
  - one revolve profile that repeated its first point.
- **What meshforge sends:** fewer characters per call than Blender on both sets: 441 against 1,127, and 865 against 1,510.

## Fairness notes

- **Blender in the same session:** Blender was re-run in every session (2 after, 3 after, 4, 5), so every ratio compares runs from the same session. Compare the ratios, not the raw tokens across runs.
- **Identical Blender briefs:** every Blender brief, follow-up step message and control brief was checked byte for byte against the previous run. Only the meshforge parts changed:
  - its discovery text;
  - its guide;
  - the SKILL.md from the meshforge commit under test.
  - Exception: in run 2 after, the 10 prop tasks' Blender briefs differ by the stated size limits, a task-text change made on both surfaces.
- **"Checked limits" on both surfaces (from 11f2a67):**
  - Every checked property of every task and step is stated in the task text, generated from the score rules (`agentbench/limits.py`): parts count, closed, through-holes, size, volume, ground, centre, cross-sections, ranges, test points and skin rules.
  - The checks themselves were not changed (verified field by field). Dry runs passed 29/29 steps on both surfaces after each change.
- **cat-the-brief (from run 3 after):**
  - Every run, controls included, got a one-line prompt telling it to `cat` its brief file. Follow-up steps were sent verbatim with SendMessage.
  - This adds a fixed cost of about 3.4k tokens (1-turn control: 33.2k before, 36.6k after), the same on both surfaces and netted out by the controls.
- **Robot arm:** a blank line was added before the weights hint in its brief, on both surfaces, matching what the "before" agents were sent by hand.
- **Shared rules:** same task text, same start .glb, same call limits, same scorer, same model.

## Conclusion

- **Pass rate:** meshforge reached parity, 100% on both sets in runs 4 and 5.
- **Tokens:** within 2-3% of headless Blender per passed task, down from 10-20% more at the start. Net task tokens (above the fixed agent cost) are 1.11x Blender on multi-step and 1.28x on one-call.
- **Why 2x is not reachable here:** the fixed agent and brief cost (about 37k tokens) dominates every run. On these tasks a capable agent already builds each model in 1-3 Blender scripts, so the reachable gap is a few thousand tokens per task, not a factor of two.
- **Remaining cuts** (shorter brief, scene-wide verification query, `pipe` in Common ops) would narrow the net gap, but would not change the total ratio by more than a few percent.

## Where things are

- **Harness:** `meshforge-wt-agentbench/bench/agent`, local branch `agent-bench`.
- **Run data** (briefs, runs, turns, usage, `collected/summary.md`, `PLAN.md`) under `agentbench/`:
  - `run2`, `run2after`, `run4one`, `run5one`;
  - `run3`, `run3after`, `run4ms`, `run5ms`.
- **Binaries:** `agentbench/bin/meshforge-<sha>`, built on boat.
- **Blender:** `agentbench/blender-5.0.1-linux-x64`.
