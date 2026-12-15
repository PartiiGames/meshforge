// The cap scene for the stiff-cloth demo (web/cap.html) and its node
// timing: a six-panel (or five-panel) cap crown on a head form (a sphere,
// radius 0.10 m), the front of the band pinned and bound to a rigid bill,
// and the head's turn and nod. A port of
// crates/meshforge/examples/support/cap_scene.rs (same constants and
// layout; f64 arithmetic here, so positions agree to about 1e-7 m, the
// topology exactly). Z up, metres. Generated: no assets.
//
// SPDX-License-Identifier: MIT OR Apache-2.0

export const HEAD_R = 0.1;
export const BAND_R = 0.096;
export const CROWN_H = 0.085;
export const PIN_HALF_DEG = 65;
export const BILL_HALF_DEG = 65;
/** The bill collider starts this far out from the band (the drawn bill reaches the band). */
export const BILL_GAP = 0.012;
/** Five panels: how far the front fold stands out of the round crown. */
export const FOLD_PEAK = 0.15;
const PI = Math.PI;

const azimuth = (x, y) => Math.atan2(y, x);
const foldFactor = (a, peak) => {
  const t = 1 - Math.abs(a) / (PI / 3);
  return t <= 0 ? 1 : 1 + peak * t * t;
};

/** Height of the band above the head's centre for a cloth `thickness` (the band rests on the head). */
export const bandZ = (thickness = 0.005) => Math.sqrt(HEAD_R * HEAD_R - (BAND_R - thickness) ** 2);

/**
 * The crown at resolution `p` (6p columns at the band; p = 18 gives 2,161
 * vertices): `{positions, indices, faceSizes, look, front, back, bandFront}`.
 * `look` per face: 0 side or back panel, 1 front panel, 2 seam, 3 button;
 * `front`/`back` per vertex (azimuth within 60° of +X / -X).
 */
export function cap(p = 18, zb = bandZ(), panels = 'six') {
  const n0 = 6 * p;
  const nr = Math.round(p * 1.4);
  const ds = ((PI / 2) * (BAND_R + CROWN_H)) / 2 / nr;
  const rings = [];
  let n = n0;
  for (let i = 0; i < nr; i++) {
    const th = (PI / 2) * (1 - i / nr);
    const r = BAND_R * Math.sin(th);
    if ((2 * PI * r) / n < 0.5 * ds && n % 2 === 0 && n > 6) n /= 2;
    rings.push([r, zb + CROWN_H * Math.cos(th), n]);
  }
  const v = [];
  const start = [];
  rings.forEach(([r, z, n], k) => {
    start.push(v.length / 3);
    const ramp = Math.min(k / 2, 1);
    for (let j = 0; j < n; j++) {
      let a = (2 * PI * j) / n;
      if (a > PI) a -= 2 * PI;
      const rr = panels === 'five' ? r * (1 + ramp * (foldFactor(a, FOLD_PEAK) - 1)) : r;
      v.push(rr * Math.cos(a), rr * Math.sin(a), z);
    }
  });
  const top = v.length / 3;
  v.push(0, 0, zb + CROWN_H);
  const seamsFive = [-130, -60, 60, 130, 180].map((d) => (d * PI) / 180);
  const kind = (j, n, ring) => {
    if (ring + 2 >= rings.length || n % 6 !== 0) return 3;
    if (panels !== 'five') {
      const per = n / 6;
      const panel = Math.floor(j / per);
      const jj = j % per;
      if (jj === 0 || jj + 1 === per) return 2;
      return panel === 0 || panel === 5 ? 1 : 0;
    }
    const da = (2 * PI) / n;
    let a = da * (j + 0.5);
    if (a > PI) a -= 2 * PI;
    const near = seamsFive.some((s) => {
      let d = Math.abs(a - s);
      if (d > PI) d = 2 * PI - d;
      return d < 0.75 * da;
    });
    return near ? 2 : Math.abs(a) < PI / 3 ? 1 : 0;
  };
  const idx = [];
  const sizes = [];
  const look = [];
  const face = (f, kd) => {
    idx.push(...f);
    sizes.push(f.length);
    look.push(kd);
  };
  for (let k = 0; k < rings.length - 1; k++) {
    const [n0k, n1] = [rings[k][2], rings[k + 1][2]];
    const o = (j) => start[k] + (j % n0k);
    const i = (j) => start[k + 1] + (j % n1);
    if (n0k === n1) {
      for (let j = 0; j < n0k; j++) face([o(j), o(j + 1), i(j + 1), i(j)], kind(j, n0k, k));
    } else {
      for (let j = 0; j < n1; j++) {
        const kd = kind(j, n1, k);
        face([o(2 * j), o(2 * j + 1), i(j)], kd);
        face([o(2 * j + 1), o(2 * j + 2), i(j + 1)], kd);
        face([o(2 * j + 1), i(j + 1), i(j)], kd);
      }
    }
  }
  const k = rings.length - 1;
  const nl = rings[k][2];
  for (let j = 0; j < nl; j++) face([start[k] + j, start[k] + ((j + 1) % nl), top], 3);
  const nv = v.length / 3;
  const front = new Uint8Array(nv);
  const back = new Uint8Array(nv);
  for (let q = 0; q < nv; q++) {
    const [x, y] = [v[3 * q], v[3 * q + 1]];
    const horiz = x * x + y * y > 1e-8;
    const a = Math.abs(azimuth(x, y));
    front[q] = horiz && a <= PI / 3 + 1e-4 ? 1 : 0;
    back[q] = horiz && a >= (2 * PI) / 3 - 1e-4 ? 1 : 0;
  }
  const bandFront = [];
  for (let j = 0; j < n0; j++) {
    let a = (2 * PI * j) / n0;
    if (a > PI) a -= 2 * PI;
    if (Math.abs(a) <= (PIN_HALF_DEG * PI) / 180 + 1e-4) bandFront.push(start[0] + j);
  }
  return {
    positions: new Float32Array(v),
    indices: new Uint32Array(idx),
    faceSizes: new Uint32Array(sizes),
    look: new Uint8Array(look),
    front,
    back,
    bandFront: new Uint32Array(bandFront),
  };
}

/** Quads (4 corners each) to triangles. */
function triangulate(idx, sizes) {
  const out = [];
  let o = 0;
  for (const s of sizes) {
    for (let k = 1; k < s - 1; k++) out.push(idx[o], idx[o + k], idx[o + k + 1]);
    o += s;
  }
  return new Uint32Array(out);
}

/**
 * The bill: a closed slab 3 mm thick on the band circle (±65° about the
 * front), from `start` out from the band (0 for the drawn bill, BILL_GAP
 * for the collider), 7.5 cm forward, pitched down 10°, curved down at the
 * sides. Triangles: `{positions, indices}`.
 */
export function bill(zb = bandZ(), start = 0) {
  const [na, nr, len] = [40, 8, 0.075];
  const half = (BILL_HALF_DEG * PI) / 180;
  const v = [];
  for (let layer = 0; layer < 2; layer++) {
    for (let i = 0; i <= nr; i++) {
      for (let j = 0; j <= na; j++) {
        const a = -half + (2 * half * j) / na;
        const u = i / nr;
        let reach = len * Math.max(Math.cos(((a / half) * PI) / 2), 0) ** 0.6;
        reach = Math.max(reach, start + 0.004);
        const r = BAND_R + 0.001 + start + u * (reach - start);
        const s = (a / half) ** 2;
        const t = (r - BAND_R) / len;
        const z = zb - 0.002 - 0.176 * (r - BAND_R) - 0.012 * s * t - 0.003 * layer;
        v.push(r * Math.cos(a), r * Math.sin(a), z);
      }
    }
  }
  const w = na + 1;
  const id = (l, i, j) => l * (nr + 1) * w + i * w + j;
  const q = [];
  for (let i = 0; i < nr; i++) {
    for (let j = 0; j < na; j++) {
      q.push([id(0, i, j), id(0, i + 1, j), id(0, i + 1, j + 1), id(0, i, j + 1)]);
      q.push([id(1, i, j), id(1, i, j + 1), id(1, i + 1, j + 1), id(1, i + 1, j)]);
    }
  }
  for (let j = 0; j < na; j++) {
    q.push([id(0, 0, j), id(0, 0, j + 1), id(1, 0, j + 1), id(1, 0, j)]);
    q.push([id(0, nr, j + 1), id(0, nr, j), id(1, nr, j), id(1, nr, j + 1)]);
  }
  for (let i = 0; i < nr; i++) {
    q.push([id(0, i + 1, 0), id(0, i, 0), id(1, i, 0), id(1, i + 1, 0)]);
    q.push([id(0, i, na), id(0, i + 1, na), id(1, i + 1, na), id(1, i, na)]);
  }
  return { positions: new Float32Array(v), indices: triangulate(q.flat(), q.map(() => 4)) };
}

/**
 * The bill as drawn: `bill(zb, 0)` raised 2 mm, so its top is flush with
 * the band (as the native stills draw it). Render only: the collider is
 * `bill(zb, BILL_GAP)`, and the band is bound to it where it starts.
 * Without the lift a 2 mm step between the band's lower edge and the
 * bill's top shows the head form through it.
 */
export function billLook(zb = bandZ()) {
  const b = bill(zb, 0);
  for (let i = 2; i < b.positions.length; i += 3) b.positions[i] += 0.002;
  return b;
}

/** The head form: a UV sphere of radius HEAD_R about the origin (Z up), triangles, outward. */
export function head(seg = 64, rings = 32) {
  const v = [0, 0, HEAD_R];
  for (let i = 1; i < rings; i++) {
    const th = (PI * i) / rings;
    for (let j = 0; j < seg; j++) {
      const ph = (2 * PI * j) / seg;
      v.push(HEAD_R * Math.sin(th) * Math.cos(ph), HEAD_R * Math.sin(th) * Math.sin(ph), HEAD_R * Math.cos(th));
    }
  }
  v.push(0, 0, -HEAD_R);
  const bottom = v.length / 3 - 1;
  const at = (i, j) => 1 + (i - 1) * seg + (j % seg);
  const t = [];
  for (let j = 0; j < seg; j++) t.push(0, at(1, j), at(1, j + 1));
  for (let i = 1; i < rings - 1; i++) {
    for (let j = 0; j < seg; j++) t.push(at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j), at(i + 1, j + 1), at(i, j + 1));
  }
  for (let j = 0; j < seg; j++) t.push(bottom, at(rings - 1, j + 1), at(rings - 1, j));
  return { positions: new Float32Array(v), indices: new Uint32Array(t) };
}

const ease = (t) => {
  t = Math.min(Math.max(t, 0), 1);
  return t * t * (3 - 2 * t);
};

/**
 * Head pose at frame `f`: [yaw about Z through the head's centre, nod
 * about Y through the neck at z = -0.1], radians. Settle 36 frames, turn
 * +40°, -40°, 0 (to frame 144), nod 25° down, 15° up, 0 (to 234), hold.
 */
export function pose(f) {
  const at = (k) => {
    if (f <= k[0][0]) return k[0][1];
    for (let i = 0; i + 1 < k.length; i++) {
      const [a, b] = [k[i], k[i + 1]];
      if (f <= b[0]) return a[1] + (b[1] - a[1]) * ease((f - a[0]) / (b[0] - a[0]));
    }
    return k[k.length - 1][1];
  };
  const yaw = at([[36, 0], [66, 40], [114, -40], [144, 0]]);
  const nod = at([[150, 0], [174, 25], [210, -15], [234, 0]]);
  return [(yaw * PI) / 180, (nod * PI) / 180];
}

/**
 * The head's pose as a column-major 4x4 (three.js Matrix4.elements, for
 * setColliderTransform): yaw about Z, then the nod about Y through the
 * neck point (0, 0, -0.1); front (+X) goes down for nod > 0.
 */
export function poseMatrix([yaw, nod]) {
  const [sy, cy] = [Math.sin(yaw), Math.cos(yaw)];
  const [sn, cn] = [Math.sin(nod), Math.cos(nod)];
  // p' = N (Y p + (0,0,0.1)) - (0,0,0.1), with Y the yaw and N the nod.
  const Y = [cy, -sy, 0, sy, cy, 0, 0, 0, 1]; // row-major 3x3
  const N = [cn, 0, sn, 0, 1, 0, -sn, 0, cn];
  const M = [0, 0, 0, 0, 0, 0, 0, 0, 0];
  for (let r = 0; r < 3; r++) for (let c = 0; c < 3; c++) for (let k = 0; k < 3; k++) M[3 * r + c] += N[3 * r + k] * Y[3 * k + c];
  // Translation: N (0,0,0.1) - (0,0,0.1).
  const t = [N[2] * 0.1, N[5] * 0.1, N[8] * 0.1 - 0.1];
  return new Float32Array([M[0], M[3], M[6], 0, M[1], M[4], M[7], 0, M[2], M[5], M[8], 0, t[0], t[1], t[2], 1]);
}

/**
 * Cloth options for the cap, as the boat runs of bench-blender/README.md
 * ("Shape matching: stiff shapes at 8 substeps"): preset twill, 8
 * substeps, stretch_iterations 2, Z-down gravity. `kind`: "structured"
 * (the front panels bend x20, stretch x3, shape 1e5, the rest 3e4), "soft"
 * (shape 3e4 everywhere: the twill preset's own) or "plain" (twill with
 * shape matching off, `shapeStiffness: 0`).
 */
export function capOptions(c, { kind = 'structured', substeps = 8 } = {}) {
  const n = c.front.length;
  const o = { preset: 'twill', substeps, stretchIterations: 2, gravity: [0, 0, -9.81], fps: 24 };
  if (kind === 'structured') {
    o.bendScale = new Float32Array(n).map((_, i) => (c.front[i] ? 20 : 1));
    o.stretchScale = new Float32Array(n).map((_, i) => (c.front[i] ? 3 : 1));
    o.shapeStiffness = new Float32Array(n).map((_, i) => (c.front[i] ? 1e5 : 3e4));
  } else if (kind === 'plain') {
    o.shapeStiffness = 0;
  } else if (kind !== 'soft') {
    throw new Error(`capOptions: kind is structured, soft or plain, got ${kind}`);
  }
  return o;
}

/** The head's pose at frame `f`, looping: the turn and nod (234 frames) again and again. */
export const loopPose = (f) => pose(f <= 0 ? 0 : ((f - 1) % 234) + 1);
