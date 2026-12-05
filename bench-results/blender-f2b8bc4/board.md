| case | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 12.9 | 433 | 33.68x | match | 10.2 | 78.1 | 7.65x |
| subdivide_cc_cube_l2 | 0.011 | 0.851 | 78.35x | match | 0.195 | 2.666 | 13.65x |
| subdivide_cc_cube_l3 | 0.039 | 1.058 | 27.22x | match | 0.230 | 1.713 | 7.43x |
| subdivide_cc_sphere64_l2 | 4.038 | 21 | 5.21x | match | 3.455 | 16 | 4.64x |
| subdivide_cc_sphere64_l3 | 11.6 | 149 | 12.86x | match | 14.8 | 73.8 | 4.97x |
| mirror_x | 36.7 | 155 | 4.22x | match | 58 | 183 | 3.15x |
| merge_by_distance | 97.2 | 1.28e+03 | 13.16x | match | 85.7 | 139 | 1.62x |
| vertex_normals | 8.791 | 16.2 | 1.84x | within tolerance | 6.996 | 22 | 3.14x |
| gltf_export | 217 | 1.3e+03 | 5.99x | match | 192 | 757 | 3.95x |
| bevel | 10.4 | 45.2 | 4.33x | within tolerance | 7.680 | 29.3 | 3.82x |
| bevel_s1 | 9.986 | 41.1 | 4.11x | match | 7.307 | 29 | 3.97x |
| bevel_s2 | 9.221 | 41 | 4.44x | match | 7.416 | 29.4 | 3.97x |
| bevel_s5 | 11.6 | 49.9 | 4.32x | within tolerance | 8.016 | 29.3 | 3.66x |
| boolean_union | 18.8 | 308 | 16.39x | match | 10.8 | 61.7 | 5.70x |
| boolean_difference | 34.6 | 790 | 22.82x | match | 17.5 | 74.1 | 4.24x |
| uv_unwrap_pack | 61.9 | 57.9 | 0.94x | within tolerance | 24.6 | 7.146 | 0.29x |
| uv_unwrap_pack_high | 105 | 58.7 | 0.56x | within tolerance | 22.6 | 7.188 | 0.32x |
| uv_unwrap_pack_8k_below | 16.2 | 12.5 | 0.77x | within tolerance | 6.475 | 4.230 | 0.65x |
| uv_unwrap_pack_8k_above | 18.1 | 13 | 0.71x | within tolerance | 6.963 | 4.051 | 0.58x |
| uv_unwrap_pack_4k_below | 11.8 | 6.050 | 0.51x | within tolerance | 3.771 | 2.207 | 0.59x |
| uv_unwrap_pack_4k_above | 10.8 | 6.300 | 0.58x | within tolerance | 4.133 | 2.193 | 0.53x |
| uv_project_pack | 20.4 | 59.9 | 2.94x | within tolerance | 11.7 | 5.709 | 0.49x |
| uv_project_body | 10.4 | 21.1 | 2.03x | within tolerance | 6.062 | 2.117 | 0.35x |
| decimate_50pct | 1.45e+03 | 6.87e+03 | 4.75x | differs | 382 | 624 | 1.63x |
| decimate_50pct_guard | 7.1e+03 | 6.92e+03 | 0.98x | differs | 606 | 624 | 1.03x |
| decimate_10pct | 2.89e+03 | 1.25e+04 | 4.33x | differs | 395 | 602 | 1.53x |
| decimate_10pct_guard | 1.6e+04 | 1.23e+04 | 0.77x | differs | 596 | 602 | 1.01x |
| revolve_vase | 11.8 | 13.9 | 1.18x | match | 15.7 | 20 | 1.27x |
| loft_circle_square | 2.022 | 30 | 14.85x | match | 1.801 | 2.318 | 1.29x |
| sweep_pipe_knot | 4.369 | 5.705 | 1.31x | within tolerance | 9.395 | 9.527 | 1.01x |
| helix_spring | 1.467 | 2.805 | 1.91x | within tolerance | 2.439 | 6.186 | 2.54x |
| text_ttf | 2.949 | 3.624 | 1.23x | within tolerance | 1.785 | 6.041 | 3.38x |
| array_linear | 1.888 | 1.883 | 0.998x | match | 3.080 | 4.688 | 1.52x |
| array_linear_merge | 11.6 | 14.6 | 1.26x | match | 20.1 | 23.2 | 1.15x |
| array_radial | 0.053 | 0.767 | 14.47x | match | 0.336 | 0.289 | – |
| stl_export | 14.8 | 52 | 3.51x | match | 1.121 | 3.062 | 2.73x |
| stl_import | 25.6 | 49.4 | 1.93x | match | 40.8 | 45.6 | 1.12x |

SPEED rows=37 faster=28 geomean=3.324x  under1: uv_unwrap_pack 0.94x, uv_unwrap_pack_high 0.56x, uv_unwrap_pack_8k_below 0.77x, uv_unwrap_pack_8k_above 0.71x, uv_unwrap_pack_4k_below 0.51x, uv_unwrap_pack_4k_above 0.58x, decimate_50pct_guard 0.98x, decimate_10pct_guard 0.77x, array_linear 1.00x
MEMORY rows=36 less=28 geomean=1.818x
