# t4.py CASES RECIPES OUT ARM=BIN...: whole-program wall time, arms in turn; first arm is the reference. Stage 2 repeats every row past 3% with a copy of the reference as control.
import os,sys,json,time,random,re,hashlib,shutil,glob,statistics as st
C,M,OUT=sys.argv[1:4]; B=dict(a.split('=',1) for a in sys.argv[4:]); ref=next(iter(B)); T1,T2=int(os.environ['T1']),int(os.environ['T2'])
load=lambda:float(open('/proc/loadavg').read().split()[0])
for _ in range(16):
    if load()<=1: break
    time.sleep(15)
print('LOAD start',load(),flush=True)
if load()>1: sys.exit('ABORT: load above 1')
rows=['--version']+sorted(f[:-5] for f in os.listdir(C) if f.endswith('.json'))+['make '+f[:-5] for f in sorted(os.listdir(M))]
def one(b,n):
    w='/tmp/run'; shutil.rmtree(w,ignore_errors=True); os.makedirs(w)
    a=['--version'] if n=='--version' else ['make',f'{M}/{n[5:]}.json','-o','m','--agent'] if n.startswith('make ') else ['apply',f'{C}/{n}.json','--max-faces','9000000','--max-total-faces','30000000']
    t=time.perf_counter(); p=os.fork()
    if p==0:
        os.chdir(w); os.dup2(os.open('out',577,0o644),1); os.dup2(os.open('err',577,0o644),2); os.execv(b,[b]+a)
    _,s,u=os.wait4(p,0); return (time.perf_counter()-t)*1e3,os.waitstatus_to_exitcode(s),u.ru_maxrss/1024
def digest():
    h=hashlib.sha256()
    for f in sorted(glob.glob('/tmp/run/**',recursive=True)):
        if os.path.isfile(f) and not f.endswith('/err'): h.update(re.sub(rb'"ms":[\d.]+',b'',open(f,'rb').read()))
    return h.hexdigest()[:12]
reps,H,bad={}, {}, []
for n in rows:                                       # warm-up; exit codes and outputs equal
    for k,b in B.items():
        t,e,_=one(b,n); H[n,k]=(e,digest()); reps[n]=max(1,min(20,int(60/t)))
    if len({H[n,k] for k in B})!=1: bad.append(('DIFFERENT',n,[H[n,k] for k in B]))
    if H[n,ref][0] not in(0,3): bad.append(('EXIT',n,H[n,ref]))
print('outputs compared:',len(rows),'rows, different or failed:',bad,flush=True)
def stage(rows,B,sec):
    R={}; ks=list(B); end=time.time()+sec; i=0
    while time.time()<end:
        random.Random(i).shuffle(rows)
        for n in rows:
            for k in (ks if i%2==0 else ks[::-1])[i//2%len(ks):]+(ks if i%2==0 else ks[::-1])[:i//2%len(ks)]:
                R.setdefault((n,k),[]).append(st.median(one(B[k],n)[0] for _ in range(reps[n])))
        i+=1
    print('rounds',i,'LOAD end',load()); o={}
    for n in sorted(rows):
        l=f'{n:26s} {st.median(R[n,ref]):9.2f} ms'
        for k in ks:
            if k==ref: continue
            q=[x/y for x,y in zip(R[n,k],R[n,ref])]; bs=sorted(st.median(random.choices(q,k=len(q))) for _ in range(1000)); o[n,k]=st.median(q); l+=f' | {k} {st.median(q):.3f} ({bs[25]:.3f}-{bs[974]:.3f})'
        print(l,flush=True)
    for k in ks:
        if k!=ref:
            v=[o[n,k] for n in rows]; print(f'ALL {k}: geometric mean {st.geometric_mean(v):.4f}, sum of medians {sum(st.median(R[n,k]) for n in rows)/sum(st.median(R[n,ref]) for n in rows):.4f}, rows over 1.05: {[n for n in sorted(rows) if o[n,k]>1.05]}')
    json.dump({f'{n}|{k}':v for (n,k),v in R.items()},open(f'{OUT}/t4-{len(ks)}arms.json','w')); return o
o=stage(rows,B,T1); again=sorted({n for (n,k),v in o.items() if v>1.03}); print('AGAIN',again)
if again: shutil.copy(B[ref],'/tmp/ctl.bin'); stage(again,{ref:B[ref],'ctl':'/tmp/ctl.bin',**{k:b for k,b in B.items() if k!=ref}},T2)
sys.exit(1 if bad else 0)
