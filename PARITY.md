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
| Textures | PBR texture maps (base colour, metallic-roughness, normal, occlusion, emissive, anisotropy via KHR_materials_anisotropy), texture transform, samplers; images embedded or external, round trip keeps image bytes | works |
| Textures | Vertex colours: paint by faces/vertices/selection, linear and radial gradients, glTF COLOR_0 | works |
| Textures | Baking: ambient occlusion (`bake_ao`), normal + height high to low (`bake_normal`), curvature (`bake_curvature`), thickness (`bake_thickness`), lightmaps (`bake_lightmap`, sun/point/emissive, bounces) | works (classroom-scale scene row pending) |
| Textures | Procedural textures: noise, Voronoi, wave, gradient, brick, checker; layered recipes; presets; height to normal / AO / edge wear; seamless | partial (library + `generate_texture`, tile or triplanar onto mesh UVs; mesh-curvature wear planned) |
| Hair | Hair cards | experimental |
| Hair | Hair strands (curves) on any mesh, guide + interpolated children (`hair_generate`, `hair_interpolate`; masks by faces, tags, selection, vertex groups; width taper, melanin/colour per strand) | works |
| Hair | Strands in glTF (`LINES` primitive with radius and colour attributes) | works |
| Hair | Strands drawn in `meshforge preview` (CPU strand renderer: Chiang fibre model, deep opacity shadows, scored against Cycles in bench-hair-look) | works |
| Hair | Grooming: trim/grow, smooth, straighten, clump, frizz, curl, comb (direction or flow field), width and melanin per strand (`hair_trim` ... `hair_set_attributes`) | works |
| Hair | Painted groom maps (density, length, width, melanin, comb flow from vertex groups; density, length, strength and comb flow from image textures in the surface's UVs) and brush strokes (`hair_stroke`: add, delete, density, comb, snake hook, grow/shrink, cut, pinch, puff, smooth, slide, selection paint; masks on every brush) | works |
| Hair | Cards from strands; fur on any mesh | partial: `hair_cards` command (clustered LODs, atlas UVs, tangents, glTF; `bake`: colour + alpha and flow textures and a material in the glTF); `hair_fur` command: fur shells (per-layer alpha-tested materials on one tiling texture) and fins on any mesh, textures generated, exported to glTF |
| Cloth | Garment fitting, poke-through removal | experimental |
| Cloth | Cloth simulation: drape, pinning, collision with static meshes, self-collision (`cloth_simulate`, XPBD; hanging, sphere, Cusick and table-cloth rows on the board) | partial |
| Cloth | Animated and deforming colliders (skinned or keyed), pins bound to a moving surface | partial: per-frame poses, linear within a frame; no per-frame cache output from the command |
| Cloth | Garment drape on a character | partial: bench drape plan (coarse proxy + follow, rest exclusion, layer clearance; `cloth_drape_body_poncho_5k_cq5_plan`), no library API yet. Not Blender's equal: compression is worse (p95 7.72 % vs 2.09 %, from the follow; the relax that fixes it is not in the row); show-through is not like for like (ours keeps a 13 mm clearance from the base layer; Blender with the layer as a collider gets 0.5 %); the neckline is wide and does not gather like Blender's (11.5 vs 7.7 cm radius); coarse proxies miss box edges |

## Everything else

| Area | Feature | Status |
|---|---|---|
| Primitives | cube, UV sphere, cylinder, cone, torus, capsule, grid | works |
| Primitives | ico sphere (subdivisions), circle (n-gon or triangle fan fill; no wire-only circle: meshes hold faces) | works |
| Mesh editing | extrude, inset, bevel (edges, vertices), loop cut, subdivide, mirror, merge by distance, delete faces, solidify, displace | works |
| Mesh editing | bisect (plane cut, clear inner/outer, fill), fill (n-gon / beauty triangles / fan; each rim of an open tube gets its own cap), grid fill (span, offset); UVs carried onto new faces | works |
| Mesh editing | bridge edge loops: closed boundary loops, open edge chains, or two face regions (tunnels); cuts, twist, merge, interpolation (linear, path, surface) with smoothness, profile factor and shape (path curves are circular arcs where they fit, closer to a true bend than Blender's) | works |
| Mesh editing | dissolve faces / edges / vertices (border vertices too), limited dissolve (angle; delimit by normal, material, seam, sharp, UV) | works |
| Mesh editing | smooth vertices (factor, repeat, axes, pin boundary, preserve volume, Taubin), separate (selected, loose parts, material), triangulate (quad and n-gon methods) / tris to quads (thresholds, seam / sharp / material / UV / colour delimits), symmetrize, convex hull (exact), spin / screw (on faces; no wire-edge profiles; right-handed angle, the opposite sign of Blender's Spin) | works |
| Mesh editing | knife (line over the surface or projected, open or closed; ends trimmed, extended, or kept with `join`), knife project (another object's outline along a direction, visible faces or through). Gap: visible-only cuts decide per piece by its middle, so a cut does not stop at the edge of what hides it | partial |
| Mesh editing | edge slide and vertex slide (factor, even, flipped, clamp, correct UVs), proportional editing (radius; smooth, sphere, root, inverse square, sharp, linear, constant; connected only) | works (no random falloff) |
| Booleans | union, difference, intersection (exact, watertight) | works |
| Shapes | sweep, pipe, revolve (lathe), loft, helix, thread, 3D text (TTF) | works |
| Curves | Bezier (auto, vector, aligned, free handles), poly and NURBS splines (order, weights, endpoint, cyclic) with tilt and radius per point; minimum, Z-up and Y-up twist; bevel, extrude, custom profile, taper, caps, fill with holes, UVs along the length; text on a curve. Gaps: bevel start / end mapping, half fill, tangent twist, twist smoothing, tilt / radius interpolation choices, NURBS surfaces, converting a mesh to a curve | works |
| Modifiers | stack: subdivide, mirror, bevel, array, solidify, wireframe (thickness, offset, even, relative, replace original, boundary), live boolean (union, difference, intersection with another object's evaluated mesh, by name; operand edits re-evaluate; renames follow; cycles refused), live shrinkwrap (nearest surface point, project along an axis or normal with cull and limit, nearest vertex; on surface / inside / outside / outside surface / above surface) | works |
| Modifiers | deform: simple deform (twist, bend, taper, stretch; limits, origin point and rotation, locks), lattice (2..=64 points per axis; B-spline, linear, Catmull-Rom, cardinal; points by offset or position), wave (time, speed, start, falloff, lifetime, along normals); vertex positions within float rounding of headless Blender's | works (no vertex groups, no lattice object of its own: the lattice lives in the modifier; wave has no texture) |
| Modifiers | weld (all, connected; seams and sharp edges kept), smooth (factor, repeat, axes), cast (sphere, cylinder, cuboid; factor, radius, size, size from radius, axes, centre), as Blender's, positions matched against Blender 5.0.1. Gaps: vertex groups, weld's only-loose-edges, cast's control-object rotation and scale, Laplacian Smooth and Corrective Smooth | works |
| Modifiers | remesh (voxel; adaptivity, projection onto the source; vertex colours, weights, shape keys and materials carried over, approximately without projection; also an op), decimate (collapse, live), skin (skeleton as points and edges, a radius per point; the op also makes the skeleton and weights). Worse than Blender in distance to the input: projected remesh (0.782 / 0.742%) and decimate to 10% (1.158 / 0.970%). Face counts differ on fine remeshes of noise (+7%), projected ones (-3%) and skin (-10%). Gaps: Remesh's Blocks, Smooth and Sharp modes; Decimate's Un-Subdivide and Planar modes, vertex group and symmetry as a modifier; Skin's X/Y radii, branch smoothing and loose marks | works |
| Modifiers | curve deform (six axes, stretch, bounds; no vertex group) | works |
| Modifiers | shrinkwrap's target normal project, wireframe's crease and material offset | missing |
| Normals | shade smooth/flat, auto-smooth by angle, mark/clear sharp (from seams, by angle), weighted normals, recalculate outside/inside, flip, custom normals (direction, transfer from a mesh) with glTF export | works (auto smooth is static, not a live modifier) |
| Decimate | quadric edge collapse, keeps UV seams and skin weights | works |
| Retopology | quad remesh for scans and AI meshes | missing |
| Sculpt | brushes, multires | missing |
| Procedural | parametric props in one call: chair, table, stool, barrel, crate, house, fence, lamp post, staircase, bridge, potion bottle, sword, axe, shield, seeded tree and rock, treasure chest, lantern, boat, market stall, well; a car (`vehicle`) and a dog, cat or fox with skeleton, idle and walk (`animal`) (no Blender built-in) | works |
| Procedural | scatter copies on a surface (random by area, Poisson-disk; seeded; density from vertex groups, tags or a selection; align to normal, spin, tilt, scale ranges; several sources with weights) as instances or one real mesh; linked duplicates (one mesh in memory and in glTF; an edit changes all or makes a single user) | works (no node graph: one command; previews and polygon files write every copy out, within the face budget; moving large hierarchies is slower than Blender: 0.81x with linked meshes, 0.35x with own ones) |
| Rigging | skeletons, automatic skin weights, weight transfer, posing | works |
| Rigging | shape keys: add (basis, mix, from another object), value / slider / mute / relative-to, apply, remove, mirror by position | works |
| Rigging | weight editing: normalize all (with locked joints), limit total, clean (keep single), smooth (all joints or one group, within a selection); vertex groups by hand: assign (replace / add / subtract), remove from, remove; weight layers (groups no joint deforms): add, rename, assign, smooth, clean, remove; binding an unskinned prop to one joint | works |
| Rigging | weight mirror (swap, or copy one side; left and right joints by name), invert, levels, quantize | works |
| Rigging | more weight tools: gradient, smooth expand/contract, mirror by topology, renaming a joint's group per object, weight-paint brushes | missing |
| Rigging | constraints on joints: copy location / rotation / scale / transforms, limit location / rotation / scale, damped track, track to, stretch to, child of; influence, world / pose / local space, joint, point or object targets | works |
| Rigging | inverse kinematics: two joints in closed form with a pole, longer chains with per-joint angle limits and optional stretch | works |
| Rigging | bake constraints into an action (exports to glTF) | works |
| Rigging | more constraints: keyed influence (IK/FK switching), constraints on objects, spline IK, transformation, limit distance, floor, maintain volume, armature, action, drivers | missing |
| Animation | keyframes on joints (TRS), object transforms and shape-key weights; linear, step and cubic; named actions; sample an action onto the mesh | works |
| Animation | glTF export and import of skins, morph targets (position and normal offsets) and animations, lossless round trip | works |
| Animation | NLA (action strips, blending), drivers, F-curve modifiers, Bezier handles you place yourself | missing |
| Physics | rigid bodies (settle props), soft bodies | missing |
| Placement | place on surface, align, contact / floating checks, shrinkwrap, snap | works |
| Scene | per-object hide from export (render visibility: `set_visibility`; hidden cutters stay boolean operands; `include_hidden` on export) | works (no separate viewport flag: viewers choose) |
| Scene | parenting (keep transform or not, cycles refused), empties, local and world transforms, origins, collections (flat, not nested), cameras and lights; kept in glTF export and import | works (skinned objects and objects with an animated transform are exported as roots, in place; an animated scatter set that was stretched loses its copies' shear in the file; hair has no transform) |
| Files | glTF / OBJ / STL / PLY import; glTF (with `KHR_lights_punctual`, `EXT_mesh_gpu_instancing`), OBJ + MTL, PLY, STL, 3MF export | works (OBJ import reads no materials; OBJ, PLY and 3MF exports hold plain colours, no textures; PLY export takes twice as long as Blender's) |
| Files | FBX (open readers only); USD | missing |
| Session | undo/redo, checkpoints, tags, named selectors, budgets | works |
| Browser | the same commands as WebAssembly, CPU only | works |

Missing something you need? [Open an issue](https://github.com/PartiiGames/meshforge/issues) and tell us what you model in Blender today.
