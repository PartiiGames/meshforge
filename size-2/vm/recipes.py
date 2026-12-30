#!/usr/bin/env python3
"""recipes.py DIR: the recipes that are timed, as an agent would send them."""
import json,sys,os
d=sys.argv[1]; os.makedirs(d,exist_ok=True)
def w(n,r): json.dump(r,open(f'{d}/{n}.json','w'))
for k in "chair table barrel crate house fence lamp_post potion_bottle sword axe shield stool staircase bridge tree rock treasure_chest lantern boat market_stall well".split(): w(k,{"kind":k})
w("car",{"kind":"car"})
for k in "dog","cat","fox": w(k,{"kind":"animal","species":k}) # 0.7.1 has no kind "cat"
def box(n,s,c,b=0,seg=2):
    o=[{"op":"create_primitive","kind":"cube","name":n,"size":s,"center":c}]
    if b: o.append({"op":"bevel","object":n,"select":{"all":True},"width":b,"segments":seg})
    return o
def cyl(n,r,h,c,s=16): return [{"op":"create_primitive","kind":"cylinder","name":n,"radius":r,"height":h,"segments":s,"center":c}]
def ball(n,r,c,s=16,g=8): return [{"op":"create_primitive","kind":"uv_sphere","name":n,"radius":r,"segments":s,"rings":g,"center":c}]
def mat(m,col,objs,**k): return [{"op":"set_material","object":o,"name":m,"color":col,**k} for o in objs]
def rec(n,c): w('c_'+n,{"name":n,"commands":c})
# small: a side table
c=box('top',[0.8,0.05,0.5],[0,0.525,0],0.01)
legs=[]
for i,(x,z) in enumerate([(-.35,-.2),(.35,-.2),(-.35,.2),(.35,.2)]): legs.append(f'leg{i}'); c+=cyl(f'leg{i}',0.025,0.5,[x,0.25,z],12)
rec('small',c+mat('oak',[0.5,0.32,0.18],['top']+legs,roughness=0.6))
# medium: a small robot
def robot(s,g,seg):
    c=box('body',[0.4,0.45,0.25],[0,0.625,0],0.04,seg)+box('head',[0.28,0.22,0.22],[0,0.97,0],0.04,seg)+cyl('neck',0.05,0.06,[0,0.855,0],s)
    c+=[*ball('eye_l',0.035,[-0.07,0.99,0.11],s,g),*ball('eye_r',0.035,[0.07,0.99,0.11],s,g),*cyl('mast',0.01,0.1,[0,1.12,0],s),*ball('tip',0.03,[0,1.18,0],s,g)]
    for t,x in (('l',-1),('r',1)):
        c+=ball(f'shoulder_{t}',0.07,[x*0.23,0.78,0],s,g)+cyl(f'arm_{t}',0.035,0.3,[x*0.26,0.62,0],s)+ball(f'hand_{t}',0.055,[x*0.26,0.45,0],s,g)
        c+=cyl(f'leg_{t}',0.05,0.38,[x*0.1,0.23,0],s)+box(f'foot_{t}',[0.13,0.08,0.22],[x*0.1,0.04,0.03],0.02,seg)
    return c+mat('paint',[0.85,0.35,0.1],['body','head','foot_l','foot_r'],roughness=0.4)+mat('steel',[0.6,0.62,0.65],['neck','mast','arm_l','arm_r','leg_l','leg_r','shoulder_l','shoulder_r','hand_l','hand_r'],metallic=1,roughness=0.35)+mat('glow',[0.2,0.8,1.0],['eye_l','eye_r','tip'],emissive=[0.2,0.8,1.0])
rec('medium',robot(16,8,2)); rec('near',robot(22,14,3)); rec('over',robot(28,16,3)); rec('far_over',robot(64,40,6))
# a crate with a generated texture of 1024
rec('textured',box('box',[0.8,0.8,0.8],[0,0.4,0],0.03)+[{"op":"generate_texture","name":"planks","preset":"wood","size":1024,"object":"box"}])
# a bracket: booleans and bevels
c=box('bracket',[0.3,0.04,0.2],[0,0.02,0])+box('wall',[0.04,0.25,0.2],[-0.13,0.125,0])
c+=[{"op":"boolean","object":"bracket","with":"wall","mode":"union"},{"op":"delete_object","object":"wall"}]
for i,(x,z) in enumerate([(0,-.06),(0,.06),(.1,-.06),(.1,.06)]):
    c+=cyl(f'd{i}',0.018,0.2,[x,0.02,z],20)+[{"op":"boolean","object":"bracket","with":f'd{i}',"mode":"difference"},{"op":"delete_object","object":f'd{i}'}]
c+=[{"op":"bevel","object":"bracket","select":{"sharper_than_deg":60},"width":0.004,"segments":2},{"op":"uv_unwrap","object":"bracket"}]
rec('boolean',c+mat('steel',[0.6,0.62,0.65],['bracket'],metallic=1,roughness=0.35))
# a mistake an agent makes: one part hangs in the air, the model over the ground, one part has no material
rec('flawed',box('seat',[0.5,0.06,0.5],[0,0.6,0],0.01)+cyl('post',0.04,0.5,[0,0.3,0])+ball('knob',0.06,[0,0.9,0])+mat('oak',[0.5,0.32,0.18],['seat','post']))
# ready-made kinds that miss a budget: the fields are searched
w('k_stairs',{"kind":"staircase","steps":40}); w('k_fence',{"kind":"fence","panels":24}); w('k_boat_floating',{"kind":"boat","center":[0,1,0]})
# the review's additions, not timed: DIR2
if len(sys.argv)>2:
    d=sys.argv[2]; os.makedirs(d,exist_ok=True)
    full={"roof_rack":True,"spoiler":True,"spare_wheel":True,"wheel_size":1.35,"ride_height":2.5}
    w('r_car',{"kind":"car",**full})
    w('r_cars',{"budget":"vehicle","commands":[{"op":"vehicle","name":"a",**full},{"op":"vehicle","name":"b","center":[4,0,0],"wheel_size":0.8,"cabin_height":1.3,"seed":5}]})
    two=lambda s,**k:{"op":"generate_texture","name":"t","preset":"brick","size":256,"seed":s,**k}
    w('r_twice',{"commands":box('a',[.5,.5,.5],[0,.25,0])+[two(1,object='a')]+box('b',[.5,.5,.5],[.4,.25,0])+[two(2,object='b')]})
    w('r_twice_bad',{"commands":box('a',[.5,.5,.5],[0,.25,0])+[two(1,object='a')]+box('b',[.5,.5,.5],[0,2,0])+[two(2,object='b')]})
    w('r_triplanar',{"commands":box('a',[.5,.5,.5],[0,.6,0])+box('b',[.5,.5,.5],[0,2,0])+[two(1,object='a',projection='triplanar',scale=.5)]+mat('red',[1,0,0],['b'])})
