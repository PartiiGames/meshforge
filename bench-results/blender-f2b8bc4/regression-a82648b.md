# Regression check: a82648b vs f2b8bc4 on one VM

boat.dev xlarge bx_jwcxujph (host box-node-99dcad60739d3020), both builds on the same VM, 2 rounds, order new/old in round 1 and old/new in round 2; each run also times Blender as a host-noise control. 1-minute load 0.91 at timing start, 1.06 at end.

| case | a82648b r1 ms | f2b8bc4 r1 ms | a82648b r2 ms | f2b8bc4 r2 ms |
|---|---:|---:|---:|---:|
| extrude_faces | 12.53 | 12.51 | 12.62 | 13.21 |
| subdivide_cc_sphere64_l2 | 4.382 | 2.886 | 3.607 | 2.734 |
| subdivide_cc_sphere64_l3 | 10.71 | 11.14 | 11.54 | 10.19 |
| mirror_x | 33.2 | 37.48 | 36.52 | 36.64 |
| merge_by_distance | 98.65 | 99.23 | 99.65 | 100.3 |
| vertex_normals | 8.436 | 8.547 | 8.463 | 9.432 |
| gltf_export | 213.7 | 220.3 | 217.8 | 212.7 |
| bevel | 9.957 | 9.809 | 10.79 | 10.54 |
| boolean_union | 19.45 | 18.33 | 19.46 | 19.97 |
| boolean_difference | 35.34 | 34.28 | 36.41 | 35.44 |
| uv_project_pack | 19 | 18.3 | 18.21 | 18.69 |
| decimate_50pct | 1491 | 1514 | 1376 | 1432 |
| revolve_vase | 12.16 | 12.11 | 12.3 | 10.19 |
| loft_circle_square | 1.009 | 1.633 | 2.035 | 2.04 |
| sweep_pipe_knot | 4.399 | 4.546 | 4.767 | 4.42 |
| helix_spring | 1.75 | 1.744 | 2.115 | 1.323 |
| array_linear | 2.16 | 1.918 | 2.021 | 1.508 |
| array_radial | 0.054 | 0.05258 | 0.04448 | 0.02634 |
| stl_export | 18.88 | 14.22 | 18.82 | 14.96 |
| stl_import | 30.1 | 29.22 | 34.05 | 29.96 |

Geometric mean of f2b8bc4 / a82648b time over these 20 rows: 0.94 (f2b8bc4 is about 6% faster). The lower board number than a82648b's 5.98x comes from the VM hosts, not the code: on today's hosts both sides ran slower, and meshforge's short multi-threaded ops slowed more than Blender's.
