| case | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 13.4 | 433 | 32.30x | match | 10.2 | 78.1 | 7.66x |
| subdivide_cc_cube_l2 | 0.013 | 0.745 | 59.46x | match | 0.195 | 2.656 | 13.60x |
| subdivide_cc_cube_l3 | 0.032 | 1.204 | 37.39x | match | 0.230 | 0.750 | – |
| subdivide_cc_sphere64_l2 | 4.049 | 20.5 | 5.06x | match | 3.449 | 16.1 | 4.66x |
| subdivide_cc_sphere64_l3 | 11.8 | 149 | 12.62x | match | 14.9 | 73.7 | 4.95x |
| mirror_x | 36.1 | 154 | 4.28x | match | 57.9 | 183 | 3.15x |
| merge_by_distance | 96.7 | 1.29e+03 | 13.35x | match | 85.7 | 139 | 1.62x |
| vertex_normals | 8.796 | 15.9 | 1.80x | within tolerance | 7.016 | 22 | 3.14x |
| gltf_export | 215 | 1.31e+03 | 6.06x | match | 192 | 757 | 3.95x |
| bevel | 10.7 | 45.2 | 4.23x | within tolerance | 7.754 | 29.2 | 3.77x |
| bevel_s1 | 10 | 39.6 | 3.96x | match | 7.234 | 28.7 | 3.97x |
| bevel_s2 | 9.205 | 45.5 | 4.95x | match | 7.258 | 29.5 | 4.06x |
| bevel_s5 | 11.6 | 51.1 | 4.42x | within tolerance | 7.996 | 29.1 | 3.65x |
| boolean_union | 19.7 | 311 | 15.76x | match | 10.7 | 61.9 | 5.77x |
| boolean_difference | 34.2 | 791 | 23.10x | match | 17.7 | 74.1 | 4.19x |
| uv_unwrap_pack | 63.1 | 57.7 | 0.91x | within tolerance | 25 | 7.094 | 0.28x |
| uv_unwrap_pack_high | 106 | 60.5 | 0.57x | within tolerance | 22.9 | 7.238 | 0.32x |
| uv_unwrap_pack_8k_below | 16.4 | 12.6 | 0.77x | within tolerance | 6.570 | 4.242 | 0.65x |
| uv_unwrap_pack_8k_above | 19 | 12.7 | 0.67x | within tolerance | 6.934 | 3.668 | 0.53x |
| uv_unwrap_pack_4k_below | 12.5 | 6.061 | 0.49x | within tolerance | 3.762 | 2.273 | 0.60x |
| uv_unwrap_pack_4k_above | 11.2 | 6.261 | 0.56x | within tolerance | 4.133 | 2.141 | 0.52x |
| uv_project_pack | 20.6 | 59.4 | 2.89x | within tolerance | 11.5 | 5.805 | 0.50x |
| uv_project_body | 10.2 | 21.1 | 2.06x | within tolerance | 6.195 | 2.156 | 0.35x |
| decimate_50pct | 1.44e+03 | 6.77e+03 | 4.70x | differs | 382 | 624 | 1.63x |
| decimate_50pct_guard | 7.1e+03 | 6.98e+03 | 0.98x | differs | 612 | 623 | 1.02x |
| decimate_10pct | 2.87e+03 | 1.27e+04 | 4.43x | differs | 395 | 603 | 1.53x |
| decimate_10pct_guard | 1.59e+04 | 1.23e+04 | 0.77x | differs | 590 | 600 | 1.02x |
| revolve_vase | 11.3 | 13.9 | 1.24x | match | 15.7 | 19.9 | 1.26x |
| loft_circle_square | 2.004 | 29.9 | 14.94x | match | 1.801 | 2.312 | 1.28x |
| sweep_pipe_knot | 4.409 | 5.738 | 1.30x | within tolerance | 9.402 | 8.473 | 0.90x |
| helix_spring | 1.664 | 2.457 | 1.48x | within tolerance | 2.461 | 7.738 | 3.14x |
| text_ttf | 2.300 | 3.494 | 1.52x | within tolerance | 1.805 | 3.488 | 1.93x |
| array_linear | 1.850 | 1.855 | 1.00x | match | 3.082 | 4.676 | 1.52x |
| array_linear_merge | 11.6 | 14.6 | 1.26x | match | 20.1 | 23.3 | 1.16x |
| array_radial | 0.053 | 0.749 | 14.05x | match | 0.336 | 0.285 | – |
| stl_export | 14.6 | 53 | 3.64x | match | 1.121 | 3.062 | 2.73x |
| stl_import | 25.8 | 49.3 | 1.91x | match | 40.7 | 45.6 | 1.12x |

SPEED rows=37 faster=29 geomean=3.312x  under1: uv_unwrap_pack 0.91x, uv_unwrap_pack_high 0.57x, uv_unwrap_pack_8k_below 0.77x, uv_unwrap_pack_8k_above 0.67x, uv_unwrap_pack_4k_below 0.49x, uv_unwrap_pack_4k_above 0.56x, decimate_50pct_guard 0.98x, decimate_10pct_guard 0.77x
MEMORY rows=35 less=26 geomean=1.718x
