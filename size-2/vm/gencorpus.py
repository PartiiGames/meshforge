# gencorpus.py COMMANDS_FILE REPO OUT: unique commands seen in the tests + docs, and damaged copies (as text: repeated keys, huge numbers)
import sys,json,re,random
random.seed(7); seen={}; big=0
class Raw(str): pass
def add(v):
    global big
    s=json.dumps(v)
    if len(s)>4000: big+=1; return
    def sk(x):
        if isinstance(x,dict): return '{'+','.join(k+':'+sk(y) for k,y in x.items())+'}'
        if isinstance(x,list): return '['+str(min(len(x),5))+(sk(x[0]) if x else '')+']'
        return x if isinstance(x,str) and len(x)<20 and re.fullmatch('[a-z_]+',x) else type(x).__name__
    seen.setdefault(sk(v),v)
for l in open(sys.argv[1],errors='replace'):
    try: add(json.loads(l))
    except ValueError: pass
doc=open(sys.argv[2]+'/docs/command-api.md').read()
for b in re.findall(r'```json\n(.*?)```',doc,re.S):
    v=json.loads(b)
    for c in v if isinstance(v,list) else [v]: add(c)
def dump(x):
    if isinstance(x,Raw): return str(x)
    if isinstance(x,Pairs): return '{'+','.join(json.dumps(k)+':'+dump(v) for k,v in x)+'}'
    if isinstance(x,dict): return '{'+','.join(json.dumps(k)+':'+dump(v) for k,v in x.items())+'}'
    if isinstance(x,(list,tuple)): return '['+','.join(map(dump,x))+']'
    return json.dumps(x)
class Pairs(list): pass
def places(v,at=()):
    yield at
    if isinstance(v,dict):
        for k in v: yield from places(v[k],at+(k,))
    elif isinstance(v,list):
        for i in sorted({0,1,len(v)-1}&set(range(len(v)))): yield from places(v[i],at+(i,))
def get(v,p):
    for k in p: v=v[k]
    return v
def put(v,p,x):
    if not p: return x
    if isinstance(v,dict): return {k:(put(y,p[1:],x) if k==p[0] else y) for k,y in v.items()}
    return [put(y,p[1:],x) if i==p[0] else y for i,y in enumerate(v)]
NUM=[Raw(s) for s in '18446744073709551615 18446744073709551616 -9223372036854775808 -9223372036854775809 1e300 1e400 1E-400 4294967295 4294967296 16777217 0.1 3.4028235677973366e38 1.0 -0.0 -0 00 123456789012345678901234567890 1e5 0.30000001192092896 NaN'.split()]
REP=[None,True,False,0,1,-1,2.5,'','x','cube','all',[],{},[1,2],[1,2,3],[1,2,3,4],[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16],[[0,0,0]],{'cube':None},{'cube':{}},{'a':1,'b':2}]
KEYS='type op reply name object enabled faces select all steps kind'.split()
n=0
with open(sys.argv[3],'w') as f:
    def w(x):
        global n
        f.write(dump(x)+'\n'); n+=1
    for v in seen.values():
        w(v); ps=list(places(v))
        if len(ps)>60: ps=[ps[0]]+random.sample(ps[1:],59)
        for p in ps:
            h=get(v,p); xs=random.sample(NUM,4 if not isinstance(h,(int,float)) else len(NUM))+random.sample(REP,9)+[[h],{'x':h},{'cube':h}]
            if isinstance(h,str): xs+=[{h:None},{h:{}},{h:[]},{h:1},{h:{'x':1}},h+' ',h.upper(),h+' at line 3 column 4']
            if isinstance(h,list): xs+=[h[:-1],h+[1],h+h,h[::-1],{str(i):y for i,y in enumerate(h)}]
            if isinstance(h,dict):
                it=list(h.items()); xs+=[Pairs(it[::-1]),Pairs(it+[(random.choice(KEYS),1)]),Pairs(it+[('unknown',{'d':[1]})]),Pairs([('unknown',2)]+it),[y for _,y in it],[y for _,y in it[::-1]]]
                for k,y in it: xs+=[Pairs([e for e in it if e[0]!=k]),Pairs(it+[(k,y)]),Pairs([(k,None)]+it),Pairs([(e if e[0]!=k else (k+'_',y)) for e in it]),Pairs([(e if e[0]!=k else (k.upper(),y)) for e in it])]
            for x in xs: w(put(v,p,x))
        s=dump(v)
        for _ in range(4): f.write(s[:random.randrange(len(s))]+'\n'); n+=1
        i=random.randrange(len(s)); f.write(s[:i]+random.choice('{}[],:"0x')+s[i:]+'\n'); n+=1
        w(put(v,ps[-1],Raw('['*random.choice([20,126,127,128,200])+']'*200)))
print(f'{len(seen)} different commands ({big} too long left out), {n} lines')
