import sys,re,collections; from attr import load
def args(n):
    # first generic arg after the function name
    m=re.search(r'core::slice::sort::(.*?)::<',n)
    if not m: return None
    i=m.end(); d=0; o=''
    for c in n[i:]:
        if c in '<([{': d+=1
        elif c in '>)]}':
            if d==0: break
            d-=1
        elif c==',' and d==0: break
        o+=c
    mod=re.findall(r'meshforge(?:_cli)?::(\w+(?:::\w+)?)',n[i+len(o):])
    return m[1],o,(mod[0] if mod else '-')
for p in sys.argv[1:]:
    T=collections.Counter(); C=collections.defaultdict(lambda: collections.defaultdict(int)); M=collections.Counter()
    for s,t,n in load(p):
        a=args(n) if 'core::slice::sort' in n else None
        if not a: continue
        T[a[1]]+=s; C[a[1]][a[0]]=max(C[a[1]][a[0]],s); M[a[2]]+=s
    one=sum(sum(v.values()) for v in C.values()); print(p,'total',sum(T.values()),'types',len(T),'if one instance per element type',one)
    for k,v in T.most_common(14): print('  ',v,sum(C[k].values()),k[:100])
    print('  by module',M.most_common(24))
