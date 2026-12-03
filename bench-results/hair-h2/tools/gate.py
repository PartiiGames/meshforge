import json,sys,importlib.util,os
spec=importlib.util.spec_from_file_location('t',os.path.join(os.path.dirname(__file__),'table.py'))
# reuse cols without running the table loop
src=open(os.path.join(os.path.dirname(__file__),'table.py')).read().split('for f in sys.argv')[0]
ns={}; exec(src,ns); cols=ns['cols']
lower=['bare% a','see%','part bare% a','part speck','hl bare% a','hl see%','hl speck','bare% g','stray8 g','stray15 g','stray8 m','stray15 m','cc pairs','c-head>root','od mean','flare p95','flare max','flared','stretch%','jit mm']
for f in sys.argv[1:]:
    d=json.load(open(f))
    for r in d['rows']:
        if not r.get('hlab'): 
            o=r['ours']['metrics']; b=o.get('budget') or {}
            print(f"{d['style']:22s} {r['tier']:5s} {r['frame']:8s} vs budget: tris {o['triangles']}/{b.get('triangles')} cards {o['cards']}/{b.get('cards')}")
            continue
        o=r['ours']['metrics']; h=r['hlab']
        fails=[]
        for n,fn in cols:
            if n not in lower: continue
            try: a=fn(o); b=fn(h)
            except Exception: continue
            if a is None or b is None: continue
            if a>b+1e-9: fails.append(f"{n} {a}>{b}")
        print(f"{d['style']:22s} {r['tier']:5s} {r['frame']:8s} {'PASS' if not fails else 'FAIL: '+'; '.join(fails)}")
