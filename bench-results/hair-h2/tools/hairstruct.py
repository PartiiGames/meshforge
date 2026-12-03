# struct.py <res dir> <style> <tier>: structural comparison of our cards and the bake's.
import json, sys, math
import numpy as np
D, st, tier = sys.argv[1:4]
H = json.load(open(f'{D}/{st}.head.json'))
head_p = np.array(H['head']['positions'], float); head_t = np.array(H['head']['triangles'])
sc_p = np.array(H['scalp']['positions'], float); sc_t = np.array(H['scalp']['triangles']); sc_c = np.array(H['scalp']['coverage'] or [1.0]*len(sc_p))
# head vertex normals
fn = np.cross(head_p[head_t[:,1]]-head_p[head_t[:,0]], head_p[head_t[:,2]]-head_p[head_t[:,0]])
hn = np.zeros_like(head_p)
for k in range(3): np.add.at(hn, head_t[:,k], fn)
hn /= np.linalg.norm(hn, axis=1, keepdims=True)+1e-12
class Grid:
    def __init__(s, P, cell):
        s.P, s.cell = P, cell; s.g = {}
        for i, k in enumerate(map(tuple, np.floor(P/cell).astype(int))): s.g.setdefault(k, []).append(i)
    def near(s, p, r):
        c = np.floor(p/s.cell).astype(int); n = int(math.ceil(r/s.cell)); out=[]
        for dx in range(-n,n+1):
            for dy in range(-n,n+1):
                for dz in range(-n,n+1):
                    out += s.g.get((c[0]+dx,c[1]+dy,c[2]+dz), [])
        return out
hg = Grid(head_p, 6.0)
def head_off(p):
    """signed offset from the head along the nearest head vertex's normal (mm)"""
    idx = hg.near(p, 12.0)
    if not idx: return 99.0, None
    idx = np.array(idx); d = np.linalg.norm(head_p[idx]-p, axis=1); j = idx[np.argmin(d)]
    return float(np.dot(p-head_p[j], hn[j])), j

def load(path, ours):
    c = json.load(open(path)); P = np.array(c['positions'], float); T = np.array(c['triangles']); UV = np.array(c['uvs'], float)
    # components
    par = list(range(len(P)))
    def f(x):
        while par[x] != x: par[x] = par[par[x]]; x = par[x]
        return x
    for t in T:
        a, b, cc = f(t[0]), f(t[1]), f(t[2]); par[b] = a; par[f(cc)] = a
    comp = {}
    for t in T:
        for v in t: comp.setdefault(f(v), set()).add(v)
    cards = [np.array(sorted(v)) for v in comp.values()]
    kinds = None
    if ours:
        kmap = {}
        for k, first, rows in c['cards']:
            for v in range(first, first+2*rows): kmap[v] = k
        kinds = [kmap.get(int(cv[0]), '?') for cv in cards]
    return P, T, UV, cards, kinds, c.get('tiles')

tiles = json.load(open(f'{D}/{st}.{tier}.hlab.cards.json'))['tiles']
def tile_kind(uv):
    u, v = uv
    for t in tiles:
        r = t['rect']
        if min(r[0],r[2]) <= u <= max(r[0],r[2]) and min(r[1],r[3]) <= v <= max(r[1],r[3]): return t['kind']
    return 'none'

def tile_rect(uv):
    u, v = uv
    for t in (tiles or []):
        r = t['rect']
        if min(r[0],r[2]) <= u <= max(r[0],r[2]) and min(r[1],r[3]) <= v <= max(r[1],r[3]): return r
    return None

def analyse(name, P, T, UV, cards, kinds):
    info = []
    for ci, vs in enumerate(cards):
        X = P[vs]; m = X.mean(0)
        u, s, vt = np.linalg.svd(X-m, full_matrices=False)
        ax = vt[0]; w_ax = vt[1]
        proj = (X-m)@ax; length = proj.max()-proj.min(); width = float(np.ptp((X-m)@w_ax))
        offs = [head_off(p) for p in X]
        o = np.array([x[0] for x in offs])
        r = int(np.argmin(o)); root = X[r]
        # True root: the card's tile-start end (uv v = rect[1], as both our
        # cards and hlab's bake map v along the card from the root).
        # Falls back to the vertex nearest the head when no tile matches.
        rect = tile_rect(UV[vs].mean(0))
        if rect is not None:
            vv = UV[vs][:,1]; key = vv if rect[3] >= rect[1] else -vv
            ends = np.argsort(key)[:2]; root = X[ends].mean(0); r = int(ends[0])
        tip = X[int(np.argmax(np.linalg.norm(X-root, axis=1)))]
        tdir = tip-root; tdir /= np.linalg.norm(tdir)+1e-9
        j = offs[r][1]; nrm = hn[j] if j is not None else np.array([0,1,0.])
        elev = math.degrees(math.asin(max(-1,min(1,float(np.dot(tdir, nrm))))))
        uvm = UV[vs].mean(0)
        info.append(dict(i=ci, n=len(vs), length=length, width=width, root=root, tdir=tdir, off_root=float(o[r]), off_mean=float(o.mean()), off_max=float(o.max()), elev=elev,
                         kind=(kinds[ci] if kinds else None), tile=tile_kind(uvm), uv_v=(float(UV[vs][:,1].min()), float(UV[vs][:,1].max())), rootj=j))
    return info

def q(a, ps=(10,50,90)):
    a = np.array(a); return '/'.join('%.0f'%np.percentile(a,p) for p in ps) if len(a) else '-'

# scalp sample points (wanted region) with normals
want = sc_c[sc_t].mean(1) >= 0.5
cent = sc_p[sc_t[want]].mean(1)
rng = np.random.default_rng(1); samp = cent[rng.permutation(len(cent))[:600]]
top_y = sc_p[:,1].max()
def layering(P, T, cards_of_tri, info):
    tri_c = P[T].mean(1)
    g = Grid(tri_c, 25.0)
    counts, depth_rank = [], {}
    for s in samp:
        o, j = head_off(s)
        if j is None: continue
        n = hn[j]; orig = s - n*2.0
        idx = np.array(g.near(s + n*40, 60.0)) if True else None
        if len(idx)==0: counts.append(0); continue
        A=P[T[idx,0]]; B=P[T[idx,1]]; C=P[T[idx,2]]
        e1=B-A; e2=C-A; h=np.cross(np.broadcast_to(n,e2.shape),e2); a=(e1*h).sum(1)
        ok=np.abs(a)>1e-9; f=np.zeros_like(a); f[ok]=1/a[ok]
        sv=orig-A; uu=f*(sv*h).sum(1); qq=np.cross(sv,e1); vv=f*(np.broadcast_to(n,qq.shape)*qq).sum(1); tt=f*(e2*qq).sum(1)
        hit=ok&(uu>=0)&(vv>=0)&(uu+vv<=1)&(tt>0)&(tt<120)
        hc={}
        for k,tv in zip(idx[hit], tt[hit]):
            c=cards_of_tri[k]; hc[c]=min(hc.get(c,1e9), tv)
        counts.append(len(hc))
        for rank,(c,tv) in enumerate(sorted(hc.items(), key=lambda x:x[1])):
            key=info[c]['kind'] or info[c]['tile']; depth_rank.setdefault(min(rank,4), {}).setdefault(key, 0)
            depth_rank[min(rank,4)][key]+=1
    return counts, depth_rank

def coherence(info, r=10.0):
    R=np.array([x['root'] for x in info]); Dd=np.array([x['tdir'] for x in info]); g=Grid(R, r)
    cs=[]
    for i,x in enumerate(info):
        nb=[j for j in g.near(R[i], r) if j!=i and np.linalg.norm(R[j]-R[i])<=r]
        if nb: cs.append(float(np.mean(Dd[nb]@Dd[i])))
    return cs

out = {}
for who, path, ours in [('ours', f'{D}/{st}.{tier}.cards.json', True), ('bake', f'{D}/{st}.{tier}.hlab.cards.json', False)]:
    P,T,UV,cards,kinds,_ = load(path, ours)
    info = analyse(who, P,T,UV,cards,kinds)
    cot = np.zeros(len(T), int)
    vc = np.zeros(len(P), int)
    for ci,vs in enumerate(cards): vc[vs]=ci
    cot = vc[T[:,0]]
    cnt, dr = layering(P,T,cot,info)
    coh = coherence(info)
    out[who]=(info,cnt,dr,coh,len(T))

print(f'== {st} {tier}')
for who in ['ours','bake']:
    info,cnt,dr,coh,nt = out[who]
    groups={}
    for x in info: groups.setdefault(x['kind'] or x['tile'], []).append(x)
    print(f'-- {who}: {len(info)} cards, {nt} tris; layers over the scalp p10/50/90 {q(cnt)} (0 layers {100*np.mean(np.array(cnt)==0):.0f}%); neighbour coherence (cos, roots within 10 mm) mean {np.mean(coh):.2f} p10 {np.percentile(coh,10):.2f}')
    for k,xs in sorted(groups.items(), key=lambda kv:-len(kv[1])):
        tl = {}
        for x in xs: tl[x['tile']]=tl.get(x['tile'],0)+1
        print(f'   {k:6s} n={len(xs):5d} len {q([x["length"] for x in xs])} width {q([x["width"] for x in xs])} root off {q([x["off_root"] for x in xs])} mean off {q([x["off_mean"] for x in xs])} elev deg {q([x["elev"] for x in xs])} tiles {tl}')
    print('   by depth rank (0 = innermost hit along the scalp normal):', {r:dict(sorted(v.items(), key=lambda kv:-kv[1])) for r,v in sorted(dr.items())})
    # hairline: roots within 12 mm of a scalp vertex with coverage < 0.9, front half
    cz = sc_p[:,2].mean(); edge = sc_p[(sc_c<0.9)]
    eg = Grid(edge, 12.0) if len(edge) else None
    hl=[x for x in info if eg and x['root'][2]>cz and any(np.linalg.norm(edge[j]-x['root'])<12 for j in eg.near(x['root'],12))]
    print(f'   hairline (front, roots within 12 mm of the coverage edge): n={len(hl)} len {q([x["length"] for x in hl])} width {q([x["width"] for x in hl])} elev {q([x["elev"] for x in hl])} root off {q([x["off_root"] for x in hl])} kinds {dict((k,sum(1 for x in hl if (x["kind"] or x["tile"])==k)) for k in set((x["kind"] or x["tile"]) for x in hl))} uv v-range p50 {q([x["uv_v"][0] for x in hl],(50,))}-{q([x["uv_v"][1] for x in hl],(50,))}')
    cr=[x for x in info if x['root'][1]>top_y-30]
    az=[math.degrees(math.atan2(x['tdir'][0], x['tdir'][2])) for x in cr]
    print(f'   crown (roots within 30 mm of the top): n={len(cr)} len {q([x["length"] for x in cr])} width {q([x["width"] for x in cr])} elev {q([x["elev"] for x in cr])} azimuth spread (deg, p10/50/90) {q(az)} kinds {dict((k,sum(1 for x in cr if (x["kind"] or x["tile"])==k)) for k in set((x["kind"] or x["tile"]) for x in cr))}')
    if who=='ours':
        fl=[x for x in info if x['length']<25 and x['off_mean']>1.0]
        print(f'   flakes? short (<25 mm) cards standing off the scalp: n={len(fl)} by kind {dict((k,sum(1 for x in fl if x["kind"]==k)) for k in set(x["kind"] for x in fl))} tiles {dict((k,sum(1 for x in fl if x["tile"]==k)) for k in set(x["tile"] for x in fl))} len {q([x["length"] for x in fl])} width {q([x["width"] for x in fl])} elev {q([x["elev"] for x in fl])}')
