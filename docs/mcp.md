# meshforge MCP server

`meshforge-mcp` lets any MCP client (Claude Code, Claude Desktop, or any
other client that speaks the Model Context Protocol) drive meshforge. It
holds one modelling session in memory and speaks JSON-RPC 2.0 over stdio:
one message per line on stdin, one reply per line on stdout, logs on
stderr. It is pure Rust, CPU only, with no SDK dependency (the protocol is
hand-rolled: `initialize`, `ping`, `tools/list`, `tools/call`,
`resources/list`, `resources/read`). Protocol versions 2025-11-25,
2025-06-18, 2025-03-26 and 2024-11-05 are accepted.

Build it with `cargo build --release -p meshforge-mcp`; the binary is
`target/release/meshforge-mcp`.

## Add it to a client

Claude Code:

```sh
claude mcp add meshforge -- /abs/path/to/meshforge-mcp
# for every project of this user:
claude mcp add --scope user meshforge -- /abs/path/to/meshforge-mcp
```

Or check a `.mcp.json` into a project (Claude Code reads it):

```json
{"mcpServers": {"meshforge": {"command": "/abs/path/to/meshforge-mcp", "args": []}}}
```

Claude Desktop, and most other clients, take the same `mcpServers` block
in their config file (Claude Desktop: `claude_desktop_config.json`).

Any other client: start the binary as a stdio server (command
`meshforge-mcp`, no arguments, no environment). Relative paths in `path`
arguments resolve against the server's working directory, so prefer
absolute paths, or set the client's working directory for the server.

## Tools

Four tools keep the tool list small: 2096 bytes, ~524 tokens (estimate:
bytes / 4). A test (`tools_list_fits_cap`) fails if it grows past
`TOOLS_LIST_CAP` (2410 bytes, the measurement plus 15%; crates/meshforge-mcp/src/lib.rs). Op docs are pulled on
demand with `inspect`, not sent up front.

| tool | arguments | returns |
|---|---|---|
| `apply` | `commands`: one command object or an array | the command API's JSON reply (`{"ok":true,"result":...}` / `"results"`) |
| `inspect` | none, `query` or `topic` | the session's objects and undo history; a query result; or docs |
| `preview` | `objects`, `views`, `size`, `wireframe`, `highlight_selection`, `cage` (all optional) | a PNG image plus a JSON line (size, triangles, visible back faces) |
| `export` | `path`, `format` (`glb`/`obj`), `objects` and `normals` (glb only) | file stats; without `path`, a resource link |

### apply

Runs commands of the JSON command API (docs/command-api.md) unchanged, the
same contract as `Session::apply_json`, the CLI and the wasm build. An array
runs in order and stops at the first failure; a failed command changes
nothing. Additions for a local server, as in `meshforge apply`:

* a command that needs `"object"` and leaves it out gets the session's only
  object, counting the ones the same batch creates (so
  `[create_primitive, bevel]` works without naming the object twice);
* `import_gltf` / `import_obj` take `"path"` (a local `.glb`, `.gltf` or
  `.obj`) instead of base64 `data`;
* `export_glb` with `"path"` writes the file and reports `glb_path`; without
  one, the base64 is elided from the reply (use the `export` tool).

A failure comes back with `isError: true` and the API's error object, with
a `hint` that says what to call instead.

```json
{"name":"apply","arguments":{"commands":[
  {"op":"create_primitive","kind":"cube","name":"box"},
  {"op":"bevel","select":{"all":true},"width":0.1,"segments":2}
]}}
```

### inspect

* no arguments: `{"op":"query"}` (every object and skeleton) plus
  `history` (`undo`, `redo` steps);
* `query`: the fields of the `query` op, e.g.
  `{"object":"box","include":["counts","bbox","faces"],"limit":20}`
  (`object` defaults to the only object);
* `topic`: docs, on demand: `ops` (every op with its fields, one line
  each), an op name (fields, ranges, defaults, prose and an example),
  `selector`, `modifiers`, `conventions` (ids, units, result fields) or
  `errors` (error codes).

### preview

Renders the CPU contact sheet `meshforge preview` draws (material colours,
export shading, depth cue). Defaults: every object, views front, side, top
and iso, 256 px tiles, so a 4-view sheet is about 512 x 512. `views` is a
comma list of `front`, `back`, `side`, `left`, `top`, `bottom`, `iso`;
`size` is the tile size (64 to 512).

### export

GLB has the modifier stacks applied and keeps skins and materials; OBJ keeps
quads and writes each object's own mesh (the cage). The format comes from
`format`, else the `path` extension, else GLB. With `path` the file is
written (missing directories are created). Without it the bytes are kept
in the server (the last 8 exports) as `meshforge://export/N.glb` and the
reply holds a `resource_link`; read it with `resources/read` (a base64
`blob`). Clients on protocol 2025-03-26 or older get the resource embedded
instead.

## Example session (raw JSON-RPC)

```text
-> {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"demo","version":"0"}}}
<- {"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{},"resources":{}},"serverInfo":{"name":"meshforge","version":"0.1.0"},"instructions":"..."}}
-> {"jsonrpc":"2.0","method":"notifications/initialized"}
-> {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"apply","arguments":{"commands":{"op":"create_primitive","kind":"cube","name":"box"}}}}
<- {"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"{\"ok\":true,\"result\":{\"op\":\"create_primitive\",...}}"}]}}
-> {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"export","arguments":{"path":"/tmp/box.glb"}}}
<- {"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"{\"format\":\"glb\",\"stats\":{...},\"bytes\":1684,\"path\":\"/tmp/box.glb\"}"}]}}
```

## Notes

* One server process is one session. State is not saved between runs;
  export (or keep a CLI `.mfs` session) for anything you want to keep.
* The server reads and writes the paths it is given, with the rights of the
  user who started it, like the CLI.
* `meshforge-mcp` depends on `meshforge-cli`'s library target (renderer,
  loaders, OBJ writer, op docs); both are `publish = false`.
