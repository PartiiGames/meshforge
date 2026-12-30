# schemacorpus.py OPS.json OUT: for every op and every field of the schema: left out, misspelt, null, each wrong type, given twice; an unknown field; text after the end; cut lists. JSON texts, one a line.
import json,sys
S=json.load(open(sys.argv[1])); S=S if isinstance(S,list) else S['commands']; BAD=['null','true','3','-2.5','1e400','"no such value"','[]','["x",null]','[[1]]','{}','{"no_such_field":1}']; n=0; f=open(sys.argv[2],'w')
def w(t):
    global n; f.write(t+'\n'); n+=1
o=lambda it:'{'+','.join(json.dumps(k)+':'+v for k,v in it)+'}'
for s in S:
    ex=s['example']; ex=json.loads(ex) if isinstance(ex,str) else ex; it=[(k,json.dumps(v)) for k,v in ex.items()]; g=o(it); w(g); w(o([('op',json.dumps(s['op']))])); w(o(it+[('no_such_field','1')])); w(o(it+[('op',json.dumps(s['op']))]))
    for t in ' x',',','}',']','{}',' 1','\\u0000': w(g+t)
    names=['op']+[x['name'] for x in s['fields']]
    for x in s['fields']:
        k=x['name']; r=[e for e in it if e[0]!=k]; v=dict(it).get(k,'1'); w(o(r)); w(o(r+[(k+'x',v)])); w(o(it+[(k,v)])); w(o([(k,'null')]+it))
        for b in BAD: w(o(r+[(k,b)]))
    l=[dict(it).get(k,'null') for k in names]
    for i in range(len(l)+1): w('['+','.join(l[:i])+']')
    w('['+','.join(l+['7'])+']')
print(len(S),'ops,',n,'lines'); assert len(S)>100
