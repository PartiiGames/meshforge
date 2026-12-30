import sys; from attr import load
for p in sys.argv[2:]:
    r=sorted(((s,n) for s,t,n in load(p) if t in 'tTwW'),reverse=True); print('==',p,len(r),'over 20K:',sum(s for s,n in r if s>20000),'over 100K',sum(s for s,n in r if s>1e5))
    for s,n in r[:int(sys.argv[1])]: print(s,n[:170])
