# Board top-up VMs A (bx_q4ftszpn) and B (bx_fgn3v46h), default: 4 vCPU AMD EPYC, 8 GB: meshforge d298a96c vs Blender 5.0.1

Method as on the 568f752 board ([README](../../README.md#benchmarks-against-blender), [bench-blender/README.md](../../bench-blender/README.md)) except the VM size: every `status: active` case of `bench-blender/cases.json` (81 cases), one `bench-blender/run_farm.sh --case` per row and round, Blender and meshforge back to back on the same VM, which side runs first alternating per round (odd rounds Blender first), 4 threads each side, peak memory from the untimed memory pass in a fresh process per op on each side. Each row is the median over its rounds of each side's per-round median. **VMs: boat.dev default size (4 vCPU AMD EPYC, 1 thread per core, 8 GB, KVM, kernel 7.0.0-44)**, not the xlarge (16 vCPU, 32 GB) of 568f752.

Tallies: rows with a board kind in cases.json (bracketed) are left out of every tally, as compare.py does. "faster"/"less" and the geometric means count every other measured row whatever its verdict, as on the 568f752 board; the STRICT line also requires a "match" or "within tolerance" verdict (compare.py's rule). "rounds" is the number of paired rounds behind the row; rows with fewer than the most are listed at the end.

A: round 4 of the light rows, load 0.80 at start / 2.37 at end, steal 0.014 %. B: VM 3's lost rows, load 0.80 / 2.55, steal 0.005 %.

| case | rounds | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 1 | 6.517 | 275 | 42.26x | match | 22 | 82 | 3.73x |
| subdivide_cc_cube_l2 | 1 | 0.004 | 0.812 | 188.35x | match | 0.332 | 0.617 | – |
| subdivide_cc_cube_l3 | 1 | 0.008 | 0.721 | 93.72x | match | 0.359 | 4.785 | 13.32x |
| subdivide_cc_sphere64_l2 | 1 | 0.440 | 10.2 | 23.20x | match | 4.148 | 14.8 | 3.57x |
| subdivide_cc_sphere64_l3 | 1 | 1.347 | 67.6 | 50.21x | match | 15.8 | 77.9 | 4.91x |
| mirror_x | 1 | 9.463 | 75.8 | 8.01x | match | 60.6 | 186 | 3.07x |
| merge_by_distance | 1 | 38.4 | 666 | 17.33x | match | 85 | 146 | 1.72x |
| vertex_normals | 1 | 3.234 | 8.172 | 2.53x | within tolerance | 6.945 | 24 | 3.45x |
| gltf_export | 1 | 71 | 664 | 9.34x | match | 193 | 759 | 3.94x |
| bevel | 1 | 4.113 | 17.3 | 4.20x | within tolerance | 8.492 | 27.9 | 3.28x |
| bevel_s1 | 1 | 3.894 | 14.5 | 3.72x | match | 7.816 | 27.4 | 3.50x |
| bevel_s2 | 1 | 4.085 | 20.1 | 4.91x | match | 8.645 | 27.6 | 3.20x |
| bevel_s5 | 1 | 4.455 | 25.1 | 5.64x | within tolerance | 9.000 | 31.5 | 3.50x |
| boolean_union | 1 | 7.639 | 136 | 17.86x | match | 13.2 | 63 | 4.77x |
| boolean_difference | 1 | 13.9 | 384 | 27.56x | match | 18.7 | 77.1 | 4.13x |
| uv_unwrap_pack | 1 | 19.7 | 24 | 1.22x | within tolerance | 25.1 | 5.355 | 0.21x |
| uv_unwrap_pack_high | 1 | 48.5 | 25.3 | 0.52x | within tolerance | 22.8 | 7.172 | 0.32x |
| uv_unwrap_pack_8k_below | 1 | 5.783 | 5.407 | 0.94x | within tolerance | 7.109 | 3.762 | 0.53x |
| uv_unwrap_pack_8k_above | 1 | 4.534 | 5.588 | 1.23x | within tolerance | 7.316 | 4.012 | 0.55x |
| uv_unwrap_pack_4k_below | 1 | 2.569 | 2.541 | 0.99x | within tolerance | 4.281 | 2.195 | 0.51x |
| uv_unwrap_pack_4k_above | 1 | 2.811 | 2.708 | 0.96x | within tolerance | 4.547 | 2.125 | 0.47x |
| uv_project_pack | 1 | 5.806 | 23.1 | 3.98x | within tolerance | 9.516 | 7.082 | 0.74x |
| uv_project_body | 1 | 3.482 | 9.932 | 2.85x | within tolerance | 4.895 | 2.090 | 0.43x |
| decimate_50pct | 1 | 567 | 4.11e+03 | 7.25x | differs | 330 | 621 | 1.88x |
| decimate_50pct_guard | 1 | 2.76e+03 | 4.09e+03 | 1.48x | differs | 488 | 626 | 1.28x |
| decimate_10pct | 1 | 1.14e+03 | 8.48e+03 | 7.42x | differs | 359 | 599 | 1.67x |
| decimate_10pct_guard | 1 | 7.99e+03 | 9.87e+03 | 1.23x | differs | 497 | 604 | 1.21x |
| revolve_vase | 1 | 3.283 | 7.067 | 2.15x | match | 15.9 | 23.3 | 1.47x |
| loft_circle_square | 1 | 0.505 | 10.1 | 20.04x | match | 2.309 | 2.336 | 1.01x |
| sweep_pipe_knot | 1 | 1.278 | 2.589 | 2.03x | within tolerance | 10.5 | 11.9 | 1.13x |
| helix_spring | 1 | 0.187 | 1.340 | 7.16x | within tolerance | 2.695 | 6.484 | 2.41x |
| text_ttf | 1 | 0.796 | 1.890 | 2.38x | within tolerance | 2.898 | 6.305 | 2.18x |
| array_linear | 1 | 0.143 | 1.481 | 10.34x | match | 3.102 | 6.508 | 2.10x |
| array_linear_merge | 1 | 4.877 | 7.908 | 1.62x | match | 20.9 | 26.1 | 1.25x |
| array_radial | 1 | 0.013 | 0.418 | 32.82x | match | 0.344 | 4.309 | 12.53x |
| stl_export | 1 | 5.827 | 15.2 | 2.61x | match | 1.312 | 3.559 | 2.71x |
| stl_import | 1 | 9.467 | 27.3 | 2.88x | match | 18.2 | 45 | 2.47x |
| cloth_hang_2pin_10k | 0 | – | – | not measured | no round finished | – | – | – |
| cloth_drape_sphere_40k | 0 | – | – | not measured | not measured: its one planned round did not finish in 2.3 h on a default VM (VM3 bx_upmvydnu hit the 9000 s job timeout, no results came back); not re-run within the 8 VM-hour cap | – | – | – |
| cloth_cusick_10k | 0 | – | – | not measured | no round finished | – | – | – |
| cloth_tablecloth_20k | 1 | 9.94e+03 | 3.94e+04 | 3.97x | worse | 24.5 | 90.7 | 3.71x |
| uv_seams_conformal | 1 | 43.2 | 291 | 6.75x | within tolerance | 12.4 | 38.6 | 3.10x |
| uv_seams_min_stretch | 1 | 43.9 | 990 | 22.53x | within tolerance | 12.8 | 38.2 | 2.99x |
| uv_pin_reunwrap | 1 | 17.2 | 142 | 8.28x | within tolerance | 10.9 | 211 | 19.43x |
| uv_relax | 1 | 10.1 | 488 | 48.53x | within tolerance | 7.352 | 21.4 | 2.92x |
| uv_texel_equalise | 1 | 6.968 | 26.3 | 3.78x | within tolerance | 3.367 | 21.6 | 6.40x |
| uv_udim_pack | 1 | 16.1 | 3.7e+03 | (229.66x, reference) | within tolerance | 12.6 | 5.895 | (0.47x) |
| uv_lightmap_pack_faces | 1 | 66.9 | 565 | 8.44x | differs | 31.6 | 12.2 | 0.38x |
| uv_lightmap_pack | 1 | 75.5 | 570 | 7.55x | within tolerance | 22.9 | 13.7 | 0.60x |
| uv_align_rotation | 1 | 2.372 | 266 | 112.30x | within tolerance | 3.711 | 6.938 | 1.87x |
| fur_generate_100k | 1 | 2.678 | 21.3 | 7.94x | within tolerance | 15.8 | 135 | 8.55x |
| fur_generate_painted_100k | 1 | 1.858 | 13.4 | 7.22x | within tolerance | 6.617 | 69.4 | 10.49x |
| fur_generate_texture_100k | 1 | 3.157 | 12.2 | 3.85x | within tolerance | 10.1 | 64.1 | 6.32x |
| hair_interpolate_1m | 1 | 105 | 564 | 5.36x | within tolerance | 149 | 1.23e+03 | 8.26x |
| hair_trim_200k | 1 | 7.330 | 269 | 36.75x | within tolerance | 3.117 | 1.25e+03 | 401.86x |
| hair_smooth_straighten_200k | 1 | 20.2 | 450 | 22.28x | within tolerance | 3.121 | 534 | 171.09x |
| hair_clump_frizz_200k | 1 | 24.7 | 389 | 15.74x | reported (council) | 11 | 544 | 49.61x |
| hair_cards_50k | 1 | 7.332 | 14.4 | (1.96x, no_blender_equivalent) | reported (different output types) | 9.949 | 86.6 | (8.71x) |
| hair_cards_bake_50k | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM in all 4 rounds; ours ran | – | – | – |
| hair_cards_bake_50k_ss4 | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM in both rounds; ours ran | – | – | – |
| hair_cards_bake_50k_careful | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM; ours ran | – | – | – |
| hair_fur_ball | 1 | 2.858 | 3.858 | (1.35x, no_blender_equivalent) | reported (different output types) | 3.184 | 17.8 | (5.60x) |
| pbr_gltf_roundtrip | 1 | 10.3 | 122 | 11.81x | match | 32.8 | 80.5 | 2.45x |
| bake_ao_terrain_1k | 1 | 2.1e+03 | 1.09e+04 | 5.19x | unjudged (no reference) | 39.4 | 238 | 6.05x |
| bake_ao_terrain_1k_denoised | 1 | 927 | 1.12e+04 | (12.10x, denoised_matched_psnr) | unjudged (no reference) | 103 | 242 | (2.34x) |
| bake_ao_terrain_2k | 2 | 1.18e+04 | 5.51e+04 | 4.66x | unjudged (no reference) | 152 | 885 | 5.81x |
| bake_normal_terrain_1k | 1 | 177 | 503 | 2.85x | within tolerance | 307 | 942 | 3.07x |
| bake_normal_terrain_1k_object | 1 | 178 | 466 | 2.62x | within tolerance | 312 | 942 | 3.02x |
| bake_curvature_torus_1k | 1 | 13.6 | 267 | 19.63x | within tolerance | 19.6 | 265 | 13.56x |
| bake_thickness_torus_1k | 1 | 1.84e+03 | 1.16e+03 | (0.63x, no_blender_equivalent) | unjudged (reported) | 34.7 | 268 | (7.74x) |
| bake_lightmap_room_1k | 0 | – | – | not measured | no round finished | – | – | – |
| bake_lightmap_room_1k_denoised | 2 | 3.63e+03 | 2.26e+04 | (6.24x, denoised_matched_psnr) | within tolerance | 164 | 241 | (1.47x) |
| tex_checker_1k | 1 | 3.624 | 133 | 36.68x | tex: PSNR>=30 pass | 24.2 | 213 | 8.80x |
| tex_gradient_1k | 1 | 4.145 | 102 | 24.68x | tex: PSNR>=30 pass | 24.1 | 219 | 9.10x |
| tex_wave_1k | 1 | 5.513 | 109 | 19.74x | tex: PSNR>=30 pass | 24.1 | 215 | 8.94x |
| tex_noise_fbm_1k | 1 | 24.3 | 135 | 5.57x | tex: stats reported | 24.1 | 213 | 8.85x |
| tex_voronoi_f1_1k | 1 | 17.8 | 114 | 6.40x | tex: stats reported | 24.1 | 213 | 8.85x |
| tex_brick_1k | 1 | 6.868 | 103 | 14.98x | tex: stats reported | 24.1 | 217 | 9.02x |
| tex_preset_stone_2k | 1 | 765 | 2.98e+03 | 3.90x | tex: stats reported | 272 | 896 | 3.30x |
| tex_preset_wood_2k | 1 | 414 | 2.74e+03 | 6.61x | tex: stats reported | 256 | 897 | 3.51x |
| tex_preset_metal_1k | 1 | 111 | 610 | 5.49x | tex: stats reported | 64.1 | 251 | 3.92x |

SPEED rows=68 faster=64 geomean=7.180x  under1: uv_unwrap_pack_high 0.52x, uv_unwrap_pack_8k_below 0.94x, uv_unwrap_pack_4k_below 0.99x, uv_unwrap_pack_4k_above 0.96x
STRICT (verdict match/within tolerance) rows=50 faster=46 geomean=7.240x
MEMORY rows=67 less=57 geomean=3.293x  more: uv_unwrap_pack 0.21x, uv_unwrap_pack_high 0.32x, uv_unwrap_pack_8k_below 0.53x, uv_unwrap_pack_8k_above 0.55x, uv_unwrap_pack_4k_below 0.51x, uv_unwrap_pack_4k_above 0.47x, uv_project_pack 0.74x, uv_project_body 0.43x, uv_lightmap_pack_faces 0.38x, uv_lightmap_pack 0.60x
BRACKETED (board kind, out of every tally) 6: uv_udim_pack 229.66x [reference], hair_cards_50k 1.96x [no_blender_equivalent], hair_fur_ball 1.35x [no_blender_equivalent], bake_ao_terrain_1k_denoised 12.10x [denoised_matched_psnr], bake_thickness_torus_1k 0.63x [no_blender_equivalent], bake_lightmap_room_1k_denoised 6.24x [denoised_matched_psnr]
NOT MEASURED (no paired time) cloth_hang_2pin_10k, cloth_drape_sphere_40k, cloth_cusick_10k, hair_cards_bake_50k, hair_cards_bake_50k_ss4, hair_cards_bake_50k_careful, bake_lightmap_room_1k
FEWER THAN 2 ROUNDS: extrude_faces 1, subdivide_cc_cube_l2 1, subdivide_cc_cube_l3 1, subdivide_cc_sphere64_l2 1, subdivide_cc_sphere64_l3 1, mirror_x 1, merge_by_distance 1, vertex_normals 1, gltf_export 1, bevel 1, bevel_s1 1, bevel_s2 1, bevel_s5 1, boolean_union 1, boolean_difference 1, uv_unwrap_pack 1, uv_unwrap_pack_high 1, uv_unwrap_pack_8k_below 1, uv_unwrap_pack_8k_above 1, uv_unwrap_pack_4k_below 1, uv_unwrap_pack_4k_above 1, uv_project_pack 1, uv_project_body 1, decimate_50pct 1, decimate_50pct_guard 1, decimate_10pct 1, decimate_10pct_guard 1, revolve_vase 1, loft_circle_square 1, sweep_pipe_knot 1, helix_spring 1, text_ttf 1, array_linear 1, array_linear_merge 1, array_radial 1, stl_export 1, stl_import 1, cloth_tablecloth_20k 1, uv_seams_conformal 1, uv_seams_min_stretch 1, uv_pin_reunwrap 1, uv_relax 1, uv_texel_equalise 1, uv_udim_pack 1, uv_lightmap_pack_faces 1, uv_lightmap_pack 1, uv_align_rotation 1, fur_generate_100k 1, fur_generate_painted_100k 1, fur_generate_texture_100k 1, hair_interpolate_1m 1, hair_trim_200k 1, hair_smooth_straighten_200k 1, hair_clump_frizz_200k 1, hair_cards_50k 1, hair_fur_ball 1, pbr_gltf_roundtrip 1, bake_ao_terrain_1k 1, bake_ao_terrain_1k_denoised 1, bake_normal_terrain_1k 1, bake_normal_terrain_1k_object 1, bake_curvature_torus_1k 1, bake_thickness_torus_1k 1, tex_checker_1k 1, tex_gradient_1k 1, tex_wave_1k 1, tex_noise_fbm_1k 1, tex_voronoi_f1_1k 1, tex_brick_1k 1, tex_preset_stone_2k 1, tex_preset_wood_2k 1, tex_preset_metal_1k 1
