# grow.py A.nm.gz B.nm.gz: growth by module (last two path parts of the first meshforge path; generics by the meshforge type they name)
import sys,re,collections; from attr import load
def key(n):
    if 'serde' in n: return 'serde'
    m=re.findall(r'meshforge(?:_cli)?::(\w+)(?:::(\w+))?',n)
    if not m: return 'std/core/deps'
    a,b=m[0]
    if a=='command' and b=='Session':
        q=re.search(r'Session>::(\w+)',n); return 'command::Session::'+(q[1] if q else '')
    return a+'::'+b if b and b[0].islower() else a
A,B=[collections.Counter() for _ in 'ab']
for p,C in zip(sys.argv[1:],(A,B)):
    for s,t,n in load(p):
        if t in 'tTwW': C[key(n)]+=s
D={k:B[k]-A[k] for k in A|B}; print('total',sum(D.values()))
for k,v in sorted(D.items(),key=lambda x:-abs(x[1]))[:int(sys.argv[3]) if len(sys.argv)>3 else 32]: print('%8d  %8d  %s'%(v,B[k],k))
