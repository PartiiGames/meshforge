# Board: meshforge d298a96c vs headless Blender 5.0.1, all VMs pooled

Method as on the 568f752 board ([README](../../README.md#benchmarks-against-blender), [bench-blender/README.md](../../bench-blender/README.md)) except the VM size: every `status: active` case of `bench-blender/cases.json` (81 cases), one `bench-blender/run_farm.sh --case` per row and round, Blender and meshforge back to back on the same VM, which side runs first alternating per round (odd rounds Blender first), 4 threads each side, peak memory from the untimed memory pass in a fresh process per op on each side. Each row is the median over its rounds of each side's per-round median. **VMs: boat.dev default size (4 vCPU AMD EPYC, 1 thread per core, 8 GB, KVM, kernel 7.0.0-44)**, not the xlarge (16 vCPU, 32 GB) of 568f752.

Tallies: rows with a board kind in cases.json (bracketed) are left out of every tally, as compare.py does. "faster"/"less" and the geometric means count every other measured row whatever its verdict, as on the 568f752 board; the STRICT line also requires a "match" or "within tolerance" verdict (compare.py's rule). "rounds" is the number of paired rounds behind the row; rows with fewer than the most are listed at the end.

| VM | sandbox | host | what it ran | 1-min load at timing start / end | CPU steal over timing |
|---|---|---|---|---|---|
| 1 | bx_rmas644p | box-node-77bc348e6b8898ea (L3 32 MiB) | 71 light rows x 4 rounds; cloth_cusick_10k, hair_cards_bake_50k_ss4 x 2; hair_cards_bake_50k x 4 | 0.92 / 2.46 | 1.96 % |
| 2 | bx_qwsgyrwb | box-node-5d17d045c7aa15b0 (L3 32 MiB) | 71 light rows: rounds 1-2 all, round 3 for 45 of them (deadline); cloth_hang_2pin_10k, bake_lightmap_room_1k x 2; footprint after timing | 0.99 / 1.03 | 3.92 % |
| 3 | bx_upmvydnu | box-node-ec27739d3d9c4d8d (L3 96 MiB) | cloth_drape_sphere_40k round 1 only: it ran past the 9000 s job timeout, so nothing came back | 0.94 / – | – |
| top-up A | bx_q4ftszpn | box-node-603ad148f7609575 (L3 32 MiB) | round 4 (meshforge first) of the 71 light rows, for the round VM 2 could not run | 0.80 / 2.37 | 0.014 % |
| top-up B | bx_fgn3v46h | box-node-342e6c5a7aee90e3 (L3 32 MiB) | VM 3's other rows: bake_lightmap_room_1k_denoised, bake_ao_terrain_2k x 2; cloth_tablecloth_20k x 1 (round 2 cut by the job deadline); hair_cards_bake_50k_careful x 1 | 0.80 / 2.55 | 0.005 % |

Boat use: 5 default VMs, 7.6 VM-hours. Light rows have 8 rounds (VM 1: 4, VM 2: 3, top-up A: 1) or 7 (the 26 rows VM 2 had no time for in round 3). The heavy rows were planned at 2 rounds (4 for the room lightmaps and hair_cards_bake_50k) to fit the 8 VM-hour cap; see the list at the end. Not measured: `cloth_drape_sphere_40k` (one round did not finish in 2.3 h) and the three `hair_cards_bake` rows (Blender's bake killed out of memory, exit 137, on the 8 GB VM in every round; ours ran). AO 1k/2k rows are unjudged: their 4096-sample converged reference is not cached and was not rebuilt. VM 2's host was the slowest (and showed the most steal): one cloth_hang round there took 163 s for Blender against 53 s the next round, ours 34 s against 12.5 s.

| case | rounds | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 8 | 9.331 | 414 | 44.35x | match | 21.8 | 82 | 3.76x |
| subdivide_cc_cube_l2 | 8 | 0.004 | 0.907 | 235.32x | match | 0.264 | 4.598 | 17.44x |
| subdivide_cc_cube_l3 | 8 | 0.007 | 1.190 | 158.63x | match | 0.270 | 4.727 | 17.54x |
| subdivide_cc_sphere64_l2 | 8 | 0.477 | 12.8 | 26.86x | match | 4.041 | 16.2 | 4.01x |
| subdivide_cc_sphere64_l3 | 8 | 2.058 | 92.9 | 45.16x | match | 15.7 | 75.6 | 4.81x |
| mirror_x | 8 | 14.1 | 120 | 8.50x | match | 60.6 | 176 | 2.91x |
| merge_by_distance | 8 | 65.4 | 907 | 13.87x | match | 84.8 | 142 | 1.67x |
| vertex_normals | 8 | 5.039 | 9.311 | 1.85x | within tolerance | 6.965 | 24 | 3.44x |
| gltf_export | 8 | 120 | 1.04e+03 | 8.69x | match | 192 | 759 | 3.95x |
| bevel | 8 | 6.614 | 34.7 | 5.25x | within tolerance | 8.455 | 26.7 | 3.15x |
| bevel_s1 | 8 | 5.415 | 30 | 5.54x | match | 7.938 | 27 | 3.40x |
| bevel_s2 | 8 | 5.395 | 35.3 | 6.54x | match | 8.389 | 25.8 | 3.08x |
| bevel_s5 | 8 | 7.136 | 38.4 | 5.38x | within tolerance | 8.676 | 28.8 | 3.31x |
| boolean_union | 8 | 11.5 | 240 | 20.85x | match | 12.7 | 60.8 | 4.80x |
| boolean_difference | 8 | 30.1 | 635 | 21.13x | match | 18.7 | 74.6 | 3.99x |
| uv_unwrap_pack | 8 | 27.7 | 59.5 | 2.15x | within tolerance | 24.5 | 5.408 | 0.22x |
| uv_unwrap_pack_high | 8 | 60.3 | 55.2 | 0.92x | within tolerance | 22.5 | 6.990 | 0.31x |
| uv_unwrap_pack_8k_below | 8 | 7.557 | 8.018 | 1.06x | within tolerance | 6.777 | 3.764 | 0.56x |
| uv_unwrap_pack_8k_above | 8 | 6.601 | 9.695 | 1.47x | within tolerance | 7.029 | 4.002 | 0.57x |
| uv_unwrap_pack_4k_below | 8 | 4.364 | 3.695 | 0.85x | within tolerance | 3.822 | 2.193 | 0.57x |
| uv_unwrap_pack_4k_above | 8 | 4.031 | 4.282 | 1.06x | within tolerance | 3.906 | 2.246 | 0.57x |
| uv_project_pack | 8 | 7.786 | 54.2 | 6.97x | within tolerance | 9.367 | 5.387 | 0.58x |
| uv_project_body | 8 | 4.864 | 15.5 | 3.18x | within tolerance | 4.684 | 2.057 | 0.44x |
| decimate_50pct | 8 | 1.16e+03 | 7.48e+03 | 6.46x | differs | 330 | 622 | 1.89x |
| decimate_50pct_guard | 8 | 5.02e+03 | 8.13e+03 | 1.62x | differs | 492 | 625 | 1.27x |
| decimate_10pct | 7 | 2.15e+03 | 1.36e+04 | 6.35x | differs | 359 | 602 | 1.68x |
| decimate_10pct_guard | 7 | 1e+04 | 1.32e+04 | 1.32x | differs | 499 | 601 | 1.20x |
| revolve_vase | 8 | 4.662 | 9.004 | 1.93x | match | 15.7 | 23.7 | 1.50x |
| loft_circle_square | 8 | 0.518 | 12.4 | 23.86x | match | 2.164 | 2.332 | 1.08x |
| sweep_pipe_knot | 8 | 1.835 | 3.068 | 1.67x | within tolerance | 10.3 | 9.449 | 0.92x |
| helix_spring | 8 | 0.208 | 1.484 | 7.14x | within tolerance | 2.555 | 6.371 | 2.49x |
| text_ttf | 8 | 0.938 | 2.721 | 2.90x | within tolerance | 2.703 | 5.730 | 2.12x |
| array_linear | 8 | 0.253 | 1.974 | 7.79x | match | 3.102 | 6.449 | 2.08x |
| array_linear_merge | 8 | 7.395 | 9.899 | 1.34x | match | 20.7 | 26.1 | 1.26x |
| array_radial | 8 | 0.020 | 0.887 | 44.44x | match | 0.344 | 0.301 | – |
| stl_export | 8 | 7.712 | 17.4 | 2.26x | match | 1.188 | 3.559 | 3.00x |
| stl_import | 8 | 14.8 | 49.5 | 3.33x | match | 18.9 | 45 | 2.38x |
| cloth_hang_2pin_10k | 2 | 2.33e+04 | 1.08e+05 | 4.63x | worse | 12.6 | 99.2 | 7.88x |
| cloth_drape_sphere_40k | 0 | – | – | not measured | not measured: its one planned round did not finish in 2.3 h on a default VM (VM3 bx_upmvydnu hit the 9000 s job timeout, no results came back); not re-run within the 8 VM-hour cap | – | – | – |
| cloth_cusick_10k | 2 | 1.45e+04 | 5.94e+04 | 4.10x | worse | 9.855 | 99.8 | 10.13x |
| cloth_tablecloth_20k | 1 | 9.94e+03 | 3.94e+04 | 3.97x | worse | 24.5 | 90.7 | 3.71x |
| uv_seams_conformal | 8 | 47.8 | 330 | 6.91x | within tolerance | 12.2 | 38.4 | 3.14x |
| uv_seams_min_stretch | 8 | 50.2 | 1.16e+03 | 23.07x | within tolerance | 12.4 | 37.9 | 3.06x |
| uv_pin_reunwrap | 8 | 21.1 | 244 | 11.57x | within tolerance | 10.7 | 213 | 19.87x |
| uv_relax | 8 | 12.7 | 726 | 57.35x | within tolerance | 7.201 | 21.5 | 2.98x |
| uv_texel_equalise | 8 | 7.819 | 102 | 13.00x | within tolerance | 3.367 | 21.6 | 6.40x |
| uv_udim_pack | 8 | 23.3 | 3.97e+03 | (170.31x, reference) | within tolerance | 12.4 | 5.877 | (0.47x) |
| uv_lightmap_pack_faces | 8 | 77 | 685 | 8.89x | differs | 31.6 | 11.6 | 0.37x |
| uv_lightmap_pack | 8 | 97.8 | 693 | 7.09x | within tolerance | 22.9 | 13.6 | 0.59x |
| uv_align_rotation | 8 | 2.859 | 313 | 109.60x | within tolerance | 3.699 | 6.855 | 1.85x |
| fur_generate_100k | 8 | 3.797 | 36.5 | 9.61x | within tolerance | 15.7 | 135 | 8.59x |
| fur_generate_painted_100k | 7 | 2.742 | 18.4 | 6.71x | within tolerance | 6.664 | 69.8 | 10.47x |
| fur_generate_texture_100k | 7 | 4.167 | 16 | 3.84x | within tolerance | 10.1 | 62.9 | 6.22x |
| hair_interpolate_1m | 7 | 126 | 732 | 5.81x | within tolerance | 149 | 1.23e+03 | 8.26x |
| hair_trim_200k | 7 | 9.779 | 349 | 35.65x | within tolerance | 3.117 | 1.25e+03 | 401.86x |
| hair_smooth_straighten_200k | 7 | 26.9 | 606 | 22.50x | within tolerance | 3.133 | 538 | 171.68x |
| hair_clump_frizz_200k | 7 | 33.4 | 479 | 14.34x | reported (council) | 11 | 543 | 49.55x |
| hair_cards_50k | 7 | 10.7 | 17.4 | (1.62x, no_blender_equivalent) | reported (different output types) | 9.852 | 86.8 | (8.81x) |
| hair_cards_bake_50k | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM in all 4 rounds; ours ran | – | – | – |
| hair_cards_bake_50k_ss4 | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM in both rounds; ours ran | – | – | – |
| hair_cards_bake_50k_careful | 0 | – | – | not measured | not measured: Blender's bake was killed (exit 137, out of memory) on the 8 GB default VM; ours ran | – | – | – |
| hair_fur_ball | 7 | 3.164 | 5.518 | (1.74x, no_blender_equivalent) | reported (different output types) | 3.062 | 19.2 | (6.27x) |
| pbr_gltf_roundtrip | 7 | 11.7 | 151 | 12.90x | match | 32.9 | 80.5 | 2.45x |
| bake_ao_terrain_1k | 7 | 2.32e+03 | 1.21e+04 | 5.22x | unjudged (no reference) | 39.4 | 238 | 6.03x |
| bake_ao_terrain_1k_denoised | 7 | 1.03e+03 | 1.19e+04 | (11.50x, denoised_matched_psnr) | unjudged (no reference) | 103 | 239 | (2.31x) |
| bake_ao_terrain_2k | 2 | 1.18e+04 | 5.51e+04 | 4.66x | unjudged (no reference) | 152 | 885 | 5.81x |
| bake_normal_terrain_1k | 7 | 218 | 612 | 2.81x | within tolerance | 312 | 940 | 3.01x |
| bake_normal_terrain_1k_object | 7 | 187 | 544 | 2.92x | within tolerance | 311 | 942 | 3.03x |
| bake_curvature_torus_1k | 7 | 15.2 | 313 | 20.65x | within tolerance | 19.9 | 265 | 13.32x |
| bake_thickness_torus_1k | 7 | 1.84e+03 | 1.28e+03 | (0.69x, no_blender_equivalent) | unjudged (reported) | 34.3 | 266 | (7.75x) |
| bake_lightmap_room_1k | 2 | 1.16e+04 | 2.47e+04 | 2.13x | within tolerance | 32.1 | 239 | 7.44x |
| bake_lightmap_room_1k_denoised | 2 | 3.63e+03 | 2.26e+04 | (6.24x, denoised_matched_psnr) | within tolerance | 164 | 241 | (1.47x) |
| tex_checker_1k | 7 | 4.092 | 127 | 31.01x | tex: PSNR>=30 pass | 24.1 | 216 | 8.98x |
| tex_gradient_1k | 7 | 3.631 | 115 | 31.69x | tex: PSNR>=30 pass | 24.1 | 216 | 8.97x |
| tex_wave_1k | 7 | 5.295 | 109 | 20.60x | tex: PSNR>=30 pass | 24.1 | 216 | 8.98x |
| tex_noise_fbm_1k | 7 | 25.7 | 166 | 6.46x | tex: stats reported | 24.1 | 216 | 8.98x |
| tex_voronoi_f1_1k | 7 | 20.6 | 154 | 7.48x | tex: stats reported | 24.1 | 213 | 8.85x |
| tex_brick_1k | 7 | 6.868 | 141 | 20.51x | tex: stats reported | 24.1 | 216 | 8.99x |
| tex_preset_stone_2k | 7 | 852 | 3.61e+03 | 4.24x | tex: stats reported | 272 | 897 | 3.30x |
| tex_preset_wood_2k | 7 | 472 | 3.3e+03 | 6.99x | tex: stats reported | 256 | 898 | 3.51x |
| tex_preset_metal_1k | 7 | 116 | 683 | 5.88x | tex: stats reported | 64.1 | 248 | 3.87x |

SPEED rows=71 faster=69 geomean=7.560x  under1: uv_unwrap_pack_high 0.92x, uv_unwrap_pack_4k_below 0.85x
STRICT (verdict match/within tolerance) rows=51 faster=49 geomean=7.809x
MEMORY rows=70 less=59 geomean=3.455x  more: uv_unwrap_pack 0.22x, uv_unwrap_pack_high 0.31x, uv_unwrap_pack_8k_below 0.56x, uv_unwrap_pack_8k_above 0.57x, uv_unwrap_pack_4k_below 0.57x, uv_unwrap_pack_4k_above 0.57x, uv_project_pack 0.58x, uv_project_body 0.44x, sweep_pipe_knot 0.92x, uv_lightmap_pack_faces 0.37x, uv_lightmap_pack 0.59x
BRACKETED (board kind, out of every tally) 6: uv_udim_pack 170.31x [reference], hair_cards_50k 1.62x [no_blender_equivalent], hair_fur_ball 1.74x [no_blender_equivalent], bake_ao_terrain_1k_denoised 11.50x [denoised_matched_psnr], bake_thickness_torus_1k 0.69x [no_blender_equivalent], bake_lightmap_room_1k_denoised 6.24x [denoised_matched_psnr]
NOT MEASURED (no paired time) cloth_drape_sphere_40k, hair_cards_bake_50k, hair_cards_bake_50k_ss4, hair_cards_bake_50k_careful
FEWER THAN 8 ROUNDS: decimate_10pct 7, decimate_10pct_guard 7, cloth_hang_2pin_10k 2, cloth_cusick_10k 2, cloth_tablecloth_20k 1, fur_generate_painted_100k 7, fur_generate_texture_100k 7, hair_interpolate_1m 7, hair_trim_200k 7, hair_smooth_straighten_200k 7, hair_clump_frizz_200k 7, hair_cards_50k 7, hair_fur_ball 7, pbr_gltf_roundtrip 7, bake_ao_terrain_1k 7, bake_ao_terrain_1k_denoised 7, bake_ao_terrain_2k 2, bake_normal_terrain_1k 7, bake_normal_terrain_1k_object 7, bake_curvature_torus_1k 7, bake_thickness_torus_1k 7, bake_lightmap_room_1k 2, bake_lightmap_room_1k_denoised 2, tex_checker_1k 7, tex_gradient_1k 7, tex_wave_1k 7, tex_noise_fbm_1k 7, tex_voronoi_f1_1k 7, tex_brick_1k 7, tex_preset_stone_2k 7, tex_preset_wood_2k 7, tex_preset_metal_1k 7

## Against the 568f752 board (Dec 5)

Dropped: none; all 37 cases of 568f752 are on this board. On those 37 alone: faster on 35 (568f752: 32), geometric mean 5.97x (5.05x); memory less on 27 of 36 (26), geometric mean 1.85x (1.62x). Different VMs (default 4 vCPU here, xlarge 16 vCPU then), so the change is not only the code.

Added (44): cloth_hang_2pin_10k, cloth_drape_sphere_40k, cloth_cusick_10k, cloth_tablecloth_20k; uv_seams_conformal, uv_seams_min_stretch, uv_pin_reunwrap, uv_relax, uv_texel_equalise, uv_udim_pack (reference), uv_lightmap_pack_faces, uv_lightmap_pack, uv_align_rotation; fur_generate_100k, fur_generate_painted_100k, fur_generate_texture_100k, hair_interpolate_1m, hair_trim_200k, hair_smooth_straighten_200k, hair_clump_frizz_200k, hair_cards_50k (no_blender_equivalent), hair_cards_bake_50k (reference), hair_cards_bake_50k_ss4 (reference), hair_cards_bake_50k_careful (coverage_caveat), hair_fur_ball (no_blender_equivalent); pbr_gltf_roundtrip; bake_ao_terrain_1k, bake_ao_terrain_1k_denoised (denoised_matched_psnr), bake_ao_terrain_2k, bake_normal_terrain_1k, bake_normal_terrain_1k_object, bake_curvature_torus_1k, bake_thickness_torus_1k (no_blender_equivalent), bake_lightmap_room_1k, bake_lightmap_room_1k_denoised (denoised_matched_psnr); tex_checker_1k, tex_gradient_1k, tex_wave_1k, tex_noise_fbm_1k, tex_voronoi_f1_1k, tex_brick_1k, tex_preset_stone_2k, tex_preset_wood_2k, tex_preset_metal_1k.

Not on the board (as before): `cases-bake.json` (the bake matched-quality sample sweep and its references) and `cases-scene.json` (Classroom scene lightmaps, every row `no_claim`, "not on the board yet").
