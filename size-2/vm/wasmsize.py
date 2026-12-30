# wasmsize.py in.wasm: section sizes to stderr, "0 HEXSIZE t name" lines per function (nm-like) to stdout
import sys
b=open(sys.argv[1],'rb').read()
def u(i):
    r=s=0
    while 1:
        c=b[i]; i+=1; r|=(c&127)<<s; s+=7
        if c<128: return r,i
i=8; sec={}; code=[]; names={}; nimp=0
while i<len(b):
    t=b[i]; n,j=u(i+1); e=j+n; k=t
    if t==0:
        l,q=u(j); k=b[q:q+l].decode(); q+=l
        if k=='name':
            while q<e:
                st=b[q]; sl,q=u(q+1); se=q+sl
                if st==1:
                    c,q=u(q)
                    for _ in range(c):
                        ix,q=u(q); l,q=u(q); names[ix]=b[q:q+l].decode(); q+=l
                q=se
    if t==2:
        c,q=u(j)
        for _ in range(c):
            l,q=u(q); q+=l; l,q=u(q); q+=l; kd=b[q]; q+=1
            if kd==0: nimp+=1; _,q=u(q)
            elif kd==3: q+=2
            elif kd in(1,2):
                if kd==1: q+=1
                f=b[q]; q+=1; _,q=u(q)
                if f&1: _,q=u(q)
            elif kd==4: q+=1; _,q=u(q)
    if t==10:
        c,q=u(j)
        for _ in range(c): l,q=u(q); code.append(l); q+=l
    sec[k]=sec.get(k,0)+n; i=e
print('SECT',sys.argv[1],{ {1:'type',2:'import',3:'func',4:'table',6:'global',7:'export',9:'elem',10:'code',11:'data'}.get(k,k):v for k,v in sec.items()},file=sys.stderr)
for a,l in enumerate(code): print('0 %x t %s'%(l,names.get(a+nimp,'f%d'%a)))
