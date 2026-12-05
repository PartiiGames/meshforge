| case | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 9.342 | 368 | 39.41x | match | 21.6 | 77.9 | 3.60x |
| subdivide_cc_cube_l2 | 0.004 | 0.469 | 123.30x | match | 0.236 | 2.619 | 11.08x |
| subdivide_cc_cube_l3 | 0.013 | 0.851 | 65.02x | match | 0.227 | 4.748 | 20.96x |
| subdivide_cc_sphere64_l2 | 0.756 | 13.8 | 18.32x | match | 3.943 | 15.8 | 4.01x |
| subdivide_cc_sphere64_l3 | 3.037 | 103 | 33.99x | match | 15.6 | 73.6 | 4.71x |
| mirror_x | 14.2 | 116 | 8.16x | match | 60.5 | 183 | 3.02x |
| merge_by_distance | 60.7 | 958 | 15.79x | match | 84.6 | 139 | 1.64x |
| vertex_normals | 4.680 | 9.232 | 1.97x | within tolerance | 6.971 | 22 | 3.16x |
| gltf_export | 101 | 919 | 9.09x | match | 192 | 759 | 3.95x |
| bevel | 7.449 | 26.1 | 3.51x | within tolerance | 8.275 | 29.3 | 3.54x |
| bevel_s1 | 5.185 | 22.5 | 4.35x | match | 7.824 | 29.7 | 3.80x |
| bevel_s2 | 5.684 | 24.5 | 4.31x | match | 8.227 | 29.3 | 3.56x |
| bevel_s5 | 6.695 | 30.2 | 4.52x | within tolerance | 8.498 | 30.4 | 3.58x |
| boolean_union | 9.561 | 182 | 18.99x | match | 12.3 | 61.6 | 5.00x |
| boolean_difference | 24 | 495 | 20.66x | match | 17.5 | 75.8 | 4.32x |
| uv_unwrap_pack | 31.2 | 35.2 | 1.13x | within tolerance | 27.1 | 7.279 | 0.27x |
| uv_unwrap_pack_high | 56.8 | 37 | 0.65x | within tolerance | 25.2 | 5.463 | 0.22x |
| uv_unwrap_pack_8k_below | 7.737 | 7.667 | 0.99x | within tolerance | 7.662 | 4.021 | 0.52x |
| uv_unwrap_pack_8k_above | 7.329 | 7.942 | 1.08x | within tolerance | 8.201 | 4.154 | 0.51x |
| uv_unwrap_pack_4k_below | 3.947 | 4.142 | 1.05x | within tolerance | 4.305 | 2.188 | 0.51x |
| uv_unwrap_pack_4k_above | 4.243 | 3.732 | 0.88x | within tolerance | 4.344 | 0.205 | 0.05x |
| uv_project_pack | 8.342 | 38 | 4.55x | within tolerance | 12.8 | 6.229 | 0.48x |
| uv_project_body | 5.554 | 13.5 | 2.42x | within tolerance | 6.174 | 2.055 | 0.33x |
| decimate_50pct | 1.17e+03 | 5.96e+03 | 5.11x | differs | 394 | 626 | 1.59x |
| decimate_50pct_guard | 4.66e+03 | 6.41e+03 | 1.38x | differs | 599 | 624 | 1.04x |
| decimate_10pct | 2.49e+03 | 1.24e+04 | 4.97x | differs | 424 | 602 | 1.42x |
| decimate_10pct_guard | 1.2e+04 | 1.18e+04 | 0.98x | differs | 603 | 602 | 1.00x |
| revolve_vase | 5.499 | 10.6 | 1.93x | match | 15.5 | 19.9 | 1.28x |
| loft_circle_square | 0.617 | 16.6 | 26.92x | match | 1.967 | 2.326 | 1.18x |
| sweep_pipe_knot | 2.128 | 3.493 | 1.64x | within tolerance | 10.1 | 7.332 | 0.73x |
| helix_spring | 0.266 | 1.508 | 5.67x | within tolerance | 2.422 | 3.531 | 1.46x |
| text_ttf | 0.972 | 2.095 | 2.16x | within tolerance | 2.289 | 4.643 | 2.03x |
| array_linear | 0.267 | 1.249 | 4.69x | match | 3.086 | 4.822 | 1.56x |
| array_linear_merge | 7.526 | 10.5 | 1.40x | match | 20.4 | 23.2 | 1.14x |
| array_radial | 0.017 | 0.475 | 27.81x | match | 0.338 | 0.303 | – |
| stl_export | 10.1 | 37.3 | 3.70x | match | 1.119 | 3.096 | 2.77x |
| stl_import | 17.3 | 36.1 | 2.09x | match | 18.8 | 45.6 | 2.42x |

SPEED rows=37 faster=33 geomean=4.837x  under1: uv_unwrap_pack_high 0.65x, uv_unwrap_pack_8k_below 0.99x, uv_unwrap_pack_4k_above 0.88x, decimate_10pct_guard 0.98x
MEMORY rows=36 less=26 geomean=1.595x
