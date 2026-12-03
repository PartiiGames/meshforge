import json,sys,glob
def g(d,*k):
    for x in k:
        if d is None: return None
        d=d.get(x) if isinstance(d,dict) else None
    return d
cols=[
 ('tris',lambda m:m['triangles']),('cards',lambda m:m['cards']),
 ('bare% a',lambda m:g(m,'coverage_alpha','total','bare_pct')),
 ('see%',lambda m:g(m,'coverage_alpha','total','see_through_pct')),
 ('part bare% a',lambda m:g(m,'coverage_alpha','parting','bare_pct')),
 ('part speck',lambda m:g(m,'coverage_alpha','parting','speckles')),
 ('hl bare% a',lambda m:g(m,'coverage_alpha','hairline','bare_pct')),
 ('hl see%',lambda m:g(m,'coverage_alpha','hairline','see_through_pct')),
 ('hl speck',lambda m:g(m,'coverage_alpha','hairline','speckles')),
 ('bare% g',lambda m:g(m,'coverage_geom','total','bare_pct')),
 ('stray8 g',lambda m:g(m,'stray_guides','8mm','stray_cards')),
 ('stray15 g',lambda m:g(m,'stray_guides','15mm','stray_cards')),
 ('stray8 m',lambda m:g(m,'stray_mass','8mm')),('stray15 m',lambda m:g(m,'stray_mass','15mm')),
 ('cc pairs',lambda m:g(m,'intersections','card_card_pairs')),('c-head',lambda m:g(m,'intersections','card_head_cards')),('c-head>root',lambda m:g(m,'intersections','card_head_cards_above')),
 ('od mean',lambda m:g(m,'overdraw','mean')),
 ('stretch%',lambda m:g(m,'physics','max_stretch_pct')),('jit mm',lambda m:g(m,'physics','jitter_mm')),('stable',lambda m:g(m,'physics','stable')),
 ('flare p95',lambda m:g(m,'flare','p95_mm')),('flare max',lambda m:g(m,'flare','max_mm')),('flared',lambda m:g(m,'flare','flared_cards')),('moving',lambda m:g(m,'flare','cards')),
]
for f in sys.argv[1:]:
    d=json.load(open(f))
    print(f"\n### {d['style']} ({d['variant']}) fit rms {d['fit']['rms_mm']} mm, tb->cast {d['fit']['template_bake_to_cast_bake_mm']}, hlab forge {d['hlab_forge_s']}")
    print('| tier | frame | who | ms | '+' | '.join(c[0] for c in cols)+' |')
    print('|'+'---|'*(len(cols)+4))
    for r in d['rows']:
        for who in ('ours','hlab'):
            x=r.get(who)
            if not x: continue
            m=x['metrics'] if who=='ours' else x
            ms=x.get('gen_ms_median','') if who=='ours' else ''
            vals=[]
            for n,fn in cols:
                try: v=fn(m)
                except Exception: v=None
                vals.append('-' if v is None else str(v))
            print(f"| {r['tier']} | {r['frame']} | {who} | {ms} | "+' | '.join(vals)+' |')
