# Handoff: tex-bake track (CPU texture baking)

Brief: /home/k2/k2-agents/modelii/.worktrees/parity-track-brief.md. Worktree: /home/k2/k2-agents/modelii/meshforge-wt-tex-bake. Private target dir: /home/k2/k2-agents/modelii/meshforge-target-tex-bake (keep < 3 GB; `rm -rf $CARGO_TARGET_DIR/*/incremental` after builds; delete at track end). Gate scripts: /home/k2/k2-agents/modelii/.worktrees/tex-bake/{gate.sh,gate2.sh,gate3.sh,gate-func.sh} (run as `bash -c "$(cat run.sh)"` with `export WANT=<sha>` prepended; stdout > gate.log, stderr > boat.err; never re-use a gate.log path while an old run's shell may still append to it). Logs: /home/k2/k2-agents/modelii/bench-runs/<track>-<sha7>/.

## Branches (all pushed to origin)
- `tex-bake` = fbf59359b95d342279a2381adbba959493e10177 (on main f76c61cd): slices 1-3 (bake_ao, bake_normal + height, bake_curvature, bake_thickness) + review fixes (memory/PNG budgets before baking, 4-ch normal buffer, encode_png Result + IDAT split, metrics length checks, small_bake for all bake_* in command_batch fuzz, 1-vs-8-thread determinism test, docs) + thickness board row "no_blender_equivalent" (compare.py excludes it from the geomean). Gate fbf5935: GATE fail=0. In re-review.
- `tex-bake-lightmap` = 9f9a6343 (on fbf5935 + merge of parity-uv faaf5d88): slice 4 bake_lightmap (sun/point/emissive, bounces, uv1, light[] schema type, room bench row + sweep in cases-bake.json) + footprint jitter (latest commit, NOT yet re-measured). Rebase when parity-uv lands in main.
- `bake-bvh4` = 9144f0f (on tex-bake-lightmap): bake/bvh4.rs (QBVH collapsed from weights::bvh SAH tree, SoA boxes, 4-tri packets, near-first ordered any/closest), used by all bakes; perf probes `cargo test --profile loop -p meshforge --lib bvh4::perf -- --ignored --nocapture`.

## Measured (boat xlarge, 4 threads, paired per row)
Gate 32e91d3 (slices 1-3): AO 1k 1.39/1.51x (mem 27 vs 244 MB; PSNR vs Blender 4096-spp ref 35.48 vs 35.25; refs agree 58.9 dB); AO 2k 1.25x; normal tangent 1.95/1.51x (0.44° mean, p95 1.94°); normal object 1.20/1.48x; curvature 15-17x (corr 0.9994 vs 0.9881); thickness 0.44/0.29x (no Blender equivalent). Matched quality AO: ours 64spp 7.84 s vs Blender 64spp 11.59 s.
Lightmap (b9bd9ff): 1.08x, mem 32 vs 245 MB; our map 1.8% brighter uniformly; refs agree only 13.2 dB: per-texel differences at hard shadow edges / near point light (texel centre vs Blender's area jitter) -> jitter implemented in 9f9a6343, re-measure pending. Tile layout verified identical (orientation test).
BVH4 A/B (7f790c5 vs 9f9a634): AO ~1.1-1.25x, thickness ~1.07x, lightmap ~1.14x, normal ~12% SLOWER (2M-tri build 1.1 s single-thread + collapse 0.1 s dominates). Probe 9144f0f single-thread: torus any 0.52->0.91 Mrays/s, closest 0.48->0.91; terrain2M AO 0.37->0.56.

## Decisions from the coordinator
- Thickness: library + docs stay; board row reported separately, not in geomean (done).
- Speed is the main job: target >= 5x on AO and normal at matched quality.
- Order: (1) parallel BVH build (fixes normal regression), (2) AVX2 path, (3) lightmap re-measure (sweep with gate3.sh-style script).
- Denoise: build an opt-in deterministic edge-aware `denoise` option, default off. Board keeps the raw default row as the speed claim; add a separate clearly labelled row "denoised, matched PSNR vs Blender's converged reference".
- Boolean random_transforms proptest failure: separate track, ignore.
- Cycles (Apache-2.0) may be read as a reference; rest of Blender never. Copied code needs its header + NOTICE (none copied so far). Light unit notes from Cycles scene/light.cpp: point radius 0 -> intensity P/(4π); sun angle 0 -> irradiance = strength. Bake DIFFUSE color-off = irradiance/π.

## Next steps
1. Parallel build: weights::bvh build_with parallelises only above PAR_MIN = 32768 triangles at the top splits (rayon); profile the 2M build (binning per level is sequential?). Options: parallel binning, fewer bins at the top, or build the QBVH directly. Also avoid copying pos/tris in normal.rs.
2. AVX2: runtime-detected 8-wide (is_x86_feature_detected) or BVH8; keep results identical to the scalar path (determinism test across thread counts; any-hit answers equal).
3. Lightmap re-measure: run the room sweep (cases-bake.json bake_lightmap_room_1k_s*/ref) at tex-bake-lightmap head; check refs-agree and the 1.8% offset (candidates: Blender point-light energy conversion, Diffuse BSDF).
4. Classroom scene row (CC0 classroom.zip: Blender exports to glb untimed at bench time; lights). Not started.
5. Denoise option as above.
