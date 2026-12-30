import sys,json,statistics as S,collections
R=collections.defaultdict(list); [R[d['name']].append(d) for d in map(json.loads,open(sys.argv[1]))]
K=['compile','init','first_small','warm_small','first_medium','warm_medium','rss']; print('%-15s'%'median',*['%12s'%k for k in K],' hash')
for n,r in R.items(): print('%-15s'%n,*['%12.2f'%S.median(d[k] for d in r) for k in K],'',set(d['hash'] for d in r))
