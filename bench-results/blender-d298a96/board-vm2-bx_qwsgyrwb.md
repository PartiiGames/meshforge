# Board VM 2 (boat.dev bx_qwsgyrwb, default: 4 vCPU AMD EPYC, 8 GB): meshforge d298a96c vs Blender 5.0.1

Method as on the 568f752 board ([README](../../README.md#benchmarks-against-blender), [bench-blender/README.md](../../bench-blender/README.md)) except the VM size: every `status: active` case of `bench-blender/cases.json` (81 cases), one `bench-blender/run_farm.sh --case` per row and round, Blender and meshforge back to back on the same VM, which side runs first alternating per round (odd rounds Blender first), 4 threads each side, peak memory from the untimed memory pass in a fresh process per op on each side. Each row is the median over its rounds of each side's per-round median. **VMs: boat.dev default size (4 vCPU AMD EPYC, 1 thread per core, 8 GB, KVM, kernel 7.0.0-44)**, not the xlarge (16 vCPU, 32 GB) of 568f752.

Tallies: rows with a board kind in cases.json (bracketed) are left out of every tally, as compare.py does. "faster"/"less" and the geometric means count every other measured row whatever its verdict, as on the 568f752 board; the STRICT line also requires a "match" or "within tolerance" verdict (compare.py's rule). "rounds" is the number of paired rounds behind the row; rows with fewer than the most are listed at the end.

Load at timing start 0.99, end 1.03; CPU steal over the timing window 3.92 %. Round 4 did not fit before the job deadline (logged as SKIP-DEADLINE); round 3 skipped the last 27 light rows. Top-up A ran round 4 instead.

| case | rounds | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 3 | 19.7 | 1.67e+03 | 84.73x | match | 21.8 | 82 | 3.76x |
| subdivide_cc_cube_l2 | 3 | 0.004 | 2.021 | 530.97x | match | 0.266 | 4.625 | 17.41x |
| subdivide_cc_cube_l3 | 3 | 0.007 | 2.175 | 291.73x | match | 0.324 | 4.781 | 14.75x |
| subdivide_cc_sphere64_l2 | 3 | 0.470 | 20.7 | 44.16x | match | 4.082 | 17.7 | 4.34x |
| subdivide_cc_sphere64_l3 | 3 | 3.985 | 192 | 48.15x | match | 15.7 | 75.6 | 4.80x |
| mirror_x | 3 | 29.3 | 295 | 10.06x | match | 60.6 | 177 | 2.92x |
| merge_by_distance | 3 | 196 | 1.9e+03 | 9.70x | match | 84.8 | 142 | 1.67x |
| vertex_normals | 3 | 7.573 | 9.112 | 1.20x | within tolerance | 6.961 | 24 | 3.45x |
| gltf_export | 3 | 221 | 2.44e+03 | 11.07x | match | 192 | 757 | 3.93x |
| bevel | 3 | 10.4 | 52.6 | 5.06x | within tolerance | 8.656 | 25.8 | 2.98x |
| bevel_s1 | 3 | 5.615 | 51.6 | 9.20x | match | 7.949 | 27.1 | 3.41x |
| bevel_s2 | 3 | 6.397 | 66.3 | 10.36x | match | 8.488 | 25.7 | 3.03x |
| bevel_s5 | 3 | 7.359 | 49.3 | 6.70x | within tolerance | 8.805 | 28.4 | 3.22x |
| boolean_union | 3 | 16.8 | 325 | 19.39x | match | 12.8 | 60.7 | 4.75x |
| boolean_difference | 3 | 32.8 | 1.06e+03 | 32.31x | match | 18.6 | 77.2 | 4.14x |
| uv_unwrap_pack | 3 | 44.5 | 92.5 | 2.08x | within tolerance | 24.9 | 5.332 | 0.21x |
| uv_unwrap_pack_high | 3 | 91.2 | 132 | 1.45x | within tolerance | 22.4 | 6.953 | 0.31x |
| uv_unwrap_pack_8k_below | 3 | 10.6 | 10.7 | 1.01x | within tolerance | 6.793 | 3.766 | 0.55x |
| uv_unwrap_pack_8k_above | 3 | 6.631 | 16.8 | 2.53x | within tolerance | 7.445 | 3.992 | 0.54x |
| uv_unwrap_pack_4k_below | 3 | 4.516 | 6.906 | 1.53x | within tolerance | 4.031 | 2.203 | 0.55x |
| uv_unwrap_pack_4k_above | 3 | 4.129 | 7.065 | 1.71x | within tolerance | 3.922 | 2.348 | 0.60x |
| uv_project_pack | 3 | 14.9 | 109 | 7.32x | within tolerance | 9.586 | 5.289 | 0.55x |
| uv_project_body | 3 | 10.3 | 31.4 | 3.05x | within tolerance | 4.789 | 2.129 | 0.44x |
| decimate_50pct | 3 | 1.68e+03 | 1.22e+04 | 7.26x | differs | 330 | 624 | 1.89x |
| decimate_50pct_guard | 3 | 8.63e+03 | 1.59e+04 | 1.84x | differs | 492 | 625 | 1.27x |
| decimate_10pct | 2 | 4.26e+03 | 2.06e+04 | 4.83x | differs | 359 | 602 | 1.68x |
| decimate_10pct_guard | 2 | 1.33e+04 | 2.43e+04 | 1.82x | differs | 498 | 602 | 1.21x |
| revolve_vase | 3 | 5.358 | 10.8 | 2.02x | match | 15.8 | 23.6 | 1.50x |
| loft_circle_square | 3 | 0.526 | 12.3 | 23.30x | match | 2.324 | 2.340 | 1.01x |
| sweep_pipe_knot | 3 | 1.854 | 3.260 | 1.76x | within tolerance | 10.5 | 8.484 | 0.81x |
| helix_spring | 3 | 0.193 | 1.514 | 7.85x | within tolerance | 2.609 | 5.820 | 2.23x |
| text_ttf | 3 | 0.940 | 2.982 | 3.17x | within tolerance | 2.777 | 5.148 | 1.85x |
| array_linear | 3 | 0.383 | 2.374 | 6.19x | match | 3.102 | 6.445 | 2.08x |
| array_linear_merge | 3 | 9.394 | 11.4 | 1.22x | match | 20.8 | 26.2 | 1.26x |
| array_radial | 3 | 0.020 | 1.034 | 50.78x | match | 0.398 | 0.301 | – |
| stl_export | 3 | 8.060 | 21.2 | 2.63x | match | 1.199 | 3.074 | 2.56x |
| stl_import | 3 | 17.9 | 59.3 | 3.31x | match | 19 | 45 | 2.37x |
| cloth_hang_2pin_10k | 2 | 2.33e+04 | 1.08e+05 | 4.63x | worse | 12.6 | 99.2 | 7.88x |
| cloth_drape_sphere_40k | 0 | – | – | not measured | not measured: its one planned round did not finish in 2.3 h on a default VM (VM3 bx_upmvydnu hit the 9000 s job timeout, no results came back); not re-run within the 8 VM-hour cap | – | – | – |
| cloth_cusick_10k | 0 | – | – | not measured | no round finished | – | – | – |
| cloth_tablecloth_20k | 0 | – | – | not measured | no round finished | – | – | – |
| uv_seams_conformal | 3 | 49.5 | 357 | 7.20x | within tolerance | 12 | 38.6 | 3.20x |
| uv_seams_min_stretch | 3 | 61 | 1.48e+03 | 24.26x | within tolerance | 12.5 | 38.2 | 3.06x |
| uv_pin_reunwrap | 3 | 29.2 | 286 | 9.80x | within tolerance | 10.7 | 213 | 19.87x |
| uv_relax | 3 | 13.4 | 835 | 62.29x | within tolerance | 7.305 | 21.6 | 2.95x |
| uv_texel_equalise | 3 | 8.732 | 134 | 15.33x | within tolerance | 3.367 | 21.6 | 6.41x |
| uv_udim_pack | 3 | 24.8 | 4.13e+03 | (166.77x, reference) | within tolerance | 12.5 | 5.883 | (0.47x) |
| uv_lightmap_pack_faces | 3 | 78.4 | 688 | 8.78x | differs | 31.6 | 11.6 | 0.37x |
| uv_lightmap_pack | 3 | 109 | 684 | 6.29x | within tolerance | 23.1 | 11.7 | 0.51x |
| uv_align_rotation | 3 | 6.498 | 398 | 61.31x | within tolerance | 3.707 | 6.863 | 1.85x |
| fur_generate_100k | 3 | 4.190 | 43.8 | 10.46x | within tolerance | 15.7 | 136 | 8.66x |
| fur_generate_painted_100k | 2 | 4.351 | 36.4 | 8.36x | within tolerance | 6.658 | 70.5 | 10.59x |
| fur_generate_texture_100k | 2 | 5.303 | 29.1 | 5.49x | within tolerance | 10.2 | 62.2 | 6.08x |
| hair_interpolate_1m | 2 | 170 | 1.29e+03 | 7.57x | within tolerance | 150 | 1.23e+03 | 8.26x |
| hair_trim_200k | 2 | 14 | 683 | 48.61x | within tolerance | 3.119 | 1.25e+03 | 400.14x |
| hair_smooth_straighten_200k | 2 | 35.6 | 1.18e+03 | 33.28x | within tolerance | 3.131 | 538 | 171.73x |
| hair_clump_frizz_200k | 2 | 39.4 | 769 | 19.50x | reported (council) | 11 | 542 | 49.32x |
| hair_cards_50k | 2 | 18.7 | 23.3 | (1.25x, no_blender_equivalent) | reported (different output types) | 10.1 | 90.4 | (8.97x) |
| hair_cards_bake_50k | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM in all 4 rounds; ours ran | – | – | – |
| hair_cards_bake_50k_ss4 | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM in both rounds; ours ran | – | – | – |
| hair_cards_bake_50k_careful | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM; ours ran | – | – | – |
| hair_fur_ball | 2 | 3.765 | 10 | (2.66x, no_blender_equivalent) | reported (different output types) | 3.082 | 18.7 | (6.08x) |
| pbr_gltf_roundtrip | 2 | 25.5 | 212 | 8.31x | match | 33.2 | 80.6 | 2.43x |
| bake_ao_terrain_1k | 2 | 2.86e+03 | 1.37e+04 | 4.81x | unjudged (no reference) | 39.5 | 239 | 6.05x |
| bake_ao_terrain_1k_denoised | 2 | 1.14e+03 | 1.42e+04 | (12.40x, denoised_matched_psnr) | unjudged (no reference) | 103 | 238 | (2.31x) |
| bake_ao_terrain_2k | 0 | – | – | not measured | no round finished | – | – | – |
| bake_normal_terrain_1k | 2 | 234 | 978 | 4.18x | within tolerance | 311 | 941 | 3.03x |
| bake_normal_terrain_1k_object | 2 | 226 | 696 | 3.08x | within tolerance | 312 | 941 | 3.02x |
| bake_curvature_torus_1k | 2 | 15.8 | 363 | 23.02x | within tolerance | 19.8 | 265 | 13.41x |
| bake_thickness_torus_1k | 2 | 2.17e+03 | 1.81e+03 | (0.83x, no_blender_equivalent) | unjudged (reported) | 34.3 | 266 | (7.74x) |
| bake_lightmap_room_1k | 2 | 1.16e+04 | 2.47e+04 | 2.13x | within tolerance | 32.1 | 239 | 7.44x |
| bake_lightmap_room_1k_denoised | 0 | – | – | not measured | no round finished | – | – | – |
| tex_checker_1k | 2 | 10 | 160 | 15.93x | tex: PSNR>=30 pass | 24.1 | 218 | 9.04x |
| tex_gradient_1k | 2 | 4.305 | 180 | 41.87x | tex: PSNR>=30 pass | 24.1 | 215 | 8.92x |
| tex_wave_1k | 2 | 7.577 | 218 | 28.74x | tex: PSNR>=30 pass | 24.1 | 216 | 8.97x |
| tex_noise_fbm_1k | 2 | 36.2 | 273 | 7.55x | tex: stats reported | 24.1 | 217 | 8.99x |
| tex_voronoi_f1_1k | 2 | 33.1 | 247 | 7.48x | tex: stats reported | 24.1 | 215 | 8.93x |
| tex_brick_1k | 2 | 12 | 257 | 21.46x | tex: stats reported | 24.1 | 216 | 8.97x |
| tex_preset_stone_2k | 2 | 1.01e+03 | 5.03e+03 | 5.00x | tex: stats reported | 272 | 901 | 3.31x |
| tex_preset_wood_2k | 2 | 577 | 4.27e+03 | 7.41x | tex: stats reported | 256 | 902 | 3.53x |
| tex_preset_metal_1k | 2 | 150 | 1.16e+03 | 7.73x | tex: stats reported | 64.1 | 250 | 3.90x |

SPEED rows=68 faster=68 geomean=8.768x  under1: 
STRICT (verdict match/within tolerance) rows=51 faster=51 geomean=8.990x
MEMORY rows=67 less=56 geomean=3.319x  more: uv_unwrap_pack 0.21x, uv_unwrap_pack_high 0.31x, uv_unwrap_pack_8k_below 0.55x, uv_unwrap_pack_8k_above 0.54x, uv_unwrap_pack_4k_below 0.55x, uv_unwrap_pack_4k_above 0.60x, uv_project_pack 0.55x, uv_project_body 0.44x, sweep_pipe_knot 0.81x, uv_lightmap_pack_faces 0.37x, uv_lightmap_pack 0.51x
BRACKETED (board kind, out of every tally) 5: uv_udim_pack 166.77x [reference], hair_cards_50k 1.25x [no_blender_equivalent], hair_fur_ball 2.66x [no_blender_equivalent], bake_ao_terrain_1k_denoised 12.40x [denoised_matched_psnr], bake_thickness_torus_1k 0.83x [no_blender_equivalent]
NOT MEASURED (no paired time) cloth_drape_sphere_40k, cloth_cusick_10k, cloth_tablecloth_20k, hair_cards_bake_50k, hair_cards_bake_50k_ss4, hair_cards_bake_50k_careful, bake_ao_terrain_2k, bake_lightmap_room_1k_denoised
FEWER THAN 3 ROUNDS: decimate_10pct 2, decimate_10pct_guard 2, cloth_hang_2pin_10k 2, fur_generate_painted_100k 2, fur_generate_texture_100k 2, hair_interpolate_1m 2, hair_trim_200k 2, hair_smooth_straighten_200k 2, hair_clump_frizz_200k 2, hair_cards_50k 2, hair_fur_ball 2, pbr_gltf_roundtrip 2, bake_ao_terrain_1k 2, bake_ao_terrain_1k_denoised 2, bake_normal_terrain_1k 2, bake_normal_terrain_1k_object 2, bake_curvature_torus_1k 2, bake_thickness_torus_1k 2, bake_lightmap_room_1k 2, tex_checker_1k 2, tex_gradient_1k 2, tex_wave_1k 2, tex_noise_fbm_1k 2, tex_voronoi_f1_1k 2, tex_brick_1k 2, tex_preset_stone_2k 2, tex_preset_wood_2k 2, tex_preset_metal_1k 2
