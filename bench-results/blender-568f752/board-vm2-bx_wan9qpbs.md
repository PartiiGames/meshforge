| case | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 7.509 | 297 | 39.49x | match | 21.6 | 77.7 | 3.60x |
| subdivide_cc_cube_l2 | 0.003 | 0.467 | 154.68x | match | 0.191 | 2.594 | 13.55x |
| subdivide_cc_cube_l3 | 0.009 | 0.663 | 72.01x | match | 0.275 | 2.758 | 10.01x |
| subdivide_cc_sphere64_l2 | 0.521 | 13 | 24.97x | match | 3.945 | 15.8 | 4.00x |
| subdivide_cc_sphere64_l3 | 1.904 | 87.9 | 46.18x | match | 15.6 | 73.8 | 4.73x |
| mirror_x | 9.373 | 94.3 | 10.06x | match | 60.5 | 185 | 3.05x |
| merge_by_distance | 49.5 | 811 | 16.37x | match | 84.7 | 139 | 1.64x |
| vertex_normals | 3.804 | 7.547 | 1.98x | within tolerance | 7.004 | 22 | 3.14x |
| gltf_export | 80.2 | 741 | 9.24x | match | 192 | 759 | 3.95x |
| bevel | 5.577 | 23.9 | 4.29x | within tolerance | 8.266 | 28.7 | 3.47x |
| bevel_s1 | 5.198 | 21.7 | 4.17x | match | 7.826 | 29.3 | 3.74x |
| bevel_s2 | 5.739 | 25.3 | 4.40x | match | 8.266 | 29.4 | 3.55x |
| bevel_s5 | 6.238 | 24.6 | 3.94x | within tolerance | 8.537 | 29.4 | 3.44x |
| boolean_union | 8.375 | 174 | 20.82x | match | 12.3 | 61.9 | 5.02x |
| boolean_difference | 19.4 | 497 | 25.65x | match | 18.4 | 75.4 | 4.10x |
| uv_unwrap_pack | 29.6 | 32.3 | 1.09x | within tolerance | 27.8 | 6.900 | 0.25x |
| uv_unwrap_pack_high | 53.9 | 34.2 | 0.63x | within tolerance | 24.7 | 7.113 | 0.29x |
| uv_unwrap_pack_8k_below | 7.896 | 7.220 | 0.91x | within tolerance | 7.662 | 4.080 | 0.53x |
| uv_unwrap_pack_8k_above | 7.175 | 8.038 | 1.12x | within tolerance | 8.172 | 3.947 | 0.48x |
| uv_unwrap_pack_4k_below | 4.009 | 3.567 | 0.89x | within tolerance | 4.316 | 1.969 | 0.46x |
| uv_unwrap_pack_4k_above | 3.999 | 3.809 | 0.95x | within tolerance | 4.295 | 1.154 | 0.27x |
| uv_project_pack | 7.837 | 31.4 | 4.01x | within tolerance | 12.9 | 7.311 | 0.57x |
| uv_project_body | 5.625 | 13.4 | 2.38x | within tolerance | 6.211 | 1.854 | 0.30x |
| decimate_50pct | 907 | 5.15e+03 | 5.68x | differs | 394 | 623 | 1.58x |
| decimate_50pct_guard | 4.02e+03 | 5.09e+03 | 1.26x | differs | 593 | 624 | 1.05x |
| decimate_10pct | 1.79e+03 | 9.79e+03 | 5.47x | differs | 423 | 601 | 1.42x |
| decimate_10pct_guard | 9.25e+03 | 9.45e+03 | 1.02x | differs | 609 | 602 | 0.99x |
| revolve_vase | 4.568 | 8.827 | 1.93x | match | 15.5 | 20.1 | 1.30x |
| loft_circle_square | 0.611 | 14.1 | 23.03x | match | 1.963 | 2.383 | 1.21x |
| sweep_pipe_knot | 1.583 | 3.207 | 2.03x | within tolerance | 10.1 | 9.418 | 0.93x |
| helix_spring | 0.222 | 1.723 | 7.75x | within tolerance | 2.414 | 4.539 | 1.88x |
| text_ttf | 0.964 | 2.208 | 2.29x | within tolerance | 2.305 | 2.947 | 1.28x |
| array_linear | 0.149 | 1.149 | 7.72x | match | 3.094 | 4.773 | 1.54x |
| array_linear_merge | 5.545 | 9.025 | 1.63x | match | 20.4 | 24.3 | 1.19x |
| array_radial | 0.016 | 0.384 | 23.44x | match | 0.355 | 1.236 | 3.48x |
| stl_export | 8.664 | 38 | 4.39x | match | 1.117 | 3.062 | 2.74x |
| stl_import | 12.4 | 28 | 2.26x | match | 18.8 | 45.1 | 2.40x |

SPEED rows=37 faster=33 geomean=5.182x  under1: uv_unwrap_pack_high 0.63x, uv_unwrap_pack_8k_below 0.91x, uv_unwrap_pack_4k_below 0.89x, uv_unwrap_pack_4k_above 0.95x
MEMORY rows=37 less=27 geomean=1.686x
