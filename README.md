# meshforge

**meshforge: modelling, rigging and mesh editing for Rust and the web.**

A code-first, CPU-only 3D modelling kernel in Rust, for native and wasm. Agents drive it through a small command API ("extrude these faces 0.2", "boolean", "unwrap", "rig to this skeleton"), and a three.js page previews every step.

Status: early development.

## Layout
- `crates/meshforge`: core (half-edge mesh, edit ops, export). No GPU.
- `crates/meshforge-wasm`: wasm-bindgen bindings.
- `crates/meshforge-cli`: the `meshforge` command-line tool (apply JSON commands, sessions, PNG previews, info/validate, weights); see `docs/cli.md`.
- `crates/meshforge-mcp`: `meshforge-mcp`, an MCP server over stdio so any MCP client (Claude Code, Claude Desktop, ...) can drive a session; see `docs/mcp.md`. Not published.
- `crates/meshforge-lab`: parameter hot-reload harness for the skin weights (edit a params JSON, get council metrics and renders in seconds); see `docs/lab.md`. Not published.
- `web/`: three.js preview page (`scripts/build-wasm.sh`, then serve `web/`).
- `docs/command-api.md`: the JSON command API agents use (`meshforge::command`).
- `docs/hair-coverage.md`: `meshforge hair-coverage`, bare scalp and holes of a hair-card bake as the council sheets show it.
- `benches/`: criterion benchmarks.
- `bench-blender/`: headless Blender comparison harness (our own scripts; Blender is run as an external program, none of its code is included).

## Clean-room rule
Blender is GPL. Contributors must not copy, port, or read-and-rewrite Blender source. Use papers and permissively licensed libraries, and record each licence in `NOTICE`.

## Licence
Dual-licensed under MIT or Apache-2.0, at your option.
