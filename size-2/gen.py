# gen.py X.nm.gz: generic instances: group by name with all <...> stripped; also trait-method families
import sys,re,collections; from attr import load
def strip(n):
    o=[];d=0
    for i,c in enumerate(n):
        if c=='<': d+=1
        elif c=='>' and n[i-1]!='-': d=max(0,d-1)
        elif d==0: o.append(c)
    return ''.join(o)
for p in sys.argv[1:]:
    G=collections.defaultdict(list)
    for s,t,n in load(p):
        if t not in 'tTwW': continue
        m=re.match(r'^<(.*) as (.*)>::(\w+)',n) if n.startswith('<') else None
        k=strip(n)
        if k.startswith('::') and n.startswith('<'):
            inner=n[1:]
            k=re.sub(r'<.*','',inner.split(' as ')[-1] if ' as ' in inner else inner)+' '+k
        G[k].append((s,n))
    print('==',p); print('dups (count>=8) total',sum(sum(s for s,_ in v) for v in G.values() if len(v)>=8))
    for k,v in sorted(G.items(),key=lambda kv:-sum(s for s,_ in kv[1]))[:55]: print('%8d %5d  max %6d  %s'%(sum(s for s,_ in v),len(v),max(v)[0],k[:120]))
