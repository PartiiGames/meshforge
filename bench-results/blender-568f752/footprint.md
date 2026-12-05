### Footprint: meshforge at 568f752 (version 0.4.0 on main) vs Blender 5.0.1 (x86_64, median of 3 runs)

| what | meshforge | Blender | Blender / meshforge |
|---|---:|---:|---:|
| installed (CLI binary vs extracted folder) | 11.31 MB | 1139.90 MB | 100.8x |
| download (release archive vs tarball) | 4.32 MB | 356.82 MB | 82.6x |
| wasm meshforge_bg.wasm (raw / gzip / brotli) | 3.02 MB / 0.97 MB / n/a | | |
| wasm meshforge-weights_bg.wasm (raw / gzip / brotli) | 0.80 MB / 0.28 MB / n/a | | |
| max RSS, idle start-up | 4.5 MB | 274.8 MB | 61.1x |
| max RSS, small job (cube, bevel all 12 edges (3 segments, width 0.1), write .glb) | 7.8 MB | 314.9 MB | 40.6x |

MB = MiB. Max RSS by GNU time (`%M`); its floor (`/bin/true`) is 1.2 MB. Load: start 1.13 1.35 1.48, end 1.28 1.38 1.49. Machine: Linux box-node-2ef5123a20fb1346 6.8.0-117-generic #117-Ubuntu SMP PREEMPT_DYNAMIC Tue May  5 19:26:24 UTC 2026 x86_64.
