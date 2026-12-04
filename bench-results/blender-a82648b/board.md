| case | ours ms | Blender ms | speed-up | quality | ours MB | Blender MB | Blender/ours | ours peak MB | Blender peak MB |
|---|---:|---:|---:|---|---:|---:|---:|---:|---:|
| extrude_faces | 7.411 | 393 | 53.01x | match | 10.2 | 78.1 | 7.65x | 57.1 | 652 |
| subdivide_cc_cube_l2 | 0.003 | 0.489 | 186.36x | match | 0.19 | 2.61 | 13.63x | 4.24 | 297 |
| subdivide_cc_cube_l3 | 0.009 | 0.818 | 89.69x | match | 0.23 | 0.75 | – | 4.18 | 299 |
| subdivide_cc_sphere64_l2 | 0.885 | 11.1 | 12.51x | match | 3.48 | 15.6 | 4.47x | 8.00 | 313 |
| subdivide_cc_sphere64_l3 | 3.477 | 84.1 | 24.18x | match | 14.9 | 73.9 | 4.95x | 19.5 | 371 |
| mirror_x | 15.5 | 102 | 6.56x | match | 57.9 | 186 | 3.22x | 105 | 509 |
| merge_by_distance | 48.7 | 861 | 17.67x | match | 85.7 | 139 | 1.62x | 188 | 738 |
| vertex_normals | 4.801 | 6.626 | 1.38x | within tolerance | 7.00 | 22.0 | 3.14x | 95.6 | 365 |
| gltf_export | 101 | 758 | 7.49x | match | 192 | 759 | 3.96x | 357 | 1130 |
| bevel | 4.820 | 23.3 | 4.84x | within tolerance | 7.70 | 29.1 | 3.78x | 16.1 | 323 |
| bevel_s1 | 5.030 | 22.0 | 4.38x | match | 7.19 | 27.3 | 3.80x | 15.6 | 329 |
| bevel_s2 | 4.370 | 29.8 | 6.81x | match | 7.29 | 29.4 | 4.03x | 15.7 | 326 |
| bevel_s5 | 5.565 | 30.3 | 5.45x | within tolerance | 8.08 | 31.3 | 3.88x | 16.5 | 329 |
| boolean_union | 8.540 | 157 | 18.39x | match | 10.7 | 60.9 | 5.68x | 17.4 | 356 |
| boolean_difference | 18.3 | 455 | 24.84x | match | 17.6 | 73.9 | 4.20x | 23.4 | 370 |
| uv_unwrap_pack | 70.6 | 33.1 | 0.47x | within tolerance | 23.4 | 6.82 | 0.29x | 33.4 | 335 |
| uv_project_pack | 7.335 | 29.0 | 3.96x | within tolerance | 12.2 | 5.50 | 0.45x | 22.3 | 336 |
| uv_project_body | 4.709 | 11.1 | 2.36x | within tolerance | 6.02 | 1.71 | 0.28x | 11.8 | 313 |
| decimate_50pct | 930 | 6589 | 7.09x | differs | 382 | 623 | 1.63x | 471 | 967 |
| decimate_50pct_guard | 4421 | 6637 | 1.50x | differs | 497 | 623 | 1.25x | 586 | 967 |
| decimate_10pct | 1933 | 10607 | 5.49x | differs | 396 | 606 | 1.53x | 484 | 944 |
| decimate_10pct_guard | 11757 | 10806 | 0.92x | differs | 509 | 602 | 1.18x | 598 | 944 |
| revolve_vase | 5.163 | 8.392 | 1.63x | match | 15.7 | 19.8 | 1.26x | 19.8 | 318 |
| loft_circle_square | 0.534 | 11.3 | 21.12x | match | 1.82 | 2.30 | 1.26x | 5.95 | 295 |
| sweep_pipe_knot | 2.058 | 2.967 | 1.44x | within tolerance | 9.31 | 8.07 | 0.87x | 13.4 | 303 |
| helix_spring | 0.333 | 1.523 | 4.57x | within tolerance | 2.45 | 2.38 | 0.97x | 6.36 | 299 |
| text_ttf | 1.189 | 2.160 | 1.82x | within tolerance | 1.79 | 4.55 | 2.54x | 5.84 | 299 |
| array_linear | 0.578 | 1.605 | 2.78x | match | 3.09 | 4.58 | 1.48x | 7.40 | 299 |
| array_linear_merge | 6.001 | 8.629 | 1.44x | match | 20.1 | 25.2 | 1.25x | 24.4 | 322 |
| array_radial | 0.013 | 0.418 | 31.24x | match | 0.34 | 0.20 | – | 4.58 | 295 |
| stl_export | 11.6 | 26.9 | 2.33x | match | 17.9 | 3.07 | 0.17x | 43.6 | 306 |
| stl_import | 15.1 | 32.9 | 2.19x | match | 53.9 | 45.5 | 0.84x | 89.9 | 360 |

Speed: geometric mean 5.98x over 32 cases, 24 at 2x or better.
Memory: geometric mean Blender/ours 1.85x over 30 cases (both sides > 0, one side >= 1 MiB); meshforge uses less in 23 of 30. Without stl_export: 2.01x (stl_export alone pulls the mean down 8%).
