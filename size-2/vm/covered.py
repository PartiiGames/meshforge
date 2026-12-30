# covered.py OPS.json REPLIES_DIR...: every op of the schema must have run without an error in at least one compared list
import json,sys,glob
S=json.load(open(sys.argv[1])); S=S if isinstance(S,list) else S['commands']; done=set()
def walk(v):
    if isinstance(v,dict):
        if isinstance(v.get('op'),str) and 'error' not in v: done.add(v['op'])
        [walk(x) for k,x in v.items() if k!='error']
    elif isinstance(v,list): [walk(x) for x in v]
for f in glob.glob(sys.argv[2]+'/*.out'):
    try: walk(json.load(open(f)))
    except ValueError: pass
miss=sorted({s['op'] for s in S}-done); print('SUM ops that ran:',len(done),'missing:',miss); sys.exit(bool(miss))
