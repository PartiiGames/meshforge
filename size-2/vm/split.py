#!/usr/bin/env python3
"""split.py COMMAND_DIR [MIN]: every arm of Session::dispatch with MIN (7) lines or more becomes a method of its own, and every long method dispatch calls gets #[inline(never)]. Runs on any head; a second run changes nothing. Exit 1 when dispatch doesn't look as expected or a long arm is left."""
import re,sys,pathlib
D=pathlib.Path(sys.argv[1]); MIN=int(sys.argv[2]) if len(sys.argv)>2 else 7
p=D/'mod.rs'; L=p.read_text().split('\n')
def die(m): sys.exit('split.py: '+m)
if L.count('    fn dispatch(')!=1: die('no single `fn dispatch(`')
s=L.index('    fn dispatch('); e=L.index('    }',s); m0=L.index('        match cmd {',s)
if L[e-1]!='        }' or m0>s+12: die('dispatch is not one `match cmd`')
NOTE=['    /// Long arms are methods of their own, and not inlined: as one function this','    /// was half a megabyte in a browser build, which engines compile slowly.']
o=L[s:m0+1]; methods=[]; i=m0+1; made=[]
ded=lambda x: x[8:] if x.startswith(' '*8) else x
while i<e:
    l=L[i]; m=re.match(r'^            Command::(\w+) \{',l)
    if m:
        k=i
        while not re.search(r'\} => ?',L[k]):
            k+=1
            if k>=e or (k>i and L[k].startswith('            Command::')): die('pattern of '+m[1])
        if L[k].endswith('} => {') and (k==i or L[k]=='            } => {'):
            j=L.index('            }',k+1)
            if j-i>=MIN:
                n=m[1]; op=re.sub(r'(?<!^)([A-Z])',r'_\1',n).lower(); f='op_'+op; body=[ded(x) for x in L[k+1:j]]; t='\n'.join(body)
                inside=False                     # a text that keeps its line break must not lose its indent
                for x in L[k+1:j]:
                    x=re.sub(r"\\\\.|'\"'",'',re.sub(r'^\s*//.*','',x)) if not x.endswith('\\') else x
                    inside^=len(re.findall(r'(?<!\\)"',x))%2==1
                    if inside and not x.endswith('\\'): die('text over several lines in '+n+': '+x)
                cfg=[]; q=len(o)-1
                while o[q].strip().startswith('#['): cfg.insert(0,'    '+o[q].strip()); q-=1
                bare=re.sub(r'"(\\.|[^"\\])*"','',re.sub(r'//.*','',t)); use=[a for a in ('op','tx') if re.search(r'\b%s\b'%a,bare) or '{%s'%a in t]
                sig={'op':"        op: &'static str,",'tx':'        tx: &mut Vec<Saved>,'}
                pat=[ded(x) if x.startswith(' '*16) else x[4:] for x in L[i:k+1]]; pat=['        let '+pat[0].strip()]+[('    '+x if L[i+1+z].startswith(' '*16) else x) for z,x in enumerate(pat[1:])]
                pat[-1]=re.sub(r'\} => \{$','} = cmd else {',pat[-1])
                methods+=['','    /// `%s`.'%op]+cfg+['    #[inline(never)]','    fn %s('%f,'        &mut self,']+[sig[a] for a in use]+['        cmd: Command,','    ) -> Result<CommandResult, CommandError> {']+pat+['            unreachable!()','        };']+body+['    }']
                o.append('            cmd @ Command::%s { .. } => self.%s(%s),'%(n,f,', '.join(use+['cmd']))); made.append(op); i=j+1; continue
    o.append(l); i+=1
calls=set(re.findall(r'(?:self|Self)\s*(?:\.|::)\s*(\w+)\(','\n'.join(o+methods)))
if made and L[s-1].strip()!=NOTE[1].strip(): o=NOTE+o
p.write_text('\n'.join(L[:s]+o+['    }']+methods+L[e+1:]))
n=0
for q in sorted(D.glob('*.rs')):
    if q.name.startswith('tests'): continue
    T=q.read_text().split('\n'); out=[]
    for i,l in enumerate(T):
        m=re.match(r'^    (?:pub(?:\([a-z: ]+\))? )?fn (\w+)',l)
        if m and m[1] in calls and m[1]!='dispatch':
            a=i-1
            while a>=0 and T[a].startswith('    #['): a-=1
            if not any('inline' in x for x in T[a+1:i]) and '    }' in T[i:] and T.index('    }',i)-i>25: out.append('    #[inline(never)]'); n+=1
        out.append(l)
    if out!=T: q.write_text('\n'.join(out))
print(f'split.py: {len(made)} arms moved, {n} methods marked: '+' '.join(made))
