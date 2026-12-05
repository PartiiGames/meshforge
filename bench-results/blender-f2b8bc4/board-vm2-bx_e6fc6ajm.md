| case | ours ms | Blender ms | speed-up | quality | ours MiB | Blender MiB | Blender/ours |
|---|---:|---:|---:|---|---:|---:|---:|
| extrude_faces | 12.7 | 433 | 34.08x | match | 10.2 | 78.1 | 7.66x |
| subdivide_cc_cube_l2 | 0.009 | 0.915 | 99.64x | match | 0.195 | 2.668 | 13.66x |
| subdivide_cc_cube_l3 | 0.048 | 1.009 | 20.87x | match | 0.230 | 2.746 | 11.92x |
| subdivide_cc_sphere64_l2 | 2.812 | 21.2 | 7.55x | match | 3.461 | 15.9 | 4.58x |
| subdivide_cc_sphere64_l3 | 11.4 | 149 | 13.09x | match | 14.8 | 73.9 | 4.98x |
| mirror_x | 37.1 | 155 | 4.17x | match | 58 | 183 | 3.15x |
| merge_by_distance | 98.2 | 1.27e+03 | 12.95x | match | 85.8 | 139 | 1.62x |
| vertex_normals | 8.787 | 16.4 | 1.87x | within tolerance | 6.980 | 22 | 3.15x |
| gltf_export | 218 | 1.29e+03 | 5.91x | match | 191 | 758 | 3.96x |
| bevel | 10.3 | 44.2 | 4.28x | within tolerance | 7.652 | 29.4 | 3.85x |
| bevel_s1 | 9.558 | 43.2 | 4.52x | match | 7.367 | 29.3 | 3.98x |
| bevel_s2 | 10.3 | 40.1 | 3.90x | match | 7.445 | 29.4 | 3.95x |
| bevel_s5 | 11.6 | 49.3 | 4.25x | within tolerance | 8.051 | 29.5 | 3.66x |
| boolean_union | 18.6 | 295 | 15.90x | match | 10.8 | 60.6 | 5.59x |
| boolean_difference | 35 | 788 | 22.49x | match | 16.3 | 74.1 | 4.55x |
| uv_unwrap_pack | 60.6 | 58.2 | 0.96x | within tolerance | 24.2 | 7.270 | 0.30x |
| uv_unwrap_pack_high | 104 | 56 | 0.54x | within tolerance | 21.5 | 7.129 | 0.33x |
| uv_unwrap_pack_8k_below | 15.8 | 12.4 | 0.78x | within tolerance | 6.445 | 4.219 | 0.65x |
| uv_unwrap_pack_8k_above | 17.9 | 13 | 0.72x | within tolerance | 6.992 | 4.168 | 0.60x |
| uv_unwrap_pack_4k_below | 10.9 | 5.945 | 0.55x | within tolerance | 3.828 | 2.141 | 0.56x |
| uv_unwrap_pack_4k_above | 10.4 | 6.338 | 0.61x | within tolerance | 3.953 | 2.230 | 0.56x |
| uv_project_pack | 20.2 | 60.4 | 3.00x | within tolerance | 11.8 | 5.535 | 0.47x |
| uv_project_body | 10.6 | 20.7 | 1.96x | within tolerance | 6.008 | 2.074 | 0.35x |
| decimate_50pct | 1.45e+03 | 6.98e+03 | 4.80x | differs | 382 | 625 | 1.64x |
| decimate_50pct_guard | 7.09e+03 | 6.87e+03 | 0.97x | differs | 577 | 627 | 1.09x |
| decimate_10pct | 2.94e+03 | 1.24e+04 | 4.21x | differs | 395 | 602 | 1.53x |
| decimate_10pct_guard | 1.62e+04 | 1.24e+04 | 0.76x | differs | 601 | 603 | 1.00x |
| revolve_vase | 12 | 13.9 | 1.16x | match | 15.6 | 20.3 | 1.30x |
| loft_circle_square | 2.054 | 30.1 | 14.67x | match | 1.801 | 2.324 | 1.29x |
| sweep_pipe_knot | 4.295 | 5.471 | 1.27x | within tolerance | 9.387 | 10.6 | 1.13x |
| helix_spring | 1.270 | 3.014 | 2.37x | within tolerance | 2.414 | 4.555 | 1.89x |
| text_ttf | 3.355 | 3.726 | 1.11x | within tolerance | 1.785 | 7.430 | 4.16x |
| array_linear | 1.925 | 1.911 | 0.99x | match | 3.043 | 4.699 | 1.54x |
| array_linear_merge | 11.6 | 14.6 | 1.26x | match | 20.2 | 22.9 | 1.14x |
| array_radial | 0.040 | 0.785 | 19.77x | match | 0.309 | 0.293 | – |
| stl_export | 15 | 51 | 3.41x | match | 1.117 | 3.062 | 2.74x |
| stl_import | 25.3 | 49.4 | 1.95x | match | 40.8 | 45.5 | 1.11x |

SPEED rows=37 faster=28 geomean=3.383x  under1: uv_unwrap_pack 0.96x, uv_unwrap_pack_high 0.54x, uv_unwrap_pack_8k_below 0.78x, uv_unwrap_pack_8k_above 0.72x, uv_unwrap_pack_4k_below 0.55x, uv_unwrap_pack_4k_above 0.61x, decimate_50pct_guard 0.97x, decimate_10pct_guard 0.76x, array_linear 0.99x
MEMORY rows=36 less=28 geomean=1.853x
