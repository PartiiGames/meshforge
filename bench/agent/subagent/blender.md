## Blender reference

### The `call` step

The input is a Python script, run inside Blender {blender_version} in background mode (`blender -b --python`) on a persistent scene. The output is everything the script printed (stdout), then `exit: ok`, or the Python traceback and `exit: error`. Each call runs as a short job on a build machine and usually takes 10-60 seconds.

- The scene starts empty: no default cube, camera or light. It is saved after every script that finishes without an exception, with all objects, meshes, modifiers and materials.
- A script that raises an exception changes nothing: the next call starts from the scene as it was before the failing call. Read the traceback, fix the script and run it again.
- These names are already imported: `bpy`, `bmesh`, `math`, `mathutils`, `Vector`, `Matrix`, `Euler`. There is no window, viewport or 3D cursor; scripts must not need a user interface. Print what you want to see.
- Blender is Z-up. The exporter turns Blender +Z into the file's +Y (up), so build with Z up and the ground at z = 0. X and Y are horizontal.
- Every mesh object in the scene is exported with its modifiers applied and its object transform (location, rotation, scale) baked in. Cameras, lights and empties are ignored. Delete cutters and helpers: `bpy.data.objects.remove(obj, do_unlink=True)`.
- Functions you define in one call do not exist in the next call: define the helpers you need in each script.

### bpy for modelling

This is a working subset of the Blender Python API for building meshes from scripts in background mode. Units are Blender units (the task says what one unit means). Angles are radians (`math.radians(30)`).

### Two ways to build geometry

1. **Operators** (`bpy.ops.mesh.primitive_*_add`) create a new object at once. In background mode they work for adding primitives and for object-level operators when the target object is active and selected (see "Context"). Avoid edit-mode operators (`bpy.ops.mesh.*` other than `primitive_*_add`): they need an edit-mode context and are fragile without a viewport.
2. **Data API + bmesh** (recommended for anything non-trivial): build or edit a `bmesh.types.BMesh` in memory, write it to a mesh datablock, link an object. Fully deterministic, no context needed.

### Primitive operators

Each adds one object, makes it the active object and returns `{'FINISHED'}`. Get the object with `bpy.context.active_object`. `location`, `rotation` (Euler radians) and `scale` set the object transform; `size`, `radius`, `depth` etc. set the mesh itself.

```python
bpy.ops.mesh.primitive_cube_add(size=2.0, location=(0, 0, 1))                 # 2x2x2, mesh centred on its origin
cube = bpy.context.active_object
bpy.ops.mesh.primitive_cylinder_add(vertices=32, radius=0.5, depth=2.0, end_fill_type='NGON', location=(0, 0, 1))
bpy.ops.mesh.primitive_cone_add(vertices=16, radius1=0.6, radius2=0.0, depth=1.4, location=(0, 0, 0.7))
bpy.ops.mesh.primitive_uv_sphere_add(segments=32, ring_count=16, radius=0.5, location=(0, 0, 0.5))
bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=2, radius=0.5)
bpy.ops.mesh.primitive_torus_add(major_radius=0.4, minor_radius=0.12, major_segments=24, minor_segments=12)
bpy.ops.mesh.primitive_plane_add(size=1.0)                                     # open: one quad, not a solid
bpy.ops.mesh.primitive_circle_add(vertices=32, radius=1.0, fill_type='NOTHING') # open ring of edges
```

Cylinders and cones lie along their local Z axis, centred on the origin: a cylinder of `depth` 2 spans z = -1..1. Primitive meshes are closed and wound outward (except plane, grid and circle). `end_fill_type`: `'NGON'` (one cap face), `'TRIFAN'`, or `'NOTHING'` (open ends). Renaming: `obj.name = "seat"; obj.data.name = "seat"`.

### Mesh from data

```python
def make_object(name, verts, faces):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)   # verts: [(x,y,z)], faces: [(i,j,k,...)] counter-clockwise seen from outside
    me.validate()
    me.update()
    obj = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(obj)
    return obj
```

### bmesh: build, edit, write back

```python
bm = bmesh.new()
bmesh.ops.create_cube(bm, size=1.0)                                   # unit cube centred at origin
bmesh.ops.create_cone(bm, cap_ends=True, cap_tris=False, segments=32, radius1=0.5, radius2=0.5, depth=1.0)   # cylinder when radius1 == radius2
bmesh.ops.create_uvsphere(bm, u_segments=24, v_segments=12, radius=0.5)
bmesh.ops.create_icosphere(bm, subdivisions=2, radius=0.5)
bmesh.ops.create_circle(bm, cap_ends=True, segments=32, radius=0.5)  # flat disc (open: one face)
bmesh.ops.create_grid(bm, x_segments=4, y_segments=4, size=1.0)
me = bpy.data.meshes.new("part")
bm.to_mesh(me)
bm.free()
obj = bpy.data.objects.new("part", me)
bpy.context.scene.collection.objects.link(obj)
```

Several `create_*` calls on one bmesh add separate shells to the same mesh. Each `create_*` returns `{"verts": [...]}` with the new vertices, so you can move just those:

```python
ret = bmesh.ops.create_cube(bm, size=1.0)
bmesh.ops.scale(bm, vec=(0.06, 0.06, 0.72), verts=ret["verts"])
bmesh.ops.translate(bm, vec=(0.6, 0.35, 0.36), verts=ret["verts"])
```

Transform helpers: `bmesh.ops.translate(bm, vec=, verts=)`, `bmesh.ops.scale(bm, vec=, space=Matrix(), verts=)`, `bmesh.ops.rotate(bm, cent=(0,0,0), matrix=Matrix.Rotation(angle, 3, 'Z'), verts=)`, `bm.transform(matrix4)` (whole mesh). `create_*` ops also take `matrix=Matrix.Translation((x, y, z))` to place the shell directly.

Editing an existing object's mesh:

```python
bm = bmesh.new()
bm.from_mesh(obj.data)
# ... edit ...
bm.to_mesh(obj.data)
obj.data.update()
bm.free()
```

Lookup tables after adding or removing elements: `bm.verts.ensure_lookup_table()` (same for `bm.edges`, `bm.faces`) before indexing `bm.verts[i]`.

### Useful bmesh operators

| operator | does |
|---|---|
| `bmesh.ops.extrude_face_region(bm, geom=faces)` | extrudes faces as a region; returns `{"geom": [...]}`, move the new verts with `translate`, then delete the original `faces` |
| `bmesh.ops.extrude_discrete_faces(bm, faces=faces)` | extrudes each face on its own; returns `{"faces": [...]}` |
| `bmesh.ops.extrude_edge_only(bm, edges=edges)` | extrudes edges into new faces |
| `bmesh.ops.inset_region(bm, faces=faces, thickness=0.02, depth=0.0)` | insets a face region |
| `bmesh.ops.inset_individual(bm, faces=faces, thickness=0.02, depth=0.0)` | insets each face |
| `bmesh.ops.bevel(bm, geom=edges, offset=0.01, segments=3, profile=0.5, affect='EDGES', clamp_overlap=True)` | bevels or rounds edges (`affect='VERTICES'` for corners); `geom` should list the edges (and may include their verts) |
| `bmesh.ops.delete(bm, geom=faces, context='FACES')` | deletes; `context` is `'VERTS'`, `'EDGES'`, `'FACES'`, `'FACES_ONLY'`, `'EDGES_FACES'`, `'FACES_KEEP_BOUNDARY'` |
| `bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)` | merges vertices closer than `dist` (welds seams) |
| `bmesh.ops.recalc_face_normals(bm, faces=bm.faces)` | makes winding consistent and outward on closed shells |
| `bmesh.ops.reverse_faces(bm, faces=faces)` | flips faces |
| `bmesh.ops.subdivide_edges(bm, edges=edges, cuts=1, use_grid_fill=True)` | subdivides |
| `bmesh.ops.bisect_plane(bm, geom=bm.verts[:]+bm.edges[:]+bm.faces[:], plane_co=(0,0,0), plane_no=(1,0,0), clear_inner=True)` | cuts along a plane, optionally removes one side (leaves an opening; fill with `holes_fill` / `edgeloop_fill`) |
| `bmesh.ops.holes_fill(bm, edges=bm.edges, sides=0)` | fills boundary holes with faces |
| `bmesh.ops.edgeloop_fill(bm, edges=edges)` | fills closed edge loops |
| `bmesh.ops.bridge_loops(bm, edges=edges)` | bridges two edge loops with faces |
| `bmesh.ops.spin(bm, geom=profile_geom, cent=(0,0,0), axis=(0,0,1), angle=2*math.pi, steps=32, use_merge=True, use_duplicate=False)` | lathe: sweeps a profile around an axis; with a full turn, `use_merge=True` closes the seam |
| `bmesh.ops.convex_hull(bm, input=bm.verts)` | convex hull of points (closed if the input is 3D) |
| `bmesh.ops.triangulate(bm, faces=bm.faces)` | triangulates |
| `bmesh.ops.dissolve_limit(bm, angle_limit=math.radians(1), verts=bm.verts, edges=bm.edges)` | merges coplanar faces |
| `bmesh.ops.solidify(bm, geom=faces, thickness=0.01)` | thickens faces into a shell |

A lathe for round, symmetric parts (bottles, barrels, shafts): give the profile as a polyline in the XZ plane from the axis out and back to the axis, then spin it a full turn. Ends that touch the axis close up after `remove_doubles`:

```python
bm = bmesh.new()
prof = [(0, 0, 0), (0.3, 0, 0), (0.32, 0, 0.45), (0.3, 0, 0.9), (0, 0, 0.9)]   # (radius, 0, height)
vs = [bm.verts.new(p) for p in prof]
es = [bm.edges.new((vs[i], vs[i + 1])) for i in range(len(vs) - 1)]
bmesh.ops.spin(bm, geom=vs + es, cent=(0, 0, 0), axis=(0, 0, 1), angle=2 * math.pi, steps=32, use_merge=True)
bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-6)
bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
```

### Picking geometry in bmesh

bmesh has no persistent selection you need to manage: pick elements with Python and pass them to operators.

```python
up = Vector((0, 0, 1))
top_faces = [f for f in bm.faces if f.normal.dot(up) > math.cos(math.radians(10))]   # faces facing +Z within 10 degrees
low_verts = [v for v in bm.verts if v.co.z < 0.01]                                   # vertices near the ground
in_box = [f for f in bm.faces if all(lo <= c <= hi for c, lo, hi in zip(f.calc_center_median(), (-1, -1, 0.9), (1, 1, 2)))]
sharp = [e for e in bm.edges if e.is_manifold and e.calc_face_angle(0) > math.radians(30)]   # edges sharper than 30 degrees
ring = {v for f in top_faces for v in f.verts}                                       # vertices of those faces
grown = {g for f in top_faces for v in f.verts for g in v.link_faces}                # faces sharing a vertex (grow by one ring)
```

Element data: `v.co` (Vector, local space), `v.normal`, `v.link_edges`, `v.link_faces`; `e.verts`, `e.link_faces`, `e.is_boundary`, `e.is_manifold`, `e.calc_length()`, `e.calc_face_angle(fallback)`; `f.verts`, `f.edges`, `f.normal`, `f.calc_area()`, `f.calc_center_median()`, `f.material_index`, `f.smooth`. Call `bm.normal_update()` after moving vertices and before reading normals.

Example: a crate with a raised lid panel and rounded vertical edges, built in one bmesh.

```python
bm = bmesh.new()
bmesh.ops.create_cube(bm, size=1.0, matrix=Matrix.Translation((0, 0, 0.5)))
top = [f for f in bm.faces if f.normal.z > 0.9]
bmesh.ops.inset_region(bm, faces=top, thickness=0.08, depth=0.0)          # the inner face stays in `top`
ret = bmesh.ops.extrude_face_region(bm, geom=top)
new_verts = [g for g in ret["geom"] if isinstance(g, bmesh.types.BMVert)]
bmesh.ops.translate(bm, vec=(0, 0, 0.04), verts=new_verts)
bmesh.ops.delete(bm, geom=top, context='FACES')                           # the faces under the extrusion
vertical = [e for e in bm.edges if abs((e.verts[0].co - e.verts[1].co).normalized().z) > 0.99 and e.calc_length() > 0.9]
bmesh.ops.bevel(bm, geom=vertical, offset=0.03, segments=3, profile=0.5, affect='EDGES', clamp_overlap=True)
bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
me = bpy.data.meshes.new("crate"); bm.to_mesh(me); bm.free()
crate = bpy.data.objects.new("crate", me); bpy.context.scene.collection.objects.link(crate)
report(crate)
```

`extrude_face_region` does not delete the faces you extrude: on a closed mesh, delete them afterwards (as above), or they stay inside as extra faces and the mesh is no longer manifold.

### Precision and size

- Blender stores coordinates as 32-bit floats. Exact dimensions need exact construction: compute vertex positions directly rather than nudging by eye, and check with `report()`.
- Regular polygons: a cylinder with n vertices has its first vertex on the local +X axis. Its width across flats is `2 * r * cos(pi / n)`; to get a hexagon with flats facing +-X, rotate it by 30 degrees about Z, or build the vertices yourself.
- A polygonal circle of radius r has area `0.5 * n * r^2 * sin(2*pi/n)`; with 32 or more segments that is within 0.7 % of the true circle.
- Triangle budgets: an n-sided cylinder with n-gon caps is 4n - 4 triangles once triangulated; a UV sphere with s segments and r rings is about 2 s (r - 1).

### Errors you will see

| message (excerpt) | meaning and fix |
|---|---|
| `AttributeError: 'NoneType' object has no attribute ...` after an operator | the operator did not create or find an object; check its arguments or use the data API |
| `RuntimeError: Operator bpy.ops.... .poll() failed, context is incorrect` | the operator needs a viewport or an active/selected object; use `temp_override` or the bmesh / data-API route |
| `TypeError: ... keyword "..." unrecognized` | a wrong argument name; check the tables above |
| `ReferenceError: StructRNA of type Object has been removed` | the object was deleted; look it up again by name |
| `ValueError: ... bmesh ... has been freed` / `invalid` | the bmesh was freed or its elements went stale after `delete`; rebuild the element list |
| `IndexError: BMElemSeq[index]: outdated internal index table` | call `bm.verts.ensure_lookup_table()` (or edges / faces) after adding or removing elements |
| `KeyError: 'bpy_prop_collection[key]: key "..." not found'` | no object, mesh, node or input with that name; list the names you have |
| Boolean result unchanged | the cutter misses the object, or it was deleted before applying the modifier |
| Boolean result empty or with holes | an operand is open or inside-out; check both with `report()` first |

Script output is cut at the limit stated above: print summaries (counts, bounding boxes), not every vertex.

### Working across calls

The scene persists between calls, but Python state does not: every script starts with fresh globals (plus the pre-imported names). Patterns that keep multi-call work safe:

- **Look objects up by name** at the start of a script: `plate = bpy.data.objects["plate"]`. Keep names unique and meaningful (`leg_fl`, `drill_1`); Blender appends `.001` to a name that is taken, so check `obj.name` after creating.
- **Make scripts re-runnable**: delete what the script is about to build before building it, so a retry after a fix does not leave duplicates:

```python
for name in ("seat", "back"):
    old = bpy.data.objects.get(name)
    if old:
        bpy.data.objects.remove(old, do_unlink=True)
```

- **Clean orphan data** after deleting many objects (optional): `bpy.data.orphans_purge(do_recursive=True)`.
- **List the scene** to see where you are:

```python
dg = bpy.context.evaluated_depsgraph_get()
for o in bpy.context.scene.objects:
    if o.type == 'MESH':
        ev = o.evaluated_get(dg)
        corners = [o.matrix_world @ Vector(c) for c in ev.bound_box]
        lo = [min(c[i] for c in corners) for i in range(3)]; hi = [max(c[i] for c in corners) for i in range(3)]
        print(o.name, len(ev.data.polygons), "faces", [round(v, 4) for v in lo], [round(v, 4) for v in hi],
              [m.type for m in o.modifiers])
```

### Patterns and repeats

Repeated parts are copies placed by a loop; copies may share mesh data (`obj.copy()` without copying `data`) when they never get edited separately.

```python
import itertools
src = bpy.data.objects["post"]
for i, (x, y) in enumerate(itertools.product((-1, 1), (-1, 1))):
    o = src.copy()                      # shares src.data: same mesh, own transform
    o.name = f"post_{i}"
    o.location = (x * 0.5, y * 0.3, src.location.z)
    bpy.context.scene.collection.objects.link(o)
```

Radial patterns: place copies with `Matrix.Rotation(2 * math.pi * k / n, 4, 'Z') @ Matrix.Translation((r, 0, 0))` as their `matrix_world`, or rotate vertices in bmesh with `bmesh.ops.rotate(bm, cent=(0, 0, 0), matrix=Matrix.Rotation(a, 3, 'Z'), verts=ret["verts"])`. The `ARRAY` modifier with `use_object_offset = True` and an empty rotated by 360/n degrees as `offset_object` gives a live radial array.

Many cutters at once: put them in one collection and use a single boolean with `operand_type = 'COLLECTION'`:

```python
cutters = bpy.data.collections.new("cutters")
bpy.context.scene.collection.children.link(cutters)
for k in range(4):
    a = 2 * math.pi * k / 4
    bpy.ops.mesh.primitive_cylinder_add(vertices=24, radius=0.05, depth=1.0, location=(0.3 * math.cos(a), 0.3 * math.sin(a), 0))
    c = bpy.context.active_object
    for coll in c.users_collection:
        coll.objects.unlink(c)
    cutters.objects.link(c)
mod = disc.modifiers.new("holes", 'BOOLEAN')
mod.operation = 'DIFFERENCE'; mod.operand_type = 'COLLECTION'; mod.collection = cutters; mod.solver = 'EXACT'
apply_modifiers(disc)
for c in list(cutters.objects):
    bpy.data.objects.remove(c, do_unlink=True)
bpy.data.collections.remove(cutters)
```

Unions: a `'UNION'` boolean merges two closed solids into one closed shell (needed only when the task asks for one solid; touching or overlapping separate parts are fine otherwise).

### Shapes from profiles

- **Prism from a 2D outline** (any polygon): make the outline as a face in the XY plane, extrude it along Z, and delete nothing (the bottom face stays, the top face is the extruded copy):

```python
def prism(name, outline_xy, height, z0=0.0):
    bm = bmesh.new()
    vs = [bm.verts.new((x, y, z0)) for x, y in outline_xy]   # counter-clockwise seen from above
    f = bm.faces.new(vs)
    ret = bmesh.ops.extrude_face_region(bm, geom=[f])
    top = [g for g in ret["geom"] if isinstance(g, bmesh.types.BMVert)]
    bmesh.ops.translate(bm, vec=(0, 0, height), verts=top)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    me = bpy.data.meshes.new(name); bm.to_mesh(me); bm.free()
    o = bpy.data.objects.new(name, me); bpy.context.scene.collection.objects.link(o)
    return o
```

  Here the original face is kept on purpose: it becomes the bottom cap. (On a closed mesh, as in the crate example, the extruded faces must be deleted instead.)
- **Lathe** (round parts): see `bmesh.ops.spin` above, or the `SCREW` modifier on a profile mesh.
- **Rounded boxes**: a cube with a `BEVEL` modifier (`segments` 3-4, `limit_method 'ANGLE'`), applied, or `bmesh.ops.bevel` on all edges.
- **Tapered shapes**: a cone with `radius2 > 0` is a frustum; scale the top vertices of a cube (`bmesh.ops.scale` on the verts with the highest z) for a tapered box.
- **Organic blobs**: an icosphere (subdivisions 1-2) scaled non-uniformly, or a few overlapping ones; keep each one closed.

### Normals and shading

- Face normals follow the winding: counter-clockwise seen from outside means the normal points out. Mesh primitives are already outward; hand-built faces and mirrored or negatively scaled objects may not be. `bmesh.ops.recalc_face_normals` fixes a closed shell.
- A negative object scale (mirroring by `scale.x = -1`) flips the winding in world space; bake it with `obj.data.transform(obj.matrix_basis)` and then recalculate normals.
- Smooth versus flat shading changes only the look, not the geometry or the checks.

### Modifiers

Modifiers are a non-destructive stack on an object (`obj.modifiers`), evaluated in order. The exporter applies them, so you may leave them on, but measuring the evaluated result or applying them is often clearer.

```python
mod = obj.modifiers.new(name="Bevel", type='BEVEL')
mod.width = 0.01; mod.segments = 3; mod.limit_method = 'ANGLE'; mod.angle_limit = math.radians(30)
```

| type | key settings |
|---|---|
| `'BOOLEAN'` | `operation` (`'DIFFERENCE'`, `'UNION'`, `'INTERSECT'`), `object` (the other mesh object) or `operand_type='COLLECTION'` + `collection`, `solver` (`'EXACT'` is robust to coplanar faces; `'FLOAT'` is faster; newer builds also offer `'MANIFOLD'`). Operands should be closed. |
| `'BEVEL'` | `width`, `segments`, `profile` (0.5 round), `limit_method` (`'NONE'`, `'ANGLE'`, `'WEIGHT'`), `angle_limit`, `affect` (`'EDGES'`, `'VERTICES'`), `harden_normals` |
| `'SOLIDIFY'` | `thickness`, `offset` (-1 inward, 1 outward), `use_even_offset`, `use_rim` (closes the rim, default on) |
| `'MIRROR'` | `use_axis = (True, False, False)`, `use_bisect_axis`, `use_clip`, `use_mirror_merge`, `merge_threshold`, `mirror_object` |
| `'ARRAY'` | `count`, `use_relative_offset` + `relative_offset_displace = (1, 0, 0)`, `use_constant_offset` + `constant_offset_displace = (0.2, 0, 0)`, `use_merge_vertices` |
| `'SUBSURF'` | `levels`, `render_levels` (Catmull-Clark; each level x4 faces) |
| `'SCREW'` | lathe a profile object: `axis` (`'Z'`), `steps`, `render_steps`, `angle`, `screw_offset`, `use_merge_vertices` |
| `'WELD'` | `merge_threshold` |
| `'DECIMATE'` | `decimate_type` (`'COLLAPSE'`, `'DISSOLVE'`), `ratio` |
| `'TRIANGULATE'` | `quad_method`, `ngon_method` |
| `'DISPLACE'` | `strength`, `texture` |

Boolean example: drill a hole and remove the cutter.

```python
bpy.ops.mesh.primitive_cube_add(size=1.0, location=(0, 0, 0.5))
plate = bpy.context.active_object
bpy.ops.mesh.primitive_cylinder_add(vertices=32, radius=0.2, depth=2.0, location=(0, 0, 0.5))
drill = bpy.context.active_object
mod = plate.modifiers.new("hole", 'BOOLEAN')
mod.operation = 'DIFFERENCE'; mod.object = drill; mod.solver = 'EXACT'
apply_modifiers(plate)                     # helper below
bpy.data.objects.remove(drill, do_unlink=True)
```

A cutter left in the scene is exported as a part, and a boolean whose cutter is deleted before the modifier is applied does nothing. For many holes, apply each boolean in turn, or join the cutters into one object first.

### Applying modifiers without a viewport

The context-free way: evaluate the object and replace its mesh with the evaluated copy.

```python
def apply_modifiers(obj):
    dg = bpy.context.evaluated_depsgraph_get()
    me = bpy.data.meshes.new_from_object(obj.evaluated_get(dg))
    obj.modifiers.clear()
    old = obj.data
    obj.data = me
    if old.users == 0:
        bpy.data.meshes.remove(old)
```

The operator also works when the object is active: `with bpy.context.temp_override(object=obj, active_object=obj): bpy.ops.object.modifier_apply(modifier=mod.name)`.

### Objects and transforms

- `obj.location = (x, y, z)`, `obj.rotation_euler = (rx, ry, rz)` (radians, XYZ order), `obj.scale = (sx, sy, sz)`. `obj.matrix_world` is the full transform once the depsgraph is updated (`bpy.context.view_layer.update()`).
- Bake the object transform into the mesh: `obj.data.transform(obj.matrix_basis); obj.matrix_basis.identity()` (for objects without parents). Do this before booleans or measurements if you scaled an object, so dimensions in the mesh match the world.
- `obj.dimensions` is the world-axis size of the object's bounding box (scale included, rotation not); `obj.bound_box` gives 8 local corners: world corners are `[obj.matrix_world @ Vector(c) for c in obj.bound_box]`.
- Parenting: `child.parent = parent` (then `child.matrix_parent_inverse = parent.matrix_world.inverted()` to keep its place).
- Copy an object: `new = obj.copy(); new.data = obj.data.copy(); bpy.context.scene.collection.objects.link(new)`.
- Delete: `bpy.data.objects.remove(obj, do_unlink=True)`. List: `for o in bpy.context.scene.objects: print(o.name, o.type)`. Find: `bpy.data.objects.get("seat")`.
- Join objects into one (keeps separate shells): 

```python
def join(objs, name):
    target = objs[0]
    with bpy.context.temp_override(active_object=target, object=target, selected_objects=objs, selected_editable_objects=objs):
        bpy.ops.object.join()
    target.name = name
    return target
```

- Selection and active object for operators: `bpy.ops.object.select_all(action='DESELECT')`, `obj.select_set(True)`, `bpy.context.view_layer.objects.active = obj`.
- Smooth shading (look only): `for p in obj.data.polygons: p.use_smooth = True`.

### Materials (colour only; not scored, but nice for props)

```python
def material(name, rgb, metallic=0.0, roughness=0.6):
    mat = bpy.data.materials.get(name) or bpy.data.materials.new(name)
    mat.diffuse_color = (*rgb, 1.0)
    nt = getattr(mat, "node_tree", None)
    if nt and "Principled BSDF" in nt.nodes:
        b = nt.nodes["Principled BSDF"]
        b.inputs["Base Color"].default_value = (*rgb, 1.0)
        b.inputs["Metallic"].default_value = metallic
        b.inputs["Roughness"].default_value = roughness
    return mat

obj.data.materials.append(material("wood", (0.45, 0.28, 0.12)))
```

Per-face materials: append several, then set `poly.material_index` for each `obj.data.polygons` item.

### Measuring and checking

Run checks in the same script as the build, or in a separate call. Measure the evaluated mesh (modifiers applied) in world space:

```python
def report(obj):
    dg = bpy.context.evaluated_depsgraph_get()
    bm = bmesh.new()
    bm.from_object(obj, dg)             # evaluated mesh, modifiers applied
    bm.transform(obj.matrix_world)
    boundary = sum(1 for e in bm.edges if e.is_boundary)
    nonmanifold = sum(1 for e in bm.edges if not e.is_manifold)
    tris = sum(len(f.verts) - 2 for f in bm.faces)
    vol = bm.calc_volume(signed=True)   # > 0 when closed and wound outward
    xs = [v.co.x for v in bm.verts]; ys = [v.co.y for v in bm.verts]; zs = [v.co.z for v in bm.verts]
    euler = len(bm.verts) - len(bm.edges) + len(bm.faces)
    print(obj.name, "tris", tris, "boundary", boundary, "nonmanifold", nonmanifold, "volume", round(vol, 4),
          "euler", euler, "min", (min(xs), min(ys), min(zs)), "max", (max(xs), max(ys), max(zs)))
    bm.free()
```

- **Closed:** no boundary edges and every edge manifold (shared by exactly two faces).
- **Outward:** signed volume > 0. If negative, `bmesh.ops.reverse_faces` or `recalc_face_normals`.
- **Through-holes:** for one closed shell, Euler characteristic V - E + F = 2 - 2g, where g is the number of through-holes (a plate with 4 holes: g = 4, euler = -6). Duplicate vertices at seams spoil the count; `remove_doubles` first.
- **Parts:** count connected shells:

```python
def components(bm):
    seen, count = set(), 0
    for v in bm.verts:
        if v.index in seen: continue
        count += 1; stack = [v]
        while stack:
            w = stack.pop()
            if w.index in seen: continue
            seen.add(w.index)
            stack.extend(e.other_vert(w) for e in w.link_edges)
    return count
```

(call `bm.verts.index_update()` first).
- **Triangles:** sum over faces of (vertex count - 2), as above, after modifiers.
- Ground contact: the minimum world z over all exported objects should be 0.

### Context in background mode

- `bpy.context.scene`, `bpy.context.view_layer`, `bpy.context.collection` and `bpy.context.active_object` are valid. There is no `bpy.context.area`, `region` or `space_data`; operators that poll for a 3D view fail with "context is incorrect".
- `bpy.ops.object.mode_set(mode='EDIT')` needs an active object and is rarely needed: use bmesh instead.
- After changing `location` / `rotation_euler` / `scale` or modifiers, call `bpy.context.view_layer.update()` before reading `matrix_world` or evaluated meshes.
- Use `print()` for output: only what the script prints is returned (Blender's own log lines are not). Exceptions abort the script and roll the scene back.

### Common pitfalls

- `primitive_cube_add(size=2)` makes a 2 x 2 x 2 cube; the default `size` is 2, not 1.
- Primitive operators centre the mesh on `location`: to stand a part of height h on the ground, use z = h / 2.
- Object `scale` is not baked into the mesh: booleans, bevel widths and `bm.from_mesh` see the unscaled mesh. Bake it (see above) or build at the right size.
- Booleans: cutters must pass fully through for a through-hole (make them longer than the part), and both operands should be closed. Coplanar faces are fine with the `'EXACT'` solver.
- Single planes, circles without caps, grids and curves are not closed solids; give them thickness (solidify) or build closed shapes.
- Overlapping parts are fine; do not union them unless the task asks for one solid.
- Curves, text and metaballs are not mesh objects: convert them (`bpy.data.meshes.new_from_object`) or build meshes directly.
- Delete every helper object before finishing.
