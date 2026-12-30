#!/usr/bin/env python3
# attr.py A.nm.gz [B.nm.gz ...]: text bytes by bucket (one column a build), MB
import gzip,re,sys,subprocess,collections
def load(p):
    raw=gzip.open(p,'rt').read()
    out=subprocess.run(['c++filt'],input=raw,capture_output=True,text=True).stdout
    r=[]
    for l in out.splitlines():
        m=re.match(r'^[0-9a-f]+ ([0-9a-f]+) (\w) (.*)$',l)
        if m: r.append((int(m[1],16),m[2],re.sub(r'\[[0-9a-f]+\]','',m[3])))
    return r
def bucket(n,depth=3):
    s=[]
    if 'serde' in n or 'miniserde' in n:
        if 'meshforge' in n: 
            m=re.search(r'meshforge(?:_cli)?::(\w+)(?:::(\w+))?',n)
            k=m[0] if m else '?'
            return 'serde<%s>'%k
        return 'serde/serde_json other'
    m=re.search(r'\b(meshforge(?:_cli)?)((?:::\w+)+)',n)
    if m:
        p=m[2].split('::')[1:]
        return '::'.join([m[1]]+p[:depth-1])
    m=re.match(r'^[<&*\[(]*(?:mut )?(?:dyn )?(\w+)::',n)
    c=m[1] if m else re.match(r'^\W*(\w+)',n)[1] if re.match(r'^\W*(\w+)',n) else n
    c=c if c in ('core','std','alloc','rayon','rayon_core','clap_builder','clap','faer','gemm','gemm_common','gemm_f64','gemm_f32','pulp','ttf_parser','image_webp','zune_jpeg','miniz_oxide','robust','bevy_mikktspace','libm','addr2line','gimli','object','rustc_demangle','hashbrown','indexmap','crossbeam_epoch','crossbeam_deque','dyn_stack','equator','num_complex') else 'other'
    return c
if __name__=='__main__':
    D=[]
    for p in sys.argv[1:]:
        t=collections.Counter()
        for sz,ty,n in load(p):
            if ty in 'tTwW': t[bucket(n)]+=sz
        D.append(t)
    keys=sorted(set().union(*D),key=lambda k:-max(d[k] for d in D))
    print('%-46s'%'text KB',*['%9s'%p.split('/')[-1][:9] for p in sys.argv[1:]])
    print('%-46s'%'TOTAL',*['%9.0f'%(sum(d.values())/1e3) for d in D])
    for k in keys[:110]: print('%-46s'%k,*['%9.0f'%(d[k]/1e3) for d in D])
