## meshforge reference

### The `call` step

The input is meshforge JSON command API text: one command object, or an array of command objects applied in order. The output is the API's JSON reply, unchanged. Each call takes well under a second.

- The session starts empty. It is saved after every successful call, with names, ids, selections, modifiers and undo history.
- A call whose batch fails changes nothing: the session stays as it was before the call. Read `error.message` and `error.hint`, fix the failing command and send the batch again (`results` shows what the commands before `failed_index` returned).
- meshforge is Y-up, so its up axis is the exported up axis. X and Z are horizontal.
- Every object in the session is exported (modifier stacks evaluated); delete cutters and helpers with `delete_object`.
- `{"op":"query","object":"NAME","include":["counts","bbox","validate"]}` measures an object: `counts.shells` (closed parts), `counts.boundary_loops` (0 means closed), `counts.triangles` and the bbox. `{"op":"query"}` lists every object.

### Command API

{command_api}
