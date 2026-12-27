# meshforge-cli

The `meshforge` command-line tool: model, edit, auto-rig and preview 3D meshes from the shell with the same JSON commands as the [meshforge](https://crates.io/crates/meshforge) library. Pure Rust, CPU only, no C toolchain needed.

```sh
cargo install meshforge-cli
meshforge apply -e '[{"op":"create_primitive","kind":"cube","name":"crate"},{"op":"bevel","object":"crate","select":{"sharper_than_deg":30},"width":0.05,"segments":3}]' -o crate.glb
meshforge preview crate.glb -o crate.png      # front, side, top and iso views in one PNG
meshforge info crate.glb --text
meshforge ops --text                          # every op name; add OP names for their fields (short; --long: in full)
```

Subcommands: `apply` (run JSON commands; `--session file.mfs` keeps state between calls), `preview` (CPU-rendered PNG contact sheet, textures included), `make` (one JSON recipe to a finished model with a far version, a picture and a check), `check` (is a model ready for a game?), `info`, `validate`, `ops`, `weights` (automatic skin weights), `transfer` (weight transfer). `apply`, `info`, `validate` and `ops` print one JSON object on stdout; exit codes are 0 ok, 1 command error, 2 usage error, and 3 from `make` and `check` when a check failed.

Cargo features: `parallel` (default; multithreaded kernels via rayon) and `experimental` (default; hidden `face-corner-metrics` and `hair-*` subcommands of one character pipeline, not part of the stable CLI). `cargo install meshforge-cli --no-default-features` gives a single-threaded build without them.

Guide: [docs/cli.md](https://github.com/PartiiGames/meshforge/blob/main/docs/cli.md). For agents: [AGENTS.md](https://github.com/PartiiGames/meshforge/blob/main/AGENTS.md). Licence: MIT OR Apache-2.0.
