# meshforge vs Blender: feature parity

Goal: everything Blender users do to **model, texture, rig, groom and simulate** a game asset, from a Rust CLI and library an AI agent drives with JSON. On average it should run **5x faster than headless Blender**, use less memory, and produce results no worse than Blender's. Rendering is out of scope; meshforge has a CPU preview renderer for checking work.

Every feature lands with:
- a speed row against headless Blender 5.0.1 on the same input and machine, on the [board](README.md#benchmarks-against-blender);
- a quality check (no worse than Blender on a stated metric);
- peak memory measured on both sides.

Blender is GPL, so it is a black box here: we only time it through its public Python API and read its user manual, never its source.

Status key: **works** (shipped, on the board or tested), **partial** (some of it), **experimental** (may change), **missing**, **planned** (next wave).

## First wave (in progress): textures, UVs, hair, cloth

| Area | Feature | Status |
|---|---|---|
| UVs | Automatic unwrap (LSCM/ARAP charts) + packing, vs Smart UV Project | works |
| UVs | Planar / project unwrap | works |
| UVs | Hand-marked seams (mark/clear, seams from islands, kept in sessions and glTF), pins, relax (Minimize Stretch) | works |
| UVs | Stitch, align / straighten islands | works |
| UVs | Lightmap pack (second UV layer, no overlap, padding in texels) | works |
| UVs | Texel density: measure, equalise, set (across objects) | works |
| UVs | UDIM tile layout (balance or keep tiles) | works |
| Textures | Materials in glTF: PBR factors, emissive (+ strength), alpha mask/blend, double-sided; import and export | works |
| Textures | PBR texture maps (base colour, metallic-roughness, normal, occlusion, emissive), texture transform, samplers; images embedded or external, round trip keeps image bytes | works |
| Textures | Vertex colours: paint by faces/vertices/selection, linear and radial gradients, glTF COLOR_0 | works |
| Textures | Baking: ambient occlusion, normal (high to low), curvature, lightmaps | planned |
| Hair | Hair cards | experimental |
| Hair | Hair strands (curves) on any mesh, guide + interpolated children | planned |
| Hair | Grooming: comb, cut, clump, frizz, curl, length | planned |
| Hair | Cards from strands; fur on any mesh; glTF export | planned |
| Hair | Draw hair on a surface: painted density/length/width/clump/direction maps, and brush strokes (add, comb, cut, grow, puff, smooth) | planned |
| Cloth | Garment fitting, poke-through removal | experimental |
| Cloth | Cloth simulation: drape, pinning, collision with a body, self-collision | planned |

## Everything else

| Area | Feature | Status |
|---|---|---|
| Primitives | cube, UV sphere, cylinder, cone, torus, capsule, grid | works |
| Primitives | ico sphere, circle | missing |
| Mesh editing | extrude, inset, bevel (edges, vertices), loop cut, subdivide, mirror, merge by distance, delete faces, solidify, displace | works |
| Mesh editing | knife / bisect, bridge loops, fill / grid fill, dissolve, edge/vertex slide, smooth / relax, separate, triangulate / tris-to-quads, symmetrize, convex hull, spin/screw, proportional editing | missing |
| Booleans | union, difference, intersection (exact, watertight) | works |
| Shapes | sweep, pipe, revolve (lathe), loft, helix, thread, 3D text (TTF) | works |
| Curves | Bezier / NURBS curves with bevel and extrude; text on curve | missing |
| Modifiers | stack: subdivide, mirror, bevel, array, solidify | works |
| Modifiers | lattice, simple deform (bend/twist/taper), curve deform, smooth, cast, wave, weld, wireframe, skin, remesh, live boolean/decimate/shrinkwrap | missing |
| Normals | shade smooth/flat, auto-smooth, sharp edges, custom/weighted normals | partial |
| Decimate | quadric edge collapse, keeps UV seams and skin weights | works |
| Retopology | quad remesh for scans and AI meshes | missing |
| Sculpt | brushes, multires | missing |
| Procedural | parametric props in one call: chair, table, barrel, crate, house (no Blender built-in) | works |
| Procedural | scatter points on surfaces, instancing, linked duplicates | missing |
| Rigging | skeletons, automatic skin weights, weight transfer, posing | works |
| Rigging | constraints (IK, copy/track/limit), weight editing tools, shape keys | missing |
| Animation | keyframes, actions, glTF export of skins/animations/morph targets | missing |
| Physics | rigid bodies (settle props), soft bodies | missing |
| Placement | place on surface, align, contact / floating checks, shrinkwrap, snap | works |
| Scene | hierarchy / parenting, collections, empties, cameras and lights in export | missing |
| Files | glTF / OBJ / STL import; glTF / STL export | works |
| Files | OBJ / PLY / 3MF export; FBX (open readers only); USD | missing |
| Session | undo/redo, checkpoints, tags, named selectors, budgets | works |
| Browser | the same commands as WebAssembly, CPU only | works |

Missing something you need? [Open an issue](https://github.com/PartiiGames/meshforge/issues) and tell us what you model in Blender today.
