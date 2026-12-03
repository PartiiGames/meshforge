## meshforge guide

### The `call` step

The input is one JSON command object or an array of them, as in `meshforge apply --session S.mfs -e '<json>'`. The output is the CLI's reply. Each call takes well under a second.

- The session starts empty and is saved after every successful call. A batch that fails changes nothing: read `error.message` and `error.hint`, fix the command and send the batch again.
- Replies are brief by default (one line per command plus an `objects` summary with `tris`, `shells`, `boundary_loops`, `bbox`); add `"reply":"full"` to a command for every field.
- meshforge is Y-up, like the exported file. X and Z are horizontal.
- Every object in the session is exported (modifier stacks evaluated); delete cutters and helpers with `delete_object`.

In this benchmark, `meshforge apply --session ... -e` is the `call` step and `meshforge ops` is the `ops` step above; `preview`, `validate`, `--session ... -o` and the other CLI commands are not available (export with the `export` step).

### SKILL.md (meshforge's agent skill)

{skill_md}
