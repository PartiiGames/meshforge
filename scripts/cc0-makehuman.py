#!/usr/bin/env python3
"""Builds testdata/cc0/makehuman/ from MakeHuman's CC0 base mesh (hm08).

Usage: python3 scripts/cc0-makehuman.py <path/to/base.obj> <out_dir>

Input: makehuman/data/3dobjs/base.obj from
https://github.com/makehumancommunity/makehuman (assets CC0 1.0, see
LICENSE.md section C and LICENSE.ASSETS.md of that repository).

Outputs (metres, Y up, facing +Z, A-pose as in the base mesh):
- body_game.obj, body_phone.obj: the `body` group, triangulated and decimated
  to ~15k and ~8k triangles with quadric edge collapse (M. Garland,
  P. Heckbert, "Surface Simplification Using Quadric Error Metrics",
  SIGGRAPH 1997), written from the paper. Boundaries are preserved.
- body_full.obj: the `body` group triangulated, not decimated (~26.8k tris).
- shorts.obj, top.obj: base-layer garments cut from MakeHuman's own
  `helper-tights` mesh (a fitted bodysuit). Every render or export of the
  body must include them (owner's no-nudity rule).
- skeleton.txt: Mixamo-named joints placed at the centroids of the base
  mesh's `joint-*` helper cubes, plus in-chain twist joints at limb midpoints.
  One line per joint: `name parent_index x y z` (parent -1 for the root).

Pure Python 3, no dependencies. Deterministic.
"""
import heapq
import math
import sys

SCALE = 0.1  # MakeHuman units are decimetres.


def parse(path):
    verts, groups, g = [], {}, None
    for line in open(path):
        if line.startswith('v '):
            verts.append(tuple(float(x) * SCALE for x in line.split()[1:4]))
        elif line.startswith('g '):
            g = line.split()[1]
        elif line.startswith('f '):
            idx = [int(t.split('/')[0]) - 1 for t in line.split()[1:]]
            groups.setdefault(g, []).append(idx)
    return verts, groups


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def norm(a):
    return math.sqrt(dot(a, a))


def triangulate(verts, faces):
    tris = []
    for f in faces:
        if len(f) == 3:
            tris.append(tuple(f))
        elif len(f) == 4:
            a, b, c, d = f
            if norm(sub(verts[a], verts[c])) <= norm(sub(verts[b], verts[d])):
                tris += [(a, b, c), (a, c, d)]
            else:
                tris += [(a, b, d), (b, c, d)]
        else:
            for k in range(1, len(f) - 1):
                tris.append((f[0], f[k], f[k + 1]))
    return tris


def compact(verts, tris):
    used = sorted({v for t in tris for v in t})
    remap = {v: i for i, v in enumerate(used)}
    return [verts[v] for v in used], [tuple(remap[v] for v in t) for t in tris]


# ---------------------------------------------------------------- QEM


def plane_quadric(n, d, w):
    a, b, c = n
    return [w * x for x in (a * a, a * b, a * c, a * d, b * b, b * c, b * d, c * c, c * d, d * d)]


def qadd(p, q):
    return [x + y for x, y in zip(p, q)]


def qeval(q, v):
    x, y, z = v
    return (q[0] * x * x + 2 * q[1] * x * y + 2 * q[2] * x * z + 2 * q[3] * x
            + q[4] * y * y + 2 * q[5] * y * z + 2 * q[6] * y + q[7] * z * z + 2 * q[8] * z + q[9])


def qsolve(q):
    a = [[q[0], q[1], q[2]], [q[1], q[4], q[5]], [q[2], q[5], q[7]]]
    b = [-q[3], -q[6], -q[8]]
    det = (a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
           - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
           + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]))
    scale = max(abs(x) for row in a for x in row) or 1.0
    if abs(det) < 1e-9 * scale ** 3:
        return None
    out = []
    for k in range(3):
        m = [row[:] for row in a]
        for r in range(3):
            m[r][k] = b[r]
        dk = (m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
              - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
              + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]))
        out.append(dk / det)
    return tuple(out)


def decimate(verts, tris, target):
    pos = list(verts)
    tris = [list(t) for t in tris]
    alive = [True] * len(tris)
    vf = [set() for _ in pos]
    for i, t in enumerate(tris):
        for v in t:
            vf[v].add(i)
    Q = [[0.0] * 10 for _ in pos]
    edge_count = {}
    for i, t in enumerate(tris):
        p = [pos[v] for v in t]
        n = cross(sub(p[1], p[0]), sub(p[2], p[0]))
        ln = norm(n)
        if ln == 0:
            continue
        n = tuple(x / ln for x in n)
        q = plane_quadric(n, -dot(n, p[0]), ln * 0.5)
        for v in t:
            Q[v] = qadd(Q[v], q)
        for k in range(3):
            e = tuple(sorted((t[k], t[(k + 1) % 3])))
            edge_count[e] = edge_count.get(e, 0) + 1
    # Boundary edges: a heavy plane through the edge, perpendicular to the face.
    boundary_v = set()
    for i, t in enumerate(tris):
        p = [pos[v] for v in t]
        fn = cross(sub(p[1], p[0]), sub(p[2], p[0]))
        for k in range(3):
            a, b = t[k], t[(k + 1) % 3]
            if edge_count[tuple(sorted((a, b)))] == 1:
                boundary_v.update((a, b))
                ed = sub(pos[b], pos[a])
                n = cross(ed, fn)
                ln = norm(n)
                if ln == 0:
                    continue
                n = tuple(x / ln for x in n)
                q = plane_quadric(n, -dot(n, pos[a]), 1000.0 * dot(ed, ed))
                Q[a] = qadd(Q[a], q)
                Q[b] = qadd(Q[b], q)
    version = [0] * len(pos)

    def cost(a, b):
        q = qadd(Q[a], Q[b])
        cands = []
        s = qsolve(q)
        if s is not None:
            cands.append(s)
        mid = tuple((x + y) / 2 for x, y in zip(pos[a], pos[b]))
        cands += [pos[a], pos[b], mid]
        best = min(cands, key=lambda v: qeval(q, v))
        return qeval(q, best), best

    heap = []
    for (a, b) in sorted(edge_count):
        c, p = cost(a, b)
        heapq.heappush(heap, (c, a, b, version[a], version[b], p))
    nt = sum(alive)

    def valid(a, b, p):
        # Link condition: shared neighbours must be exactly the opposite corners.
        na = {v for f in vf[a] for v in tris[f]} - {a}
        nb = {v for f in vf[b] for v in tris[f]} - {b}
        shared = len(vf[a] & vf[b])
        if len((na & nb)) != shared:
            return False
        for v, other in ((a, b), (b, a)):
            for f in vf[v]:
                if other in tris[f]:
                    continue
                t = tris[f]
                old = [pos[x] for x in t]
                new = [p if x == v else pos[x] for x in t]
                n0 = cross(sub(old[1], old[0]), sub(old[2], old[0]))
                n1 = cross(sub(new[1], new[0]), sub(new[2], new[0]))
                l0, l1 = norm(n0), norm(n1)
                if l1 < 1e-14 or dot(n0, n1) < 0.3 * l0 * l1:
                    return False
        return True

    while nt > target and heap:
        c, a, b, va, vb, p = heapq.heappop(heap)
        if version[a] != va or version[b] != vb or not vf[a] or not vf[b]:
            continue
        if b not in {x for f in vf[a] for x in tris[f]}:
            continue
        if not valid(a, b, p):
            continue
        # Collapse b into a.
        for f in list(vf[a] & vf[b]):
            alive[f] = False
            nt -= 1
            for v in tris[f]:
                vf[v].discard(f)
        for f in vf[b]:
            tris[f] = [a if x == b else x for x in tris[f]]
            vf[a].add(f)
        vf[b] = set()
        pos[a] = p
        Q[a] = qadd(Q[a], Q[b])
        version[a] += 1
        version[b] += 1
        for v in sorted({x for f in vf[a] for x in tris[f]} - {a}):
            cc, pp = cost(a, v)
            heapq.heappush(heap, (cc, min(a, v), max(a, v), version[min(a, v)], version[max(a, v)], pp))
    out = [tuple(t) for i, t in enumerate(tris) if alive[i]]
    return compact(pos, out)


# ---------------------------------------------------------------- output


def write_obj(path, verts, tris, header):
    with open(path, 'w') as f:
        for h in header:
            f.write(f'# {h}\n')
        for v in verts:
            f.write('v %.5f %.5f %.5f\n' % v)
        for t in tris:
            f.write('f %d %d %d\n' % (t[0] + 1, t[1] + 1, t[2] + 1))


def centroid(verts, groups, name):
    vs = sorted({v for f in groups[name] for v in f})
    return tuple(sum(verts[v][k] for v in vs) / len(vs) for k in range(3))


def lerp(a, b, t):
    return tuple(x + (y - x) * t for x, y in zip(a, b))


def skeleton(verts, groups):
    J = lambda n: centroid(verts, groups, 'joint-' + n)
    joints = []  # (name, parent name, position)

    def add(name, parent, p):
        joints.append((name, parent, p))

    m = 'mixamorig:'
    add('Root', None, (0.0, 0.0, 0.0))
    add(m + 'Hips', 'Root', J('pelvis'))
    add(m + 'Spine', m + 'Hips', J('spine-3'))
    add(m + 'Spine1', m + 'Spine', J('spine-2'))
    add(m + 'Spine2', m + 'Spine1', J('spine-1'))
    add(m + 'Neck', m + 'Spine2', J('neck'))
    add(m + 'Head', m + 'Neck', J('head'))
    add(m + 'HeadTop_End', m + 'Head', J('head-2'))
    # joint-mouth is the jaw pivot inside the head; joint-jaw is the chin
    # tip on the skin, so the end marker is pulled 15% back inside.
    add('Jaw', m + 'Head', J('mouth'))
    add('Jaw_End', 'Jaw', lerp(J('mouth'), J('jaw'), 0.85))
    for k in range(4):
        add('tongue%02d' % k, 'Jaw' if k == 0 else 'tongue%02d' % (k - 1), J('tongue-%d' % (k + 1)))
    add('LeftEye', m + 'Head', J('l-eye'))
    add('RightEye', m + 'Head', J('r-eye'))
    for side, s in (('Left', 'l'), ('Right', 'r')):
        add(m + side + 'Shoulder', m + 'Spine2', J(s + '-clavicle'))
        sh, el, ha = J(s + '-shoulder'), J(s + '-elbow'), J(s + '-hand')
        add(m + side + 'Arm', m + side + 'Shoulder', sh)
        add(m + side + 'ArmTwist', m + side + 'Arm', lerp(sh, el, 0.5))
        add(m + side + 'ForeArm', m + side + 'ArmTwist', el)
        add(m + side + 'ForeArmTwist', m + side + 'ForeArm', lerp(el, ha, 0.5))
        add(m + side + 'Hand', m + side + 'ForeArmTwist', ha)
        for f, fname in enumerate(('Thumb', 'Index', 'Middle', 'Ring', 'Pinky')):
            for k in range(4):
                parent = m + side + 'Hand' if k == 0 else m + side + 'Hand%s%d' % (fname, k)
                p = J('%s-finger-%d-%d' % (s, f + 1, k + 1))
                if k == 3:
                    # Joint 4 sits on the fingertip skin; keep the end marker inside.
                    p = lerp(J('%s-finger-%d-3' % (s, f + 1)), p, 0.9)
                add(m + side + 'Hand%s%d' % (fname, k + 1), parent, p)
        add('socket_hand_' + s, m + side + 'Hand', J(s + '-hand-2'))
        add('hand_%s_weapon' % s, m + side + 'Hand', J(s + '-hand-3'))
        hip, kn, an = J(s + '-upper-leg'), J(s + '-knee'), J(s + '-ankle')
        add(m + side + 'UpLeg', m + 'Hips', hip)
        add(m + side + 'UpLegTwist', m + side + 'UpLeg', lerp(hip, kn, 0.5))
        add(m + side + 'Leg', m + side + 'UpLegTwist', kn)
        add(m + side + 'LegTwist', m + side + 'Leg', lerp(kn, an, 0.5))
        add(m + side + 'Foot', m + side + 'LegTwist', an)
        # joint-foot-1/2 lie on the sole and beyond the toes; the toe helpers
        # of toes 2 and 3 (base and tip) are inside the foot.
        add(m + side + 'ToeBase', m + side + 'Foot', lerp(J(s + '-toe-2-1'), J(s + '-toe-3-1'), 0.5))
        add(m + side + 'Toe_End', m + side + 'ToeBase', lerp(J(s + '-toe-2-4'), J(s + '-toe-3-4'), 0.5))
        add('ik_foot_' + s, 'Root', an)
    names = [j[0] for j in joints]
    return [(n, -1 if p is None else names.index(p), q) for n, p, q in joints]


def garment(verts, groups, keep):
    """Faces of helper-tights whose centroid passes `keep`."""
    faces = []
    for f in groups['helper-tights']:
        c = tuple(sum(verts[v][k] for v in f) / len(f) for k in range(3))
        if keep(c):
            faces.append(f)
    return compact(verts, triangulate(verts, faces))


def main():
    src, out = sys.argv[1], sys.argv[2]
    verts, groups = parse(src)
    J = lambda n: centroid(verts, groups, 'joint-' + n)
    body_v, body_t = compact(verts, triangulate(verts, groups['body']))
    hdr = ['Derived from MakeHuman base mesh hm08 (CC0 1.0), group "body", metres.',
           'Generated by scripts/cc0-makehuman.py. Nude body: never render or export',
           'without shorts.obj and top.obj (owner rule).']
    write_obj(f'{out}/body_full.obj', body_v, body_t, hdr + ['Triangulated, not decimated.'])
    for name, target in (('game', 15000), ('phone', 8000)):
        v, t = decimate(body_v, body_t, target)
        write_obj(f'{out}/body_{name}.obj', v, t, hdr + [f'QEM-decimated to {len(t)} triangles.'])
        print(name, len(v), 'verts', len(t), 'tris')
    # Base-layer garments from helper-tights (a fitted bodysuit).
    knee_y = J('l-knee')[1]
    hip_y = J('l-upper-leg')[1]
    waist_y = J('spine-3')[1]
    shoulder_x = J('l-shoulder')[0]
    chest_top_y = J('l-clavicle')[1] - 0.02
    thigh_cut = knee_y + 0.55 * (hip_y - knee_y)
    sv, st = garment(verts, groups, lambda c: thigh_cut <= c[1] <= waist_y + 0.02)
    write_obj(f'{out}/shorts.obj', sv, st, ['Base-layer shorts cut from MakeHuman helper-tights (CC0 1.0), metres.'])
    tv, tt = garment(verts, groups, lambda c: waist_y - 0.03 <= c[1] <= chest_top_y and abs(c[0]) <= shoulder_x + 0.03)
    write_obj(f'{out}/top.obj', tv, tt, ['Base-layer top cut from MakeHuman helper-tights (CC0 1.0), metres.'])
    print('shorts', len(st), 'top', len(tt))
    with open(f'{out}/skeleton.txt', 'w') as f:
        f.write('# Mixamo-named joints at MakeHuman hm08 joint-helper centroids (CC0 1.0), metres.\n')
        f.write('# name parent_index x y z   (bind = identity rotation at this position)\n')
        for n, p, q in skeleton(verts, groups):
            f.write('%s %d %.5f %.5f %.5f\n' % (n, p, *q))


if __name__ == '__main__':
    main()
