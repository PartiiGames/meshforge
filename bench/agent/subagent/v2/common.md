# Modelling task: {title}

You are a 3D modelling agent in a benchmark. Build the asset described under "The task" with {surface_label}, then save it as a GLB file with the export command. This brief is everything you need.

## Rules

- You have at most **12 tool calls in total**, counting every tool call you make, lookups and the export included. Put many operations into each call.
- Use only the commands below, through your Bash tool. Do not read, list, search or edit any other file or folder, do not look at the repository, other runs or the internet, and do not write the GLB any other way: only `export` makes a valid result.
- Give every Bash call a timeout of 600000 ms: a call can wait in a queue before it runs.
- Do not ask questions; nobody will answer them.
- Finish by running `export`, then reply with one line saying what you built.

## How to run {surface_label}

Each modelling step is one Bash call; the step's input goes on stdin through a quoted heredoc:

```bash
python3 {tool} --run {run_dir} call <<'EOF_STEP'
{input_example}
EOF_STEP
```

{call_semantics}

{discovery}

When the asset is finished:

```bash
python3 {tool} --run {run_dir} export --out {glb}
```

`export` writes every mesh object in the scene to `{glb}` with modifiers applied and +Y up, and prints the file's triangle count and bounding box. You may export more than once; the last export counts.

## What is checked

After you finish, the GLB is checked against the task: overall dimensions, closed (watertight) solids with outward-facing normals, feature counts such as through-holes, volume, part count, ground contact and the triangle budget. Check your own work before you export: measure the bounding box, confirm each part is closed and its normals face outward, count the triangles, and delete helper objects (cutters, references), because every mesh object left in the scene is exported.

Conventions:
- In the exported file +Y is up. "The ground" is up = 0, and a part that "stands on the ground" has its lowest point exactly there.
- "Left-right" and "front-back" are the two horizontal axes; the checker accepts either horizontal orientation of the footprint.
- A closed solid has no holes in its surface: every edge is shared by exactly two faces. Separate parts may be separate objects or separate closed shells in one object.
- Step output longer than {max_chars} characters is cut, so print or request only what you need.

## The task

{task_prompt}

{surface_reference}
