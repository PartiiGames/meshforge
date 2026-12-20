### Footprint: meshforge at d298a96c (version 0.5.0 on main) vs Blender 5.0.1 (x86_64, median of 3 runs)

| what | meshforge | Blender | Blender / meshforge |
|---|---:|---:|---:|
| installed (CLI binary vs extracted folder) | 16.54 MB | 1140.21 MB | 68.9x |
| download (release archive vs tarball) | 6.47 MB | 356.82 MB | 55.1x |
| wasm meshforge_bg.wasm (raw / gzip / brotli) | 5.23 MB / 1.65 MB / n/a | | |
| wasm meshforge-weights_bg.wasm (raw / gzip / brotli) | 0.67 MB / 0.26 MB / n/a | | |
| max RSS, idle start-up | 5.4 MB | 258.3 MB | 48.0x |
| max RSS, small job (cube, bevel all 12 edges (3 segments, width 0.1), write .glb) | 10.0 MB | 292.5 MB | 29.3x |

MB = MiB. Max RSS by GNU time (`%M`); its floor (`/bin/true`) is 1.2 MB. Load: start 0.94 1.66 2.01, end 0.95 1.64 2.00. Machine: Linux box-node-5d17d045c7aa15b0 7.0.0-44-generic #44~24.04.1-Ubuntu SMP PREEMPT_DYNAMIC Tue Nov 10 20:33:11 UTC 2 x86_64.

Run on board VM 2 (boat.dev bx_qwsgyrwb, default size: 4 vCPU AMD EPYC, 8 GB) after its timing rounds, as in the 568f752 board.
