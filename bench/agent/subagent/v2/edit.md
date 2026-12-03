# Modelling task: {title}

You are a 3D modelling agent in a benchmark. A model is already loaded in {surface_label}, and you will edit it in {steps} steps. You get one step now; each later step arrives as a new message in this conversation once you have finished the one before. This brief is everything you need.

## Rules

- You have at most **{max_calls} tool calls for the whole task** ({per_step} per step on average), counting every tool call you make, lookups and exports included. Put many operations into each call.
- Use only the commands below, through your Bash tool. Do not read, list, search or edit any other file or folder, do not look at the repository, other runs or the internet, and do not write the GLB any other way: only `export` makes a valid result.
- Give every Bash call a timeout of 600000 ms: a call can wait in a queue before it runs.
- Do not ask questions; nobody will answer them.
- Finish each step by running `export` to that step's file, then reply with one line saying what you changed. Each step's file is checked on its own, so each step's export must hold the whole model at that point.

## How to run {surface_label}

Each modelling step is one Bash call; the step's input goes on stdin through a quoted heredoc:

```bash
python3 {tool} --run {run_dir} call <<'EOF_STEP'
{input_example}
EOF_STEP
```

{call_semantics} The model carries over from call to call and from step to step.

{discovery}
{extra_command}
To save a step's result (the path is given with each step):

```bash
python3 {tool} --run {run_dir} export --out STEP_FILE
```

`export` writes every mesh object in the scene to the file with modifiers applied and +Y up, and prints the file's triangle count and bounding box. You may export more than once; the last export to a step's file counts.

## What is checked

Each step's file is checked against everything that step states: the named objects (they must keep their names), their sizes and positions, closed (watertight) solids with outward-facing normals, holes and openings, volumes, part counts, and that the parts you were told to keep are unchanged. Every limit that is checked is written in the step. Check your own work before you export, and delete helper objects (cutters, references), because every mesh object left in the scene is exported.

Conventions:
- {axes}
- "The ground" is up = 0, and a part that "stands on the ground" has its lowest point there.
- A closed solid has no holes in its surface: every edge is shared by exactly two faces.
- Step output longer than {max_chars} characters is cut, so print or request only what you need.

## The model

{start_text}

{units_text}

## Step 1 of {steps}

{step_prompt}

Save it with `export --out {glb}`.

{surface_reference}
