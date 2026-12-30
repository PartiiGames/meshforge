# every.py DIR: short lists that run the ops cases.py and the lists of the docs leave out
import json,sys,base64,struct,os
D=sys.argv[1]; os.makedirs(D,exist_ok=True); J=json.loads
def w(n,t): json.dump([J(l) for l in t.strip().splitlines()],open(f'{D}/every-{n}.json','w'))
e=lambda b:base64.b64encode(b).decode()
pos=struct.pack('<9f',0,0,0,1,0,0,0,1,0); g=json.dumps({"asset":{"version":"2.0"},"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"nodes":[{"mesh":0,"name":"tri"}],"scenes":[{"nodes":[0]}],"scene":0}).encode(); g+=b' '*(-len(g)%4)
glb=b'glTF'+struct.pack('<II',2,12+8+len(g)+8+36)+struct.pack('<I',len(g))+b'JSON'+g+struct.pack('<I',36)+b'BIN\0'+pos
ply=b'ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n'
stl=b'solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n'
box='{"op":"create_primitive","kind":"cube","name":"box"}\n'; rig='{"op":"create_primitive","kind":"cylinder","name":"arm","radius":0.2,"height":2,"segments":12,"center":[0,1,0]}\n{"op":"loop_cut","object":"arm","select":{"edges":"vertical","within_deg":10},"cuts":8}\n{"op":"create_skeleton","name":"arm_rig","joints":[{"name":"upper","head":[0,0,0]},{"name":"lower","parent":"upper","head":[0,1,0],"tail":[0,2,0]}]}\n{"op":"auto_weights","objects":["arm"],"skeleton":"arm_rig"}\n'
w('io',f'{{"op":"import_gltf","data":"{e(glb)}","name":"a"}}\n{{"op":"import_ply","data":"{e(ply)}","name":"b"}}\n{{"op":"import_stl","data":"{e(stl)}","name":"c"}}\n'+box+'{"op":"export_3mf","objects":["box"],"path":"x.3mf"}\n{"op":"export_obj","objects":["box"],"path":"x.obj"}\n{"op":"export_ply","objects":["box"],"path":"x.ply"}\n{"op":"export_stl","objects":["box"],"path":"x.stl"}')
w('scene',box+'''{"op":"rename_object","object":"box","name":"crate"}
{"op":"duplicate","object":"crate","name":"b2","translate":[2,0,0]}
{"op":"add_empty","name":"cart"}
{"op":"parent","objects":["crate","b2"],"to":"cart"}
{"op":"set_transform","object":"cart","translate":[2,0,0],"rotate_deg":[0,90,0]}
{"op":"unparent","objects":["b2"]}
{"op":"set_origin","object":"b2","to":"bottom"}
{"op":"collection","name":"props","objects":["crate","b2"]}
{"op":"set_camera","name":"shot","translate":[3,2,4],"look_at":[0,0.5,0],"fov_deg":40}
{"op":"set_light","name":"lamp","kind":"spot","translate":[0,3,0],"look_at":[0,0,0],"intensity":300}
{"op":"query","include":["objects"]}
{"op":"query","object":"crate","include":["counts","bbox","faces","volume","validate"]}
{"op":"check_contacts"}
{"op":"set_visibility","object":"b2","hidden":true}
{"op":"set_limits","max_faces":100000}
{"op":"checkpoint","name":"c1"}
{"op":"delete_faces","object":"b2","faces":[3]}
{"op":"list_checkpoints"}
{"op":"restore","name":"c1"}
{"op":"drop_checkpoint","name":"c1"}
{"op":"undo"}
{"op":"redo"}
{"op":"vehicle","color":"blue"}''')
w('linked','''{"op":"create_primitive","kind":"grid","name":"ground","size_x":10,"size_y":10}
{"op":"create_primitive","kind":"cube","name":"rock","size":0.2}
{"op":"scatter","objects":["rock"],"on":"ground","name":"rocks","count":5}
{"op":"set_linked_edit","object":"rock","on_edit":"single_user"}
{"op":"make_single_user","objects":"rocks"}''')
w('edit',box+'''{"op":"tag","object":"box","name":"handle","faces":[3]}
{"op":"untag","object":"box","name":"handle","faces":[3]}
{"op":"mark_sharp","object":"box","angle_deg":30}
{"op":"clear_sharp","object":"box","all":true}
{"op":"shade_smooth","object":"box"}
{"op":"shade_flat","object":"box"}
{"op":"flip_normals","object":"box"}
{"op":"mark_seam","object":"box","select":{"edges":"border","of":{"tag":"top"}}}
{"op":"uv_unwrap","object":"box"}
{"op":"uv_pin","object":"box","vertices":[0,1,2,3]}
{"op":"uv_texel","objects":["box"],"mode":"equalize"}
{"op":"uv_stitch","object":"box","select":{"edges":"border","of":{"tag":"top"}}}
{"op":"uv_align","object":"box","mode":"rotate"}
{"op":"paint_vertex_colors","object":"box","gradient":{"colors":[[0.25,0.15,0.05],[0.2,0.6,0.15]],"from":[0,0,0],"to":[0,3,0]}}
{"op":"sweep","name":"rail","profile":[[-0.03,-0.02],[0.03,-0.02],[0.03,0.02],[-0.03,0.02]],"path":[[0,1,0],[1,1,0],[1,1,1]],"smooth":8}
{"op":"create_primitive","kind":"grid","name":"coil","nx":2,"ny":2,"size_x":0.1,"size_y":0.1}
{"op":"screw","object":"coil","offset":0.3,"axis":[0,1,0],"center":[-0.5,0,0],"turns":4,"steps":16}''')
w('modifiers',box+'''{"op":"add_modifier","object":"box","modifier":{"type":"bevel","width":0.05,"segments":3,"angle_deg":30}}
{"op":"add_modifier","object":"box","modifier":{"type":"array","count":4,"offset":[1.2,0,0]}}
{"op":"set_modifier","object":"box","index":1,"set":{"count":5}}
{"op":"move_modifier","object":"box","from":1,"to":0}
{"op":"remove_modifier","object":"box","index":1}
{"op":"set_modifiers","object":"box","modifiers":[{"type":"subdivide","levels":1}]}
{"op":"apply_modifier","object":"box","index":0}''')
w('curve','''{"op":"curve_create","name":"path","splines":[{"points":[[0,0,0],[1,1,0],[2,0,0.5]]}]}
{"op":"curve_edit","object":"path","points":[{"index":1,"offset":[0,0.5,0]}]}''')
w('pose',rig+'''{"op":"pose","object":"arm","rotations":{"lower":[60,0,0]}}''')
w('groups',rig+'''{"op":"vertex_group_add","object":"arm","group":"mask"}
{"op":"vertex_group_assign","object":"arm","group":"mask","select":{"in_box":{"min":[-1,1,-1],"max":[1,3,1]},"domain":"vertices"}}
{"op":"weights_adjust","object":"arm","group":"mask","gain":2,"offset":-0.25}
{"op":"vertex_group_remove_from","object":"arm","group":"mask","select":{"in_box":{"min":[-1,1.5,-1],"max":[1,3,1]},"domain":"vertices"}}
{"op":"vertex_group_rename","object":"arm","group":"mask","to":"scalp"}
{"op":"vertex_group_remove","object":"arm","group":"scalp"}
{"op":"weights_mirror","object":"arm","from":"positive"}''')
w('anim',rig+'''{"op":"keyframe","action":"wave","skeleton":"arm_rig","frame":0,"joints":{"lower":{"euler":[0,0,0]}}}
{"op":"keyframe","action":"wave","skeleton":"arm_rig","frame":12,"joints":{"lower":{"euler":[45,0,0]}}}
{"op":"sample_action","action":"wave","frame":6}
{"op":"constraint_add","object":"arm","joint":"lower","name":"ik","constraint":{"type":"ik","target":[0.4,1.2,0.3],"chain_length":2}}
{"op":"constraint_set","object":"arm","name":"ik","set":{"influence":0.5}}
{"op":"constraint_bake","object":"arm","action":"baked","from":"wave","remove":true}
{"op":"delete_action","action":"wave"}''')
w('keys','''{"op":"create_primitive","kind":"uv_sphere","name":"head"}
{"op":"create_primitive","kind":"uv_sphere","name":"b","center":[0.1,0,0]}
{"op":"shape_key_add","object":"head","name":"smile","from_object":"b","value":1}
{"op":"shape_key_mirror","object":"head","name":"smile","new_name":"smile_right"}
{"op":"shape_key_remove","object":"head","name":"smile"}''')
w('hair','''{"op":"create_primitive","kind":"uv_sphere","name":"head","radius":0.1}
{"op":"hair_generate","object":"head","name":"hair","count":300,"length":0.15,"points":8}
{"op":"hair_straighten","object":"hair","amount":0.5,"shape":0.5}
{"op":"hair_curl","object":"hair","radius":0.006,"frequency":10,"subdivision":1}
{"op":"hair_comb","object":"hair","direction":[0,-1,0.3],"amount":0.8}
{"op":"hair_set_attributes","object":"hair","radius":0.0006,"tip_radius":0.0001,"melanin":0.7,"melanin_variation":0.1}
{"op":"hair_stroke","object":"hair","brush":"comb","points":[[0,0.1,0.05],[0,0,0.1]],"radius":0.04}''')
