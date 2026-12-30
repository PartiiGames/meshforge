import sys; sys.argv=[sys.argv[0]]+sys.argv[1:]
import gzip,re,subprocess
raw=gzip.open(sys.argv[1],'rt').read()
out=subprocess.run(['c++filt'],input=raw,capture_output=True,text=True).stdout
r=[]
for l in out.splitlines():
    m=re.match(r'^([0-9a-f]+) ([0-9a-f]+) (\w) (.*)$',l)
    if m and m[3] in 'tTwWiuV': r.append((int(m[1],16),int(m[2],16),re.sub(r'\[[0-9a-f]+\]','',m[4])))
    elif not m: print('nomatch',l[:80])
r.sort(); e=0; g=[];seen=0;tot=0
for a,s,n in r:
    if a>e and e: g.append((a-e,n))
    if a+s>e: tot+=min(s,a+s-e) if e else s; e=max(e,a+s)
print('covered',tot,'gaps',sum(x for x,_ in g),len(r)); print(sorted(g,reverse=True)[:8])
print('TOP')
for s,n in sorted(((s,n) for a,s,n in r),reverse=True)[:70]: print(s//1000,n[:230])
