| case | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 8.392 | 313 | 37.35x | match | 21.6 | 77.8 | 3.60x |
| subdivide_cc_cube_l2 | 0.003 | 0.467 | 137.75x | match | 0.211 | 2.611 | 12.38x |
| subdivide_cc_cube_l3 | 0.012 | 0.764 | 63.20x | match | 0.227 | 3.752 | 16.56x |
| subdivide_cc_sphere64_l2 | 0.563 | 13.3 | 23.55x | match | 3.943 | 15.8 | 4.01x |
| subdivide_cc_sphere64_l3 | 2.255 | 89.8 | 39.82x | match | 15.6 | 73.6 | 4.71x |
| mirror_x | 11.4 | 99.6 | 8.77x | match | 60.5 | 183 | 3.02x |
| merge_by_distance | 54.9 | 828 | 15.08x | match | 84.7 | 139 | 1.64x |
| vertex_normals | 3.999 | 8.467 | 2.12x | within tolerance | 6.992 | 22 | 3.15x |
| gltf_export | 89.3 | 783 | 8.77x | match | 192 | 759 | 3.95x |
| bevel | 5.612 | 23.9 | 4.27x | within tolerance | 8.266 | 29.3 | 3.54x |
| bevel_s1 | 5.198 | 21.7 | 4.17x | match | 7.826 | 29.5 | 3.78x |
| bevel_s2 | 5.739 | 25.3 | 4.40x | match | 8.258 | 29.3 | 3.55x |
| bevel_s5 | 6.238 | 26.1 | 4.19x | within tolerance | 8.508 | 29.5 | 3.47x |
| boolean_union | 8.520 | 174 | 20.47x | match | 12.3 | 61.7 | 5.00x |
| boolean_difference | 20.1 | 497 | 24.73x | match | 17.9 | 75.6 | 4.23x |
| uv_unwrap_pack | 29.6 | 32.9 | 1.11x | within tolerance | 27.7 | 7.131 | 0.26x |
| uv_unwrap_pack_high | 53.9 | 35.4 | 0.66x | within tolerance | 24.8 | 6.959 | 0.28x |
| uv_unwrap_pack_8k_below | 7.768 | 7.220 | 0.93x | within tolerance | 7.662 | 4.031 | 0.53x |
| uv_unwrap_pack_8k_above | 7.175 | 8.038 | 1.12x | within tolerance | 8.186 | 4.111 | 0.50x |
| uv_unwrap_pack_4k_below | 4.009 | 3.714 | 0.93x | within tolerance | 4.305 | 2.016 | 0.47x |
| uv_unwrap_pack_4k_above | 4.029 | 3.732 | 0.93x | within tolerance | 4.316 | 0.316 | 0.07x |
| uv_project_pack | 8.030 | 34.2 | 4.26x | within tolerance | 12.9 | 7.178 | 0.56x |
| uv_project_body | 5.625 | 13.4 | 2.38x | within tolerance | 6.193 | 2.014 | 0.33x |
| decimate_50pct | 932 | 5.3e+03 | 5.69x | differs | 394 | 624 | 1.58x |
| decimate_50pct_guard | 4.31e+03 | 5.62e+03 | 1.31x | differs | 596 | 624 | 1.05x |
| decimate_10pct | 2.19e+03 | 1.06e+04 | 4.85x | differs | 423 | 602 | 1.42x |
| decimate_10pct_guard | 1.04e+04 | 1.02e+04 | 0.99x | differs | 605 | 602 | 0.995x |
| revolve_vase | 5.122 | 9.406 | 1.84x | match | 15.5 | 19.9 | 1.28x |
| loft_circle_square | 0.617 | 15.6 | 25.25x | match | 1.965 | 2.326 | 1.18x |
| sweep_pipe_knot | 1.866 | 3.254 | 1.74x | within tolerance | 10.1 | 8.291 | 0.82x |
| helix_spring | 0.242 | 1.647 | 6.80x | within tolerance | 2.414 | 4.418 | 1.83x |
| text_ttf | 0.964 | 2.096 | 2.17x | within tolerance | 2.295 | 3.857 | 1.68x |
| array_linear | 0.164 | 1.245 | 7.59x | match | 3.092 | 4.812 | 1.56x |
| array_linear_merge | 6.074 | 9.338 | 1.54x | match | 20.4 | 23.3 | 1.14x |
| array_radial | 0.016 | 0.441 | 26.89x | match | 0.338 | 0.303 | – |
| stl_export | 9.334 | 38 | 4.07x | match | 1.117 | 3.062 | 2.74x |
| stl_import | 14 | 32.3 | 2.31x | match | 18.8 | 45.4 | 2.41x |

SPEED rows=37 faster=32 geomean=5.047x  under1: uv_unwrap_pack_high 0.66x, uv_unwrap_pack_8k_below 0.93x, uv_unwrap_pack_4k_below 0.93x, uv_unwrap_pack_4k_above 0.93x, decimate_10pct_guard 0.99x
MEMORY rows=36 less=26 geomean=1.623x
