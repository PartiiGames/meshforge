# Blender QuadriFlow through bpy: qf.py -- IN.obj FACES OUT.mfbq
import sys,time,os
sys.path.insert(0,os.path.abspath("bench-blender"))
import bpy, struct
i,faces,out=sys.argv[sys.argv.index("--")+1:]
vs=[];fs=[]
for l in open(i):
    t=l.split()
    if t and t[0]=="v": vs.append(tuple(map(float,t[1:4])))
    if t and t[0]=="f": fs.append([int(x.split("/")[0])-1 for x in t[1:]])
me=bpy.data.meshes.new("m"); me.from_pydata(vs,[],fs); o=bpy.data.objects.new("m",me)
bpy.context.scene.collection.objects.link(o); bpy.context.view_layer.objects.active=o; o.select_set(True)
t=time.perf_counter()
r=bpy.ops.object.quadriflow_remesh(mode="FACES",target_faces=int(faces),use_mesh_symmetry=False,use_preserve_sharp=False,use_preserve_boundary=False,seed=0)
print("QFTIME",r,round((time.perf_counter()-t)*1e3,1),"ms",len(o.data.polygons))
with open(out,"w") as f:
    for v in o.data.vertices: f.write("v %r %r %r\n"%tuple(v.co))
    for p in o.data.polygons: f.write("f "+" ".join(str(v+1) for v in p.vertices)+"\n")
