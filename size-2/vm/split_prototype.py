# split.py command_dir [MIN]: long arms of Session::dispatch become methods of their own; every method dispatch calls is #[inline(never)]
import re,sys,pathlib
D=pathlib.Path(sys.argv[1]); MIN=int(sys.argv[2]) if len(sys.argv)>2 else 7
p=D/'mod.rs'; L=p.read_text().split('\n')
s=next(i for i,l in enumerate(L) if l=='    fn dispatch('); e=next(i for i in range(s,len(L)) if L[i]=='    }')
m0=next(i for i in range(s,e) if L[i]=='        match cmd {')
o=L[s:m0+1]; methods=[]; i=m0+1; calls=set()
while i<e:
    l=L[i]; m=re.match(r'^            Command::(\w+) \{',l)
    if m:
        k=i                                   # end of the pattern
        while not re.search(r'\} => ?(\{)?',L[k]): k+=1
        if L[k].endswith('=> {') and (k==i or L[k]=='            } => {'):
            j=k+1
            while L[j]!='            }': j+=1
            if j-i>=MIN:
                n=m[1]; f='op_'+re.sub(r'(?<!^)([A-Z])',r'_\1',n).lower()
                cfg=[]; q=len(o)-1
                while o[q].strip().startswith('#['): cfg.insert(0,'    '+o[q].strip()); q-=1
                pat=L[i:k+1]; pat[-1]=re.sub(r' => \{$',' = cmd else {',pat[-1])
                methods+=['']+cfg+['    #[inline(never)]','    #[allow(unused_variables)]','    fn %s('%f,'        &mut self,',"        op: &'static str,",'        cmd: Command,','        tx: &mut Vec<Saved>,','    ) -> Result<CommandResult, CommandError> {','        let '+pat[0].strip()]+pat[1:]+['            unreachable!()','        };']+L[k+1:j]+['    }']
                o.append('            cmd @ Command::%s { .. } => self.%s(op, cmd, tx),'%(n,f)); i=j+1; continue
    o.append(l); i+=1
txt='\n'.join(o+methods)
calls=set(re.findall(r'(?:self|Self)\s*(?:\.|::)\s*(\w+)\(',txt))
L=L[:s]+o+['    }']+methods+L[e+1:]; p.write_text('\n'.join(L))
print('methods',len([m for m in methods if m.startswith('    fn op_')]),'dispatch lines',len(o))
n=0
for q in D.glob('*.rs'):
    if q.name.startswith('tests'): continue
    T=q.read_text().split('\n'); out=[]
    for i,l in enumerate(T):
        m=re.match(r'^    (?:pub(?:\([a-z: ]+\))? )?fn (\w+)',l)
        if m and m[1] in calls and '#[inline' not in ''.join(T[max(0,i-3):i]):
            b=next((x for x in range(i,len(T)) if T[x]=='    }'),i)
            if b-i>25: out.append('    #[inline(never)]'); n+=1
        out.append(l)
    q.write_text('\n'.join(out))
print('inline(never) on',n)
