# Converged bake references (not in the repo)

The lightmap rows (`bake_lightmap_room_1k*` in `cases.json` and `cases-bake.json`, `bake_lightmap_classroom_1k_s*` in `cases-scene.json`) are judged against 16384-path references. The files are about 13 MB each, so they are not committed. This folder holds their SHA-256 sums (`SHA256SUMS`, of the raw `.f32` files) and the command that rebuilds them.

| file | case | side | paths | seed |
|---|---|---|---|---|
| `blender/bake_lightmap_room_1k_ref16k.f32` | `bake_lightmap_room_1k_ref16k` | Blender 5.0.1 (Cycles, CPU) | 16384 | 1 |
| `meshforge/bake_lightmap_room_1k_ref16k.f32` | `bake_lightmap_room_1k_ref16k` | meshforge | 16384 | 1 |
| `blender/bake_lightmap_room_1k_ref16k_s2.f32` | `bake_lightmap_room_1k_ref16k_s2` | Blender 5.0.1 | 16384 | 2 |
| `meshforge/bake_lightmap_room_1k_ref16k_s2.f32` | `bake_lightmap_room_1k_ref16k_s2` | meshforge | 16384 | 2 |
| `blender/bake_lightmap_classroom_1k_ref16k.f32` | `bake_lightmap_classroom_1k_ref16k` (`cases-scene.json`) | Blender 5.0.1 | 16384 | 1 |
| `meshforge/bake_lightmap_classroom_1k_ref16k.f32` | `bake_lightmap_classroom_1k_ref16k` | meshforge | 16384 | 1 |
| `blender/bake_lightmap_classroom_1k_ref16k_s2.f32` | `bake_lightmap_classroom_1k_ref16k_s2` | Blender 5.0.1 | 16384 | 2 |
| `meshforge/bake_lightmap_classroom_1k_ref16k_s2.f32` | `bake_lightmap_classroom_1k_ref16k_s2` | meshforge | 16384 | 2 |

Only the seed-1 pair is read when judging (`quality.reference_case`). The seed-2 pair measures how well the references agree with themselves.

The classroom files (scene and export pinned in `bench-blender/scenes.json`) were built at meshforge `27d25d6fd856cb771b269e3ab3056190df8b3bc7`, one 16-thread VM per seed, without the memory pass (`MESHFORGE_BENCH_MEM=0`): about 1.3 h (seed 1) to 2.8 h (seed 2) per seed for both sides. Under the scene metric (PSNR of min(value, 1) on interior texels) ours and Blender's agree 31.35 dB (cross-seed 31.34 / 31.35 dB), ours with itself 35.30 dB, Blender's with itself 30.15 dB; means within 0.08 %. Rebuild them like the room's below, with `BENCH_CASES=bench-blender/cases-scene.json` and the classroom case names.

The room files were built at meshforge `8427cacab8d7a52257ac6ef9fb7a7bf029e23c9e` with Blender 5.0.1 (linux-x64 official tarball, as `run_farm.sh --fetch-only` downloads it). The machine was a 16-thread x86-64 VM, and each case took about 1.5 h for both sides.

## Rebuild

From the repo root, at a commit whose `cases-bake.json` has these cases:

```sh
cargo build --release -p meshforge-bench --bins
export KEEP_MESHES=1 BENCH_CASES=bench-blender/cases-bake.json
for c in bake_lightmap_room_1k_ref16k bake_lightmap_room_1k_ref16k_s2; do
  bench-blender/run_farm.sh --threads "$(nproc)" --case "$c" --out-dir "out/$c"
done
mkdir -p refs/blender refs/meshforge
for s in blender meshforge; do cp out/*/meshes/$s/bake_lightmap_room_1k_ref16k*.f32 refs/$s/; done
(cd refs && sha256sum -c ../bench-blender/refs/SHA256SUMS)
export MESHFORGE_BENCH_REFS=$PWD/refs   # bench-quality reads refs/<side>/<case>.f32
```

These are reference cases (`"status": "reference"`), so they run only when named with `--case`. A full sweep never rebuilds them.

## If the sums differ

`bench-quality` hashes every reference it reads and compares the hash with this file. Every row judged against a reference whose sha differs makes **no claim**, raw rows included. compare.py prints the row as "(x, no claim: ref sha differs from refs/SHA256SUMS)" and adds a WARNING line. The same happens when `SHA256SUMS` cannot be read (for example with `--cases` outside the repo), because then nothing is verified. A reference read from `$MESHFORGE_BENCH_REFS` that this file does not list blocks the claim the same way ("no claim: ref from $MESHFORGE_BENCH_REFS not listed in refs/SHA256SUMS"); a reference made in the same run (the run's `meshes/<side>/`) may be unlisted. The board's footer names every row held out for an unverified reference.

meshforge's bakes are deterministic at any thread count, so ours should match bit for bit at the same commit. Cycles' output can differ by CPU or Blender build, and a later sampler change would change ours.

Rebuilt references are fine once their new sums are committed here. Before committing, check that the rebuilt pair still agrees at 30 dB or more ("refs agree" in `bench-quality`'s summary).

## If the references are missing

`bench-quality` looks for a reference in the run's `meshes/<side>/` first, then in `$MESHFORGE_BENCH_REFS/<side>/`. If neither has it, the row is "unjudged (no reference)", and the notes name the missing file and point here. There is no fallback to the old 4096-path references (`bake_lightmap_room_1k_ref`).
