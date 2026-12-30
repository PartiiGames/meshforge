import sys,re,collections
from attr import load
for p in sys.argv[1:]:
    r=[(s,n) for s,t,n in load(p) if t in 'tTwW']
    F=collections.Counter(); C=collections.Counter(); T=collections.Counter()
    for s,n in r:
        if 'serde' in n:
            D='ser' if re.search(r'serde_core::ser|::ser::',n) and 'de::' not in n else ('Content' if 'Content' in n else ('&Value' if '&serde_json::value::Value' in n else ('MapDeser&' if '&mut serde_json::value::de::MapDeserializer' in n else ('Value' if 'serde_json::value::Value' in n else 'other'))))
            cr='meshforge' if 'meshforge' in n else 'plain'
            F[cr+' '+D]+=s; C[cr+' '+D]+=1
            if cr=='meshforge': m=re.search(r'meshforge(::\w+)+',n); T[m[0] if m else '?']+=s
    print(p,'serde total',sum(F.values())//1000)
    for k,v in F.most_common(): print('  ',k,v//1000,C[k])
    print('  by type',[(k.replace('meshforge::',''),v//1000) for k,v in T.most_common(14)])
