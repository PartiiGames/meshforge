# Black-box probes of Blender's Remesh and Skin through bpy only.
import bpy, bmesh, math
def ev(me, add):
    o=bpy.data.objects.new("o",me); bpy.context.scene.collection.objects.link(o)
    add(o); dg=bpy.context.evaluated_depsgraph_get(); m=o.evaluated_get(dg).to_mesh()
    bm=bmesh.new(); bm.from_mesh(m)
    r=dict(v=len(bm.verts),f=len(bm.faces),nm=sum(not e.is_manifold for e in bm.edges),q=sum(len(f.verts)==4 for f in bm.faces),
      lo=[round(min(v.co[a] for v in bm.verts),4) for a in range(3)] if bm.verts else None,
      hi=[round(max(v.co[a] for v in bm.verts),4) for a in range(3)] if bm.verts else None,
      vol=round(bm.calc_volume(signed=True),4))
    bpy.data.objects.remove(o); return r
def cube():
    me=bpy.data.meshes.new("c"); bm=bmesh.new(); bmesh.ops.create_cube(bm,size=1); bm.to_mesh(me); return me
def rem(s,a=0):
    def f(o):
        m=o.modifiers.new("r","REMESH"); m.mode="VOXEL"; m.voxel_size=s; m.adaptivity=a
    return f
print("PROBE cube .1",ev(cube(),rem(.1)))
for a in (0.05,.2,.5,1.0): print("PROBE cube .02 adapt",a,ev(cube(),rem(.02,a)))
me=cube(); bm=bmesh.new(); bm.from_mesh(me); bm.faces.ensure_lookup_table(); bmesh.ops.delete(bm,geom=[bm.faces[0]],context="FACES_ONLY"); bm.to_mesh(me)
print("PROBE open cube .05",ev(me,rem(.05)))
def sk(pts,edges,r):
    me=bpy.data.meshes.new("s"); me.from_pydata(pts,edges,[])
    def f(o):
        m=o.modifiers.new("s","SKIN"); m.branch_smoothing=0
        for v in o.data.skin_vertices[0].data: v.radius=(r,r)
        o.data.skin_vertices[0].data[0].use_root=True
    return ev(me,f)
print("PROBE skin line",sk([(0,0,0),(0,0,1),(0,0,2)],[(0,1),(1,2)],.25))
print("PROBE skin bend",sk([(0,0,0),(0,0,1),(0,1,1)],[(0,1),(1,2)],.25))
print("PROBE skin Y",sk([(0,0,0),(0,1,0),(.6,1.6,0),(-.6,1.6,0)],[(0,1),(1,2),(1,3)],.15))
print("PROBE skin X6",sk([(0,0,0),(1,0,0),(-1,0,0),(0,1,0),(0,-1,0),(0,0,1),(0,0,-1)],[(0,i) for i in range(1,7)],.1))
