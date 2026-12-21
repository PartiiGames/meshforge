# Board VM 1 (boat.dev bx_rmas644p, default: 4 vCPU AMD EPYC, 8 GB): meshforge d298a96c vs Blender 5.0.1

Method as on the 568f752 board ([README](../../README.md#benchmarks-against-blender), [bench-blender/README.md](../../bench-blender/README.md)) except the VM size: every `status: active` case of `bench-blender/cases.json` (81 cases), one `bench-blender/run_farm.sh --case` per row and round, Blender and meshforge back to back on the same VM, which side runs first alternating per round (odd rounds Blender first), 4 threads each side, peak memory from the untimed memory pass in a fresh process per op on each side. Each row is the median over its rounds of each side's per-round median. **VMs: boat.dev default size (4 vCPU AMD EPYC, 1 thread per core, 8 GB, KVM, kernel 7.0.0-44)**, not the xlarge (16 vCPU, 32 GB) of 568f752.

Tallies: rows with a board kind in cases.json (bracketed) are left out of every tally, as compare.py does. "faster"/"less" and the geometric means count every other measured row whatever its verdict, as on the 568f752 board; the STRICT line also requires a "match" or "within tolerance" verdict (compare.py's rule). "rounds" is the number of paired rounds behind the row; rows with fewer than the most are listed at the end.

Load at timing start 0.92, end 2.46; CPU steal over the timing window 1.96 %.

| case | rounds | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 4 | 8.985 | 412 | 45.86x | match | 21.6 | 81.9 | 3.79x |
| subdivide_cc_cube_l2 | 4 | 0.004 | 0.850 | 236.92x | match | 0.189 | 6.543 | 34.54x |
| subdivide_cc_cube_l3 | 4 | 0.007 | 1.074 | 144.35x | match | 0.197 | 2.660 | 13.49x |
| subdivide_cc_sphere64_l2 | 4 | 0.501 | 12.8 | 25.58x | match | 3.973 | 14.6 | 3.68x |
| subdivide_cc_sphere64_l3 | 4 | 2.058 | 92.9 | 45.16x | match | 15.7 | 75.5 | 4.82x |
| mirror_x | 4 | 14.1 | 120 | 8.50x | match | 60.5 | 175 | 2.89x |
| merge_by_distance | 4 | 65.4 | 907 | 13.87x | match | 84.7 | 142 | 1.68x |
| vertex_normals | 4 | 5.039 | 9.686 | 1.92x | within tolerance | 6.994 | 24 | 3.43x |
| gltf_export | 4 | 120 | 1.04e+03 | 8.69x | match | 192 | 759 | 3.95x |
| bevel | 4 | 6.614 | 34.7 | 5.25x | within tolerance | 8.305 | 26.7 | 3.21x |
| bevel_s1 | 4 | 6.064 | 26.2 | 4.32x | match | 7.900 | 26.3 | 3.33x |
| bevel_s2 | 4 | 5.337 | 32 | 6.00x | match | 8.336 | 25.8 | 3.09x |
| bevel_s5 | 4 | 7.280 | 35.9 | 4.93x | within tolerance | 8.598 | 28.8 | 3.35x |
| boolean_union | 4 | 11.5 | 240 | 20.85x | match | 12.5 | 60.7 | 4.85x |
| boolean_difference | 4 | 30.1 | 635 | 21.13x | match | 18.8 | 73.6 | 3.91x |
| uv_unwrap_pack | 4 | 27.7 | 59.5 | 2.15x | within tolerance | 24.3 | 7.090 | 0.29x |
| uv_unwrap_pack_high | 4 | 60.3 | 55.2 | 0.92x | within tolerance | 22.3 | 6.980 | 0.31x |
| uv_unwrap_pack_8k_below | 4 | 7.557 | 8.018 | 1.06x | within tolerance | 6.730 | 3.779 | 0.56x |
| uv_unwrap_pack_8k_above | 4 | 6.832 | 9.695 | 1.42x | within tolerance | 6.984 | 4.000 | 0.57x |
| uv_unwrap_pack_4k_below | 4 | 4.364 | 3.695 | 0.85x | within tolerance | 3.744 | 2.146 | 0.57x |
| uv_unwrap_pack_4k_above | 4 | 4.234 | 4.282 | 1.01x | within tolerance | 3.875 | 2.246 | 0.58x |
| uv_project_pack | 4 | 7.786 | 54.2 | 6.97x | within tolerance | 9.096 | 5.404 | 0.59x |
| uv_project_body | 4 | 4.864 | 15.5 | 3.18x | within tolerance | 4.422 | 1.992 | 0.45x |
| decimate_50pct | 4 | 1.16e+03 | 7.48e+03 | 6.46x | differs | 330 | 621 | 1.88x |
| decimate_50pct_guard | 4 | 5.02e+03 | 7.98e+03 | 1.59x | differs | 495 | 623 | 1.26x |
| decimate_10pct | 4 | 1.96e+03 | 1.31e+04 | 6.71x | differs | 359 | 602 | 1.68x |
| decimate_10pct_guard | 4 | 9.44e+03 | 1.3e+04 | 1.38x | differs | 505 | 601 | 1.19x |
| revolve_vase | 4 | 4.300 | 8.773 | 2.04x | match | 15.7 | 23.8 | 1.51x |
| loft_circle_square | 4 | 0.569 | 12.6 | 22.11x | match | 2.002 | 2.301 | 1.15x |
| sweep_pipe_knot | 4 | 1.956 | 2.675 | 1.37x | within tolerance | 10.1 | 9.420 | 0.93x |
| helix_spring | 4 | 0.228 | 1.441 | 6.32x | within tolerance | 2.498 | 6.379 | 2.55x |
| text_ttf | 4 | 0.915 | 2.535 | 2.77x | within tolerance | 2.553 | 6.307 | 2.47x |
| array_linear | 4 | 0.209 | 1.676 | 8.01x | match | 3.105 | 5.559 | 1.79x |
| array_linear_merge | 4 | 7.395 | 9.443 | 1.28x | match | 20.5 | 26.1 | 1.27x |
| array_radial | 4 | 0.017 | 0.796 | 46.61x | match | 0.344 | 0.301 | – |
| stl_export | 4 | 7.298 | 17 | 2.32x | match | 1.133 | 3.559 | 3.14x |
| stl_import | 4 | 13.5 | 42.4 | 3.14x | match | 18.9 | 44.9 | 2.37x |
| cloth_hang_2pin_10k | 0 | – | – | not measured | no round finished | – | – | – |
| cloth_drape_sphere_40k | 0 | – | – | not measured | not measured: its one planned round did not finish in 2.3 h on a default VM (VM3 bx_upmvydnu hit the 9000 s job timeout, no results came back); not re-run within the 8 VM-hour cap | – | – | – |
| cloth_cusick_10k | 2 | 1.45e+04 | 5.94e+04 | 4.10x | worse | 9.855 | 99.8 | 10.13x |
| cloth_tablecloth_20k | 0 | – | – | not measured | no round finished | – | – | – |
| uv_seams_conformal | 4 | 47.8 | 319 | 6.68x | within tolerance | 12.2 | 38.4 | 3.13x |
| uv_seams_min_stretch | 4 | 48.3 | 1.15e+03 | 23.88x | within tolerance | 12.3 | 37.8 | 3.06x |
| uv_pin_reunwrap | 4 | 20.3 | 233 | 11.48x | within tolerance | 10.7 | 213 | 19.92x |
| uv_relax | 4 | 11.8 | 686 | 58.18x | within tolerance | 7.066 | 21.5 | 3.04x |
| uv_texel_equalise | 4 | 7.460 | 73.5 | 9.85x | within tolerance | 3.350 | 21.5 | 6.43x |
| uv_udim_pack | 4 | 23.3 | 3.96e+03 | (170.01x, reference) | within tolerance | 12.2 | 5.863 | (0.48x) |
| uv_lightmap_pack_faces | 4 | 75.4 | 678 | 9.00x | differs | 31.4 | 11.4 | 0.36x |
| uv_lightmap_pack | 4 | 97.8 | 704 | 7.20x | within tolerance | 22.9 | 13.7 | 0.60x |
| uv_align_rotation | 4 | 2.765 | 313 | 113.30x | within tolerance | 3.666 | 6.842 | 1.87x |
| fur_generate_100k | 4 | 3.518 | 33 | 9.38x | within tolerance | 15.7 | 134 | 8.56x |
| fur_generate_painted_100k | 4 | 2.654 | 16.9 | 6.37x | within tolerance | 6.695 | 69.4 | 10.36x |
| fur_generate_texture_100k | 4 | 4.050 | 15.6 | 3.86x | within tolerance | 10.1 | 63.2 | 6.27x |
| hair_interpolate_1m | 4 | 125 | 722 | 5.79x | within tolerance | 149 | 1.23e+03 | 8.26x |
| hair_trim_200k | 4 | 9.979 | 334 | 33.48x | within tolerance | 3.117 | 1.26e+03 | 403.59x |
| hair_smooth_straighten_200k | 4 | 26.1 | 597 | 22.86x | within tolerance | 3.133 | 538 | 171.81x |
| hair_clump_frizz_200k | 4 | 32.9 | 470 | 14.28x | reported (council) | 11 | 543 | 49.49x |
| hair_cards_50k | 4 | 10.6 | 17.2 | (1.62x, no_blender_equivalent) | reported (different output types) | 9.775 | 86.6 | (8.86x) |
| hair_cards_bake_50k | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM in all 4 rounds; ours ran | – | – | – |
| hair_cards_bake_50k_ss4 | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM in both rounds; ours ran | – | – | – |
| hair_cards_bake_50k_careful | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM; ours ran | – | – | – |
| hair_fur_ball | 4 | 3.054 | 5.308 | (1.74x, no_blender_equivalent) | reported (different output types) | 3.037 | 20.4 | (6.72x) |
| pbr_gltf_roundtrip | 4 | 11.7 | 144 | 12.33x | match | 32.8 | 79.5 | 2.42x |
| bake_ao_terrain_1k | 4 | 2.25e+03 | 1.16e+04 | 5.16x | unjudged (no reference) | 39.3 | 237 | 6.02x |
| bake_ao_terrain_1k_denoised | 4 | 985 | 1.15e+04 | (11.67x, denoised_matched_psnr) | unjudged (no reference) | 103 | 238 | (2.31x) |
| bake_ao_terrain_2k | 0 | – | – | not measured | no round finished | – | – | – |
| bake_normal_terrain_1k | 4 | 219 | 649 | 2.96x | within tolerance | 312 | 940 | 3.01x |
| bake_normal_terrain_1k_object | 4 | 184 | 600 | 3.25x | within tolerance | 310 | 942 | 3.04x |
| bake_curvature_torus_1k | 4 | 17.9 | 312 | 17.42x | within tolerance | 19.9 | 266 | 13.35x |
| bake_thickness_torus_1k | 4 | 1.83e+03 | 1.26e+03 | (0.69x, no_blender_equivalent) | unjudged (reported) | 34.3 | 265 | (7.72x) |
| bake_lightmap_room_1k | 0 | – | – | not measured | no round finished | – | – | – |
| bake_lightmap_room_1k_denoised | 0 | – | – | not measured | no round finished | – | – | – |
| tex_checker_1k | 4 | 4.054 | 105 | 25.92x | tex: PSNR>=30 pass | 24.1 | 215 | 8.91x |
| tex_gradient_1k | 4 | 3.530 | 113 | 32.01x | tex: PSNR>=30 pass | 24.1 | 215 | 8.93x |
| tex_wave_1k | 4 | 4.676 | 108 | 23.15x | tex: PSNR>=30 pass | 24.1 | 217 | 9.03x |
| tex_noise_fbm_1k | 4 | 24.6 | 150 | 6.10x | tex: stats reported | 24.1 | 215 | 8.92x |
| tex_voronoi_f1_1k | 4 | 20 | 157 | 7.86x | tex: stats reported | 24.1 | 213 | 8.86x |
| tex_brick_1k | 4 | 6.816 | 134 | 19.65x | tex: stats reported | 24.1 | 216 | 8.98x |
| tex_preset_stone_2k | 4 | 878 | 3.55e+03 | 4.04x | tex: stats reported | 272 | 897 | 3.30x |
| tex_preset_wood_2k | 4 | 553 | 3.57e+03 | 6.47x | tex: stats reported | 256 | 897 | 3.51x |
| tex_preset_metal_1k | 4 | 125 | 774 | 6.21x | tex: stats reported | 64.1 | 247 | 3.86x |

SPEED rows=67 faster=65 geomean=7.723x  under1: uv_unwrap_pack_high 0.92x, uv_unwrap_pack_4k_below 0.85x
STRICT (verdict match/within tolerance) rows=50 faster=48 geomean=7.799x
MEMORY rows=66 less=55 geomean=3.386x  more: uv_unwrap_pack 0.29x, uv_unwrap_pack_high 0.31x, uv_unwrap_pack_8k_below 0.56x, uv_unwrap_pack_8k_above 0.57x, uv_unwrap_pack_4k_below 0.57x, uv_unwrap_pack_4k_above 0.58x, uv_project_pack 0.59x, uv_project_body 0.45x, sweep_pipe_knot 0.93x, uv_lightmap_pack_faces 0.36x, uv_lightmap_pack 0.60x
BRACKETED (board kind, out of every tally) 5: uv_udim_pack 170.01x [reference], hair_cards_50k 1.62x [no_blender_equivalent], hair_fur_ball 1.74x [no_blender_equivalent], bake_ao_terrain_1k_denoised 11.67x [denoised_matched_psnr], bake_thickness_torus_1k 0.69x [no_blender_equivalent]
NOT MEASURED (no paired time) cloth_hang_2pin_10k, cloth_drape_sphere_40k, cloth_tablecloth_20k, hair_cards_bake_50k, hair_cards_bake_50k_ss4, hair_cards_bake_50k_careful, bake_ao_terrain_2k, bake_lightmap_room_1k, bake_lightmap_room_1k_denoised
FEWER THAN 4 ROUNDS: cloth_cusick_10k 2
