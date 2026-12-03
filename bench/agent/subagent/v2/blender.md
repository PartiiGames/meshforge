## Blender guide

### The `call` step

The input is a Python script, run inside Blender {blender_version} in background mode (`blender -b --python`) on a persistent scene. The output is everything the script printed (stdout), then `exit: ok`, or the Python traceback and `exit: error`. Each call takes a few seconds.

- The scene starts empty: no default cube, camera or light. It is saved after every script that finishes without an exception.
- A script that raises an exception changes nothing: fix it from the traceback and run it again.
- Already imported: `bpy`, `bmesh`, `math`, `mathutils`, `Vector`, `Matrix`, `Euler`. No window, viewport or 3D cursor. Print what you want to see.
- Python state does not persist between calls (the scene does): look objects up by name, `bpy.data.objects["seat"]`.
- Blender is Z-up. The exporter turns Blender +Z into the file's +Y, so build with Z up and the ground at z = 0.
- Every mesh object is exported with modifiers applied and transforms baked in. Delete helpers: `bpy.data.objects.remove(obj, do_unlink=True)`.

### Rules of thumb

- Primitives: `bpy.ops.mesh.primitive_{cube,cylinder,cone,uv_sphere,torus}_add(...)`, then `bpy.context.active_object`. `cube_add(size=2)` is 2 x 2 x 2, centred on `location`.
- For anything non-trivial build with `bmesh` (`bmesh.ops.*`: `create_cube`, `create_circle`, `extrude_face_region`, `bevel`, `spin`, `remove_doubles`, `recalc_face_normals`), then `bm.to_mesh(me)`; avoid edit-mode operators (they need a viewport).
- Modifiers (`obj.modifiers.new(name, 'BOOLEAN' | 'BEVEL' | 'SOLIDIFY' | 'ARRAY' | 'MIRROR' ...)`) are applied on export; apply one with `bpy.ops.object.modifier_apply` under `bpy.context.temp_override(object=obj, active_object=obj, selected_objects=[obj])`. Booleans: `solver='EXACT'`, closed operands, cutters longer than the part.
- Object `scale` is not baked into the mesh: booleans and bevel widths see the unscaled mesh.
- Measure the evaluated mesh: `bm = bmesh.new(); bm.from_object(obj, bpy.context.evaluated_depsgraph_get()); bm.transform(obj.matrix_world)`. Closed = no `e.is_boundary` edges and all `e.is_manifold`; outward = `bm.calc_volume(signed=True) > 0`; triangles = sum of `len(f.verts) - 2`; through-holes of one shell g from V - E + F = 2 - 2g.
- Call `bpy.context.view_layer.update()` after changing transforms or modifiers, before measuring.
