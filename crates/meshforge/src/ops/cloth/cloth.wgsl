// Cloth XPBD on the GPU (meshforge `gpu` feature): the same substep as the
// CPU solver in `mod.rs` (predict, stretch/shear, bending, long-range
// attachments, collider contact with friction), with stretch solved by
// graph colour (Gauss-Seidel per colour) instead of the CPU's mesh-order
// block sweeps. Self-collision is not here: a cloth with it stays on the CPU.
//
// Two ways to run it (see gpu.rs):
// - `frame_small`: one workgroup runs a whole frame in one dispatch, with
//   barriers between phases (no dispatch overhead; small cloths).
// - `k_*`: one dispatch per phase and colour, any size.
// Both call the same phase functions below.

struct Params {
    // n (vertex slots), n_free, n_colliders, n_binds
    a: vec4<u32>,
    // stretch colours, iso colours, bend colours, attachments present
    b: vec4<u32>,
    // data offsets: w, free, stretch, iso
    o1: vec4<u32>,
    // data offsets: bend, attach start, attach, bind vertices
    o2: vec4<u32>,
    // work offsets: lam, planes, plane_from (+reach), 0
    o3: vec4<u32>,
    // h, damping factor per substep, thickness, friction
    f: vec4<f32>,
    // gravity, |gravity|
    g: vec4<f32>,
    // stretch iterations, substeps, 0, 0
    c: vec4<u32>,
    // plane refresh time (PLANE_REFRESH * h), 0, 0, 0
    f2: vec4<f32>,
    // colour ranges (start, end, 0, 0): stretch, then iso, then bend
    ranges: array<vec4<u32>, 192>,
}

struct Frame {
    // moving (0/1), window length (substeps), 0, stretch sweep starts backwards (0/1)
    a: vec4<u32>,
    // bind positions offset in C (words), 0, 0, 0
    b: vec4<u32>,
    // fastest collider vertex (m/s), 0, 0, 0
    f: vec4<f32>,
}

struct Step {
    a: vec4<u32>,
    f: vec4<f32>,
}

@group(0) @binding(0) var<uniform> P: Params;
// x [0, n), prev [n, 2n), v [2n, 3n), pin_pos [3n, 4n)
@group(0) @binding(1) var<storage, read_write> S: array<vec4<f32>>;
// constraints (u32 and f32 bits)
@group(0) @binding(2) var<storage, read> D: array<u32>;
// collider snapshots (headers, BVH, normals) and bound pin positions
@group(0) @binding(3) var<storage, read> C: array<u32>;
// lam, contact planes, plane_from/reach
@group(0) @binding(4) var<storage, read_write> W: array<f32>;
@group(0) @binding(5) var<uniform> F: Frame;
@group(0) @binding(6) var<uniform> T: Step;

const HDR: u32 = 12u;
const NONE: u32 = 0xffffffffu;
const PLANE: u32 = 20u;
const SECOND_PLANE_COS: f32 = 0.5;
const BARY_EPS: f32 = 1e-5;
const CREASE_DET_MIN: f32 = 0.25;
const PI: f32 = 3.14159265358979;

fn df(i: u32) -> f32 { return bitcast<f32>(D[i]); }
fn cf(i: u32) -> f32 { return bitcast<f32>(C[i]); }
fn cv3(i: u32) -> vec3<f32> { return vec3<f32>(cf(i), cf(i + 1u), cf(i + 2u)); }
fn wv3(i: u32) -> vec3<f32> { return vec3<f32>(W[i], W[i + 1u], W[i + 2u]); }
fn put3(i: u32, v: vec3<f32>) { W[i] = v.x; W[i + 1u] = v.y; W[i + 2u] = v.z; }
fn nv() -> u32 { return P.a.x; }
fn X(i: u32) -> vec3<f32> { return S[i].xyz; }
fn setx(i: u32, p: vec3<f32>) { S[i] = vec4<f32>(p, 0.0); }
fn inv_mass(i: u32) -> f32 { return df(P.o1.x + i); }
fn free_vert(k: u32) -> u32 { return D[P.o1.y + k]; }

fn normalize0(a: vec3<f32>) -> vec3<f32> {
    let l = length(a);
    if (l > 1.8e-37 && l < 3.0e38) { return a * (1.0 / l); }
    return vec3<f32>(0.0);
}

// ---------------------------------------------------------------- phases

fn predict(k: u32) {
    let i = free_vert(k);
    let n = nv();
    let h = P.f.x;
    let v = (S[2u * n + i].xyz + P.g.xyz * h) * P.f.y;
    S[2u * n + i] = vec4<f32>(v, 0.0);
    let x = X(i);
    S[n + i] = vec4<f32>(x, 0.0);
    setx(i, x + v * h);
}

fn stretch(k: u32, first: bool) {
    let b = P.o1.z + 5u * k;
    let i = D[b];
    let j = D[b + 1u];
    let rest = df(b + 2u);
    let inv_denom = df(b + 3u);
    let at = df(b + 4u);
    let li = P.o3.x + k;
    var lam = W[li];
    if (first) {
        lam = 0.0;
        W[li] = 0.0;
    }
    let xi = X(i);
    let xj = X(j);
    let d = xj - xi;
    let l = length(d);
    if (l <= 1e-12) { return; }
    let dl = (-(l - rest) - at * lam) * inv_denom;
    W[li] = lam + dl;
    let nn = d * (dl / l);
    setx(i, xi - nn * inv_mass(i));
    setx(j, xj + nn * inv_mass(j));
}

fn iso(k: u32) {
    let b = P.o1.w + 9u * k;
    var kv = vec3<f32>(0.0);
    for (var m = 0u; m < 4u; m++) {
        kv = kv + X(D[b + m]) * df(b + 4u + m);
    }
    let dl = kv * df(b + 8u);
    for (var m = 0u; m < 4u; m++) {
        let vi = D[b + m];
        setx(vi, X(vi) + dl * (df(b + 4u + m) * inv_mass(vi)));
    }
}

fn bend(k: u32) {
    let b = P.o2.x + 6u * k;
    let v1 = D[b];
    let v2 = D[b + 1u];
    let v3 = D[b + 2u];
    let v4 = D[b + 3u];
    let rest = df(b + 4u);
    let alpha = df(b + 5u);
    let x1 = X(v1);
    let x2 = X(v2);
    let x3 = X(v3);
    let x4 = X(v4);
    let e = x4 - x3;
    let el2 = dot(e, e);
    let n1 = cross(x1 - x3, x1 - x4);
    let n2 = cross(x2 - x4, x2 - x3);
    let l1 = dot(n1, n1);
    let l2 = dot(n2, n2);
    if (el2 <= 1e-20 || l1 <= 1e-24 || l2 <= 1e-24) { return; }
    let el = sqrt(el2);
    let q1 = n1 * (1.0 / l1);
    let q2 = n2 * (1.0 / l2);
    let a = n1 * (1.0 / sqrt(l1));
    let bb = n2 * (1.0 / sqrt(l2));
    let theta = atan2(dot(cross(a, bb), e) / el, dot(a, bb));
    let g1 = q1 * (-el);
    let g2 = q2 * (-el);
    let g3 = (q1 * (dot(x1 - x4, e) / el) + q2 * (dot(x2 - x4, e) / el)) * -1.0;
    let g4 = q1 * (dot(x1 - x3, e) / el) + q2 * (dot(x2 - x3, e) / el);
    var c = theta - rest;
    if (c > PI) { c -= 2.0 * PI; } else if (c < -PI) { c += 2.0 * PI; }
    let w1 = inv_mass(v1);
    let w2 = inv_mass(v2);
    let w3 = inv_mass(v3);
    let w4 = inv_mass(v4);
    let h = P.f.x;
    let denom = alpha / (h * h) + w1 * dot(g1, g1) + w2 * dot(g2, g2) + w3 * dot(g3, g3) + w4 * dot(g4, g4);
    if (denom <= 0.0) { return; }
    let dl = -c / denom;
    setx(v1, x1 + g1 * (w1 * dl));
    setx(v2, x2 + g2 * (w2 * dl));
    setx(v3, x3 + g3 * (w3 * dl));
    setx(v4, x4 + g4 * (w4 * dl));
}

fn attach(k: u32) {
    let i = free_vert(k);
    let s = D[P.o2.y + k];
    let e = D[P.o2.y + k + 1u];
    let n = nv();
    for (var a = s; a < e; a++) {
        let pin = D[P.o2.z + 2u * a];
        let dist = df(P.o2.z + 2u * a + 1u);
        let p = S[3u * n + pin].xyz;
        let d = X(i) - p;
        let l2 = dot(d, d);
        if (l2 > dist * dist) {
            let l = sqrt(l2);
            setx(i, p + d * (dist / l));
        }
    }
}

// Bound pins: positions worked out on the CPU per substep.
fn bind(bi: u32, step: u32) {
    let v = D[P.o2.w + bi];
    let o = F.b.x + (step * P.a.w + bi) * 4u;
    if (cf(o + 3u) != 0.0) {
        let p = cv3(o);
        setx(v, p);
        S[3u * nv() + v] = vec4<f32>(p, 0.0);
    }
}

// ---------------------------------------------------------------- colliders

struct Hit {
    found: bool,
    tri: u32,
    point: vec3<f32>,
    bary: vec3<f32>,
    d2: f32,
}

struct CHit {
    found: bool,
    sd: f32,
    point: vec3<f32>,
    normal: vec3<f32>,
    vel: vec3<f32>,
}

fn box_d2(nb: u32, p: vec3<f32>) -> f32 {
    let mn = cv3(nb);
    let mx = cv3(nb + 3u);
    let d = max(max(mn - p, vec3<f32>(0.0)), p - mx);
    return d.x * d.x + d.y * d.y + d.z * d.z;
}

struct Closest {
    q: vec3<f32>,
    bary: vec3<f32>,
}

fn closest_on_tri(p: vec3<f32>, a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> Closest {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if (d1 <= 0.0 && d2 <= 0.0) { return Closest(a, vec3<f32>(1.0, 0.0, 0.0)); }
    let bp = p - b;
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if (d3 >= 0.0 && d4 <= d3) { return Closest(b, vec3<f32>(0.0, 1.0, 0.0)); }
    let vc = d1 * d4 - d3 * d2;
    if (vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 && d1 > d3) {
        let t = d1 / (d1 - d3);
        return Closest(a + ab * t, vec3<f32>(1.0 - t, t, 0.0));
    }
    let cp = p - c;
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if (d6 >= 0.0 && d5 <= d6) { return Closest(c, vec3<f32>(0.0, 0.0, 1.0)); }
    let vb = d5 * d2 - d1 * d6;
    if (vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 && d2 > d6) {
        let t = d2 / (d2 - d6);
        return Closest(a + ac * t, vec3<f32>(1.0 - t, 0.0, t));
    }
    let va = d3 * d6 - d5 * d4;
    if (va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 && (d4 - d3) + (d5 - d6) > 0.0) {
        let t = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return Closest(b + (c - b) * t, vec3<f32>(0.0, 1.0 - t, t));
    }
    let sum = va + vb + vc;
    if (!(sum > 0.0 && sum < 3.0e38)) {
        let da = dot(ap, ap);
        let db = dot(bp, bp);
        let dc = dot(cp, cp);
        if (da <= db && da <= dc) { return Closest(a, vec3<f32>(1.0, 0.0, 0.0)); }
        if (db <= dc) { return Closest(b, vec3<f32>(0.0, 1.0, 0.0)); }
        return Closest(c, vec3<f32>(0.0, 0.0, 1.0));
    }
    let den = 1.0 / sum;
    let s = vb * den;
    let t = vc * den;
    return Closest(a + ab * s + ac * t, vec3<f32>(1.0 - s - t, s, t));
}

// Header words: 0 nodes, 1 nodes_off, 2 leaf verts, 3 tri_id, 4 tris,
// 5 face_n, 6 edge_n, 7 vert_n, 8 vel (NONE: static).
fn closest(hb: u32, p: vec3<f32>, max_d2: f32, filt: bool, fnrm: vec3<f32>) -> Hit {
    var best = Hit(false, 0u, vec3<f32>(0.0), vec3<f32>(0.0), 0.0);
    if (C[hb] == 0u) { return best; }
    let nodes = C[hb + 1u];
    let leaf = C[hb + 2u];
    let tid = C[hb + 3u];
    let fno = C[hb + 5u];
    var best_d2 = max_d2;
    var stack: array<vec2<u32>, 64>;
    var sp = 1u;
    stack[0] = vec2<u32>(0u, bitcast<u32>(box_d2(nodes, p)));
    // A tree visits each node at most once; the guard only stops a damaged
    // snapshot from hanging the device.
    let max_visits = C[hb] + 1u;
    var guard = 0u;
    while (sp > 0u) {
        guard += 1u;
        if (guard > max_visits) { break; }
        sp -= 1u;
        let ni = stack[sp].x;
        let nd = bitcast<f32>(stack[sp].y);
        if (nd > best_d2) { continue; }
        let nb = nodes + 8u * ni;
        let first = C[nb + 6u];
        let count = min(C[nb + 7u], 64u);
        if (count > 0u) {
            for (var i = first; i < first + count; i++) {
                let t = C[tid + i];
                if (filt && !(dot(cv3(fno + 3u * t), fnrm) < SECOND_PLANE_COS)) { continue; }
                let vb = leaf + 9u * i;
                let r = closest_on_tri(p, cv3(vb), cv3(vb + 3u), cv3(vb + 6u));
                let dq = r.q - p;
                let d2 = dot(dq, dq);
                if (d2 < best_d2 || (!best.found && d2 <= best_d2)) {
                    best_d2 = d2;
                    best = Hit(true, t, r.q, r.bary, d2);
                }
            }
        } else {
            let l = first;
            let r = first + 1u;
            let dl = box_d2(nodes + 8u * l, p);
            let dr = box_d2(nodes + 8u * r, p);
            var near = l; var dn = dl; var far = r; var dfar = dr;
            if (!(dl <= dr)) { near = r; dn = dr; far = l; dfar = dl; }
            if (dfar <= best_d2 && sp < 64u) {
                stack[sp] = vec2<u32>(far, bitcast<u32>(dfar));
                sp += 1u;
            }
            if (dn <= best_d2 && sp < 64u) {
                stack[sp] = vec2<u32>(near, bitcast<u32>(dn));
                sp += 1u;
            }
        }
    }
    return best;
}

fn pseudo_normal(hb: u32, t: u32, bary: vec3<f32>) -> vec3<f32> {
    let z0 = bary.x <= BARY_EPS;
    let z1 = bary.y <= BARY_EPS;
    let z2 = bary.z <= BARY_EPS;
    let cnt = u32(z0) + u32(z1) + u32(z2);
    let fnrm = cv3(C[hb + 5u] + 3u * t);
    if (cnt == 1u) {
        var k = 0u;
        if (z1) { k = 1u; } else if (z2) { k = 2u; }
        return cv3(C[hb + 6u] + 9u * t + 3u * k);
    }
    if (cnt == 2u) {
        var k = 0u;
        if (!z1) { k = 1u; } else if (!z2) { k = 2u; }
        if (z0 && z1 && z2) { k = 0u; }
        let vi = C[C[hb + 4u] + 3u * t + k];
        let vn = cv3(C[hb + 7u] + 3u * vi);
        if (all(vn == vec3<f32>(0.0))) { return fnrm; }
        return vn;
    }
    return fnrm;
}

fn velocity_at(hb: u32, t: u32, bary: vec3<f32>) -> vec3<f32> {
    let vo = C[hb + 8u];
    if (vo == NONE) { return vec3<f32>(0.0); }
    let tb = C[hb + 4u] + 3u * t;
    return cv3(vo + 3u * C[tb]) * bary.x + cv3(vo + 3u * C[tb + 1u]) * bary.y + cv3(vo + 3u * C[tb + 2u]) * bary.z;
}

fn to_hit(hb: u32, p: vec3<f32>, h: Hit) -> CHit {
    let pn = pseudo_normal(hb, h.tri, h.bary);
    let d = p - h.point;
    let dist = sqrt(max(h.d2, 0.0));
    let outside = dot(d, pn) >= 0.0;
    var nrm = pn;
    if (outside && dist > 1e-7) { nrm = d * (1.0 / dist); }
    var sd = dist;
    if (!outside) { sd = -dist; }
    return CHit(true, sd, h.point, nrm, velocity_at(hb, h.tri, h.bary));
}

fn query(hb: u32, p: vec3<f32>, radius: f32) -> CHit {
    let h = closest(hb, p, radius * radius, false, vec3<f32>(0.0));
    if (!h.found) { return CHit(false, 0.0, vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0)); }
    return to_hit(hb, p, h);
}

fn query_second(hb: u32, p: vec3<f32>, radius: f32, n: vec3<f32>) -> CHit {
    let h = closest(hb, p, radius * radius, true, n);
    if (!h.found) { return CHit(false, 0.0, vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0)); }
    let r = to_hit(hb, p, h);
    if (dot(r.normal, n) < SECOND_PLANE_COS && r.sd >= 0.0) { return r; }
    return CHit(false, 0.0, vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0));
}

fn hdr(window: u32, c: u32) -> u32 {
    return (window * P.a.z + c) * HDR;
}

fn refresh(k: u32, window: u32) {
    let i = free_vert(k);
    let n = nv();
    let x = X(i);
    let v = S[2u * n + i].xyz;
    let t = P.f2.x;
    let th = P.f.z;
    var r = 2.0 * th + 2.0 * length(v) * t + P.g.w * t * t;
    if (F.a.x != 0u && F.f.x > 0.0) { r = r + 2.0 * F.f.x * t; }
    let fo = P.o3.z + 4u * k;
    put3(fo, x);
    W[fo + 3u] = r;
    let moving = F.a.x != 0u;
    for (var c = 0u; c < P.a.z; c++) {
        let hb = hdr(window, c);
        let po = P.o3.y + (k * P.a.z + c) * PLANE;
        let h = query(hb, x, r);
        W[po] = select(0.0, 1.0, h.found);
        W[po + 10u] = 0.0;
        if (!h.found) { continue; }
        put3(po + 1u, h.point);
        put3(po + 4u, h.normal);
        put3(po + 7u, select(vec3<f32>(0.0), h.vel, moving));
        let h2 = query_second(hb, x, r, h.normal);
        if (h2.found) {
            W[po + 10u] = 1.0;
            put3(po + 11u, h2.point);
            put3(po + 14u, h2.normal);
            put3(po + 17u, select(vec3<f32>(0.0), h2.vel, moving));
        }
    }
}

struct Push {
    a: f32,
    b: f32,
}

fn crease_push(d1: f32, d2: f32, c: f32) -> Push {
    if (d1 <= 0.0 && d2 <= 0.0) { return Push(0.0, 0.0); }
    let a = max(d1, 0.0);
    if (d2 - c * a <= 0.0) { return Push(a, 0.0); }
    let b = max(d2, 0.0);
    if (d1 - c * b <= 0.0) { return Push(0.0, b); }
    let det = 1.0 - c * c;
    if (det >= CREASE_DET_MIN) {
        return Push(max((d1 - c * d2) / det, 0.0), max((d2 - c * d1) / det, 0.0));
    }
    return Push(0.5 * a, 0.5 * b);
}

// Contact against every collider, then the velocity update with friction.
fn collide(k: u32, window: u32, shift: f32) {
    let i = free_vert(k);
    let n = nv();
    let h = P.f.x;
    let inv_h = 1.0 / h;
    let prev = S[n + i].xyz;
    var p = X(i);
    if (P.a.z == 0u) {
        S[2u * n + i] = vec4<f32>((p - prev) * inv_h, 0.0);
        return;
    }
    let th = P.f.z;
    let moving = F.a.x != 0u;
    let um = F.f.x;
    let moved = length(p - prev);
    var n_sum = vec3<f32>(0.0);
    var depth_sum = 0.0;
    var u_sum = vec3<f32>(0.0);
    let fo = P.o3.z + 4u * k;
    let fresh = length(p - wv3(fo)) + th <= W[fo + 3u];
    for (var c = 0u; c < P.a.z; c++) {
        let hb = hdr(window, c);
        let po = P.o3.y + (k * P.a.z + c) * PLANE;
        var radius = th + moved + 1e-6;
        if (moving) { radius = th + moved + shift * um + 1e-6; }
        var found = false;
        var sd = 0.0;
        var nrm = vec3<f32>(0.0);
        var u = vec3<f32>(0.0);
        if (fresh) {
            if (W[po] != 0.0) {
                found = true;
                nrm = wv3(po + 4u);
                sd = dot(p - wv3(po + 1u), nrm);
                u = wv3(po + 7u);
            }
        } else {
            let q = query(hb, p, radius);
            if (q.found) {
                found = true;
                sd = q.sd;
                nrm = q.normal;
                if (moving) { u = q.vel; }
            }
        }
        if (!found) { continue; }
        if (moving) { sd = sd - shift * dot(u, nrm); }
        var found2 = false;
        var sd2 = 0.0;
        var n2 = vec3<f32>(0.0);
        var u2 = vec3<f32>(0.0);
        if (fresh) {
            if (W[po + 10u] != 0.0) {
                found2 = true;
                n2 = wv3(po + 14u);
                sd2 = dot(p - wv3(po + 11u), n2);
                u2 = wv3(po + 17u);
            }
        } else {
            let q = query_second(hb, p, radius, nrm);
            if (q.found) {
                found2 = true;
                sd2 = q.sd;
                n2 = q.normal;
                if (moving) { u2 = q.vel; }
            }
        }
        if (found2) {
            if (moving) { sd2 = sd2 - shift * dot(u2, n2); }
            let pp = crease_push(th - sd, th - sd2, dot(nrm, n2));
            if (pp.a + pp.b <= 0.0) { continue; }
            let push = nrm * pp.a + n2 * pp.b;
            p = p + push;
            n_sum = n_sum + push;
            depth_sum += pp.a + pp.b;
            if (moving) { u_sum = u_sum + u * pp.a + u2 * pp.b; }
            continue;
        }
        let depth = th - sd;
        if (depth <= 0.0) { continue; }
        p = p + nrm * depth;
        n_sum = n_sum + nrm * depth;
        depth_sum += depth;
        if (moving) { u_sum = u_sum + u * depth; }
    }
    setx(i, p);
    // Coulomb friction on the velocity (see mod.rs `substep`).
    let mu = P.f.w;
    var v = (p - prev) * inv_h;
    if (depth_sum > 0.0) {
        let nn = n_sum * (1.0 / max(length(n_sum), 1e-30));
        var r = v;
        if (moving) { r = v - u_sum * (1.0 / depth_sum); }
        let vt = r - nn * dot(r, nn);
        let lt = length(vt);
        if (lt > 0.0) {
            let f = min(mu * depth_sum * inv_h / lt, 1.0);
            v = v - vt * f;
        }
    }
    S[2u * n + i] = vec4<f32>(v, 0.0);
}

// ---------------------------------------------------------------- one workgroup, whole frame

const WG: u32 = 256u;

fn sync() {
    storageBarrier();
    workgroupBarrier();
}

@compute @workgroup_size(256)
fn frame_small(@builtin(local_invocation_index) tid: u32) {
    let nf = P.a.y;
    let ns = P.b.x;
    let ni = P.b.y;
    let nb = P.b.z;
    let substeps = P.c.y;
    let iters = P.c.x;
    let win = F.a.y;
    let moving = F.a.x != 0u;
    var back = F.a.w != 0u;
    for (var step = 0u; step < substeps; step++) {
        let start = (step / win) * win;
        var window = 0u;
        if (moving) { window = step / win; }
        if (P.a.z > 0u && step == start) {
            for (var k = tid; k < nf; k += WG) { refresh(k, window); }
            sync();
        }
        if (moving && P.a.w > 0u) {
            for (var b = tid; b < P.a.w; b += WG) { bind(b, step); }
            sync();
        }
        for (var k = tid; k < nf; k += WG) { predict(k); }
        sync();
        for (var it = 0u; it < iters; it++) {
            for (var c = 0u; c < ns; c++) {
                var cc = c;
                if (back) { cc = ns - 1u - c; }
                let r = P.ranges[cc];
                for (var k = r.x + tid; k < r.y; k += WG) { stretch(k, it == 0u); }
                sync();
            }
            back = !back;
        }
        for (var c = 0u; c < ni; c++) {
            let r = P.ranges[ns + c];
            for (var k = r.x + tid; k < r.y; k += WG) { iso(k); }
            sync();
        }
        for (var c = 0u; c < nb; c++) {
            let r = P.ranges[ns + ni + c];
            for (var k = r.x + tid; k < r.y; k += WG) { bend(k); }
            sync();
        }
        if (P.b.w != 0u) {
            for (var k = tid; k < nf; k += WG) { attach(k); }
            sync();
        }
        var shift = 0.0;
        if (moving) { shift = f32(step + 1u - start) * P.f.x; }
        for (var k = tid; k < nf; k += WG) { collide(k, window, shift); }
        sync();
    }
}

// ---------------------------------------------------------------- one dispatch per phase

@compute @workgroup_size(64)
fn k_predict(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x < P.a.y) { predict(g.x); }
}

@compute @workgroup_size(64)
fn k_stretch(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = T.a.x + g.x;
    if (k < T.a.y) { stretch(k, T.a.z != 0u); }
}

@compute @workgroup_size(64)
fn k_iso(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = T.a.x + g.x;
    if (k < T.a.y) { iso(k); }
}

@compute @workgroup_size(64)
fn k_bend(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = T.a.x + g.x;
    if (k < T.a.y) { bend(k); }
}

@compute @workgroup_size(64)
fn k_attach(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x < P.a.y) { attach(g.x); }
}

@compute @workgroup_size(64)
fn k_refresh(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x < P.a.y) { refresh(g.x, T.a.x); }
}

@compute @workgroup_size(64)
fn k_bind(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x < P.a.w) { bind(g.x, T.a.x); }
}

@compute @workgroup_size(64)
fn k_collide(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x < P.a.y) { collide(g.x, T.a.x, T.f.x); }
}
