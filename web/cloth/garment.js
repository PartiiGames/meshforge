// Procedural test garments for the cloth demo and benchmarks: an abstract
// dress form (a mannequin torso: no head or body detail; formArm() adds
// short arm stubs as separate meshes) and a
// T-shirt sewn from a front and a back panel at the sides, the shoulders
// and under the sleeves. Plain ES module, no dependencies.
//
// Units: metres, Y up, the form facing +Z. The form's base (bottom of the
// hips) is at y = FORM_BASE.
//
// SPDX-License-Identifier: MIT OR Apache-2.0

/** Height of the form's base above the floor (m). */
export const FORM_BASE = 0.9;

// The form's cross-sections, bottom to top: [height above the base,
// half-width (x), half-depth (z)]. An ellipse at each height.
const PROFILE = [
  [0.0, 0.165, 0.115],
  [0.06, 0.17, 0.118],
  [0.14, 0.155, 0.105],
  [0.22, 0.135, 0.092],
  [0.3, 0.145, 0.098],
  [0.38, 0.16, 0.11],
  [0.44, 0.172, 0.112],
  [0.48, 0.178, 0.105],
  [0.505, 0.17, 0.092],
  [0.525, 0.15, 0.08],
  [0.54, 0.115, 0.07],
  [0.552, 0.08, 0.06],
  [0.565, 0.062, 0.054],
  [0.62, 0.058, 0.05],
];

/**
 * The dress form: a closed, outward-facing triangle surface.
 * @param {number} segments around (default 48)
 * @returns {{positions: Float32Array, indices: Uint32Array}}
 */
export function dressForm(segments = 48) {
  const pos = [];
  const idx = [];
  // Rings about every centimetre, the profile interpolated smoothly
  // (Catmull-Rom), so the shoulders are round rather than ridged.
  const rings = [];
  const P = (k) => PROFILE[Math.min(PROFILE.length - 1, Math.max(0, k))];
  const cr = (p0, p1, p2, p3, t) => 0.5 * (2 * p1 + (p2 - p0) * t + (2 * p0 - 5 * p1 + 4 * p2 - p3) * t * t + (3 * p1 - p0 - 3 * p2 + p3) * t * t * t);
  for (let k = 0; k < PROFILE.length - 1; k++) {
    const [y0] = PROFILE[k];
    const [y1] = PROFILE[k + 1];
    const sub = Math.max(1, Math.round((y1 - y0) / 0.01));
    for (let s = 0; s < sub; s++) {
      const t = s / sub;
      const v = (c) => cr(P(k - 1)[c], P(k)[c], P(k + 1)[c], P(k + 2)[c], t);
      rings.push([v(0), v(1), v(2)]);
    }
  }
  for (const [y, a, b] of rings) {
    for (let i = 0; i < segments; i++) {
      const th = (i / segments) * Math.PI * 2;
      pos.push(a * Math.sin(th), FORM_BASE + y, b * Math.cos(th));
    }
  }
  const ring = (r, i) => r * segments + (i % segments);
  for (let r = 0; r + 1 < rings.length; r++) {
    for (let i = 0; i < segments; i++) {
      const a = ring(r, i), b = ring(r, i + 1), c = ring(r + 1, i + 1), d = ring(r + 1, i);
      idx.push(a, b, c, a, c, d);
    }
  }
  // Caps.
  const bottom = pos.length / 3;
  pos.push(0, FORM_BASE + rings[0][0], 0);
  const top = pos.length / 3;
  pos.push(0, FORM_BASE + rings[rings.length - 1][0], 0);
  const last = rings.length - 1;
  for (let i = 0; i < segments; i++) {
    idx.push(bottom, ring(0, i + 1), ring(0, i));
    idx.push(top, ring(last, i), ring(last, i + 1));
  }
  return { positions: new Float32Array(pos), indices: new Uint32Array(idx) };
}

/** How far the form's arm stubs slope down from horizontal (degrees). */
export const ARM_ANGLE_DEG = 25;
const ARM_ROOT = [0.13, 0.465, 0];
const ARM_LENGTH = 0.2;
const ARM_R0 = 0.047;
const ARM_R1 = 0.04;
const ARM_DEPTH = 0.92;

/**
 * One arm stub of the dress form (`side` +1: the +X arm, -1: the -X arm):
 * a closed, outward-facing tapered capsule from inside the torso out and
 * ARM_ANGLE_DEG down, like a shop mannequin's upper arm. The same surface
 * as meshforge's `dress_form_arm` (Rust), so a shirt sewn for the built-in
 * form fits it.
 * @returns {{positions: Float32Array, indices: Uint32Array}}
 */
export function formArm(side = 1, segments = 24) {
  const seg = Math.max(6, segments);
  side = side < 0 ? -1 : 1;
  const a = (ARM_ANGLE_DEG * Math.PI) / 180;
  const d = [side * Math.cos(a), -Math.sin(a), 0];
  const u = [side * Math.sin(a), Math.cos(a), 0];
  const root = [side * ARM_ROOT[0], FORM_BASE + ARM_ROOT[1], ARM_ROOT[2]];
  const tip = [0, 1, 2].map((k) => root[k] + ARM_LENGTH * d[k]);
  const rings = [];
  const caps = 6;
  for (let i = 1; i < caps; i++) {
    const phi = -(Math.PI / 2) * (1 - i / caps);
    rings.push([[0, 1, 2].map((k) => root[k] + ARM_R0 * Math.sin(phi) * d[k]), ARM_R0 * Math.cos(phi)]);
  }
  const n = Math.round(ARM_LENGTH / 0.01);
  for (let i = 0; i <= n; i++) {
    const t = i / n;
    rings.push([[0, 1, 2].map((k) => root[k] + t * ARM_LENGTH * d[k]), ARM_R0 + (ARM_R1 - ARM_R0) * t]);
  }
  for (let i = 1; i < caps; i++) {
    const phi = (Math.PI / 2) * (i / caps);
    rings.push([[0, 1, 2].map((k) => tip[k] + ARM_R1 * Math.sin(phi) * d[k]), ARM_R1 * Math.cos(phi)]);
  }
  const pos = [...[0, 1, 2].map((k) => root[k] - ARM_R0 * d[k])];
  for (const [c, r] of rings) {
    for (let i = 0; i < seg; i++) {
      const th = (i / seg) * Math.PI * 2;
      const ct = Math.cos(th), st = Math.sin(th);
      pos.push(c[0] + r * ct * u[0], c[1] + r * ct * u[1], c[2] + r * ARM_DEPTH * st);
    }
  }
  pos.push(...[0, 1, 2].map((k) => tip[k] + ARM_R1 * d[k]));
  const ring = (r, i) => 1 + r * seg + (i % seg);
  const tris = [];
  for (let i = 0; i < seg; i++) tris.push([0, ring(0, i), ring(0, i + 1)]);
  for (let r = 0; r + 1 < rings.length; r++) {
    for (let i = 0; i < seg; i++) {
      const A = ring(r, i), B = ring(r, i + 1), C = ring(r + 1, i + 1), E = ring(r + 1, i);
      tris.push([A, C, B], [A, E, C]);
    }
  }
  const last = rings.length - 1;
  const pole = pos.length / 3 - 1;
  for (let i = 0; i < seg; i++) tris.push([pole, ring(last, i + 1), ring(last, i)]);
  // Outward facing whichever way the frame turned.
  let vol = 0;
  const P = (v) => [pos[3 * v], pos[3 * v + 1], pos[3 * v + 2]];
  for (const [i, j, k] of tris) {
    const [A, B, C] = [P(i), P(j), P(k)];
    vol += A[0] * (B[1] * C[2] - B[2] * C[1]) - A[1] * (B[0] * C[2] - B[2] * C[0]) + A[2] * (B[0] * C[1] - B[1] * C[0]);
  }
  if (vol < 0) for (const t of tris) [t[1], t[2]] = [t[2], t[1]];
  return { positions: new Float32Array(pos), indices: new Uint32Array(tris.flat()) };
}

/** Joins closed meshes into one triangle list (for garment()'s `form`). */
export function joinMeshes(meshes) {
  const n = meshes.reduce((s, m) => s + m.positions.length, 0);
  const positions = new Float32Array(n);
  const indices = new Uint32Array(meshes.reduce((s, m) => s + m.indices.length, 0));
  let p = 0, q = 0;
  for (const m of meshes) {
    positions.set(m.positions, p);
    for (let i = 0; i < m.indices.length; i++) indices[q + i] = m.indices[i] + p / 3;
    p += m.positions.length;
    q += m.indices.length;
  }
  return { positions, indices };
}

/** The form's half-width and half-depth at height y above the base (null off the form). */
function sectionAt(y) {
  for (let k = 0; k + 1 < PROFILE.length; k++) {
    const [y0, a0, b0] = PROFILE[k];
    const [y1, a1, b1] = PROFILE[k + 1];
    if (y >= y0 && y <= y1) {
      const t = (y - y0) / (y1 - y0);
      return [a0 + (a1 - a0) * t, b0 + (b1 - b0) * t];
    }
  }
  return null;
}

/** Height (above the base) of the form's shoulder surface at half-width x. */
function shoulderHeight(x) {
  for (let k = PROFILE.length - 1; k > 0; k--) {
    const [y1, a1] = PROFILE[k];
    const [y0, a0] = PROFILE[k - 1];
    if (a0 >= x && a1 < x) return y0 + ((a0 - x) / (a0 - a1)) * (y1 - y0);
  }
  return PROFILE[0][0];
}

/**
 * A T-shirt around the dress form: two panels (front, back) of quads, sewn
 * (sharing vertices) along the side seams, the shoulder line and under the
 * sleeves; open at the hem, the neck and the sleeve ends. The sleeves start
 * straight out to the sides and fall when simulated.
 *
 * @param {object} o
 * @param {number} [o.targetVerts=6000] about this many vertices
 * @param {number} [o.cell] grid spacing in metres (overrides targetVerts)
 * @returns {{positions: Float32Array, indices: Uint32Array, faceSizes: Uint32Array,
 *   pins: Uint32Array, cell: number}} quads (faceSizes all 4); pins: the
 *   shoulder line and the collar, to bind to the form.
 */
export function tshirt({ targetVerts = 6000, cell } = {}) {
  const top = 0.565; // the panel's top, above the base
  const length = 0.6; // shoulder to hem
  const Rx = 0.2; // body half-width
  const Rz = 0.15; // body half-depth
  const Ra = 0.07; // armhole / sleeve half-depth
  const halfWrap = 0.275; // panel half-width along the body
  const sleeveLen = 0.16;
  const sleeveH = 0.16;
  const neckW = 0.1;
  const neckFront = 0.07;
  const neckBack = 0.025;
  const flat = 0.06; // the panels meet at the shoulder line over this height
  const clear = 0.006; // the shirt starts at least this far off the form
  // About 0.76 m² of panel per side pair; vertices ~ area / cell².
  const h = cell ?? Math.sqrt((2 * (2 * halfWrap * length + 2 * sleeveLen * sleeveH)) / targetVerts);
  const cb = Math.max(2, Math.round(halfWrap / h));
  const cs = Math.max(1, Math.round(sleeveLen / h));
  const r = Math.max(4, Math.round(length / h));
  const rs = Math.max(2, Math.round(sleeveH / h));
  const dy = length / r;
  const W = cb + cs;

  const inT = (i, j) => (Math.abs(i) <= cb && j >= 0 && j <= r) || (Math.abs(i) <= W && j >= r - rs && j <= r);
  const seam = (i, j) => j === r || (Math.abs(i) === cb && j <= r - rs) || (Math.abs(i) > cb && j === r - rs);
  // 3D x of a panel column (for the neck cut and the shoulder slope).
  const xOf = (i) => (Math.abs(i) <= cb ? Rx * Math.sin((i / cb) * (Math.PI / 2)) : Math.sign(i) * (Rx + (Math.abs(i) - cb) * (sleeveLen / cs)));
  // The shoulder line follows the form's shoulders 9 mm above them, so
  // the pins sit on the surface.
  const drop = (x) => {
    const xc = Math.min(Math.max(Math.abs(x), 0.07), 0.175);
    return top - (shoulderHeight(xc) + 0.009);
  };
  const place = (i, j, s) => {
    const fromTop = (r - j) * dy;
    const g = Math.sqrt(Math.min(1, fromTop / flat));
    const q = (j - (r - rs)) / rs; // 0 under the arm .. 1 at the shoulder line
    const arm = q >= 0 && q <= 1 ? Math.sin(Math.PI * q) : 0;
    let x, z;
    if (Math.abs(i) <= cb) {
      const th = (i / cb) * (Math.PI / 2);
      z = Rz * g * Math.cos(th) + Ra * arm * Math.sin(th) ** 2;
      // Where the panels meet (g -> 0) the columns spread evenly across
      // the shoulders instead of bunching at the sides.
      x = Rx * (g * Math.sin(th) + (1 - g) * (i / cb));
    } else {
      x = xOf(i);
      z = Ra * arm;
    }
    const y = FORM_BASE + top - length + j * dy - drop(x) * (j / r) ** 2;
    return [x, y, s * z];
  };
  const neckCut = (i, j, s) => {
    // Cell (i, j)'s centre inside the neck ellipse of this side.
    const x = (xOf(i) + xOf(i + 1)) / 2;
    const d = (r - j - 0.5) * dy;
    const depth = s > 0 ? neckFront : neckBack;
    return (x / neckW) ** 2 + (d / depth) ** 2 < 1;
  };
  // The T is convex along rows and columns: a cell is in it when its corners are.
  const cellIn = (i, j) => inT(i, j) && inT(i + 1, j) && inT(i, j + 1) && inT(i + 1, j + 1);

  const pos = [];
  const quads = [];
  const ids = new Map(); // "s,i,j" -> vertex id
  const id = (i, j, s) => {
    const key = seam(i, j) ? `0,${i},${j}` : `${s},${i},${j}`;
    let v = ids.get(key);
    if (v === undefined) {
      v = pos.length / 3;
      ids.set(key, v);
      const p = place(i, seam(i, j) ? j : rowOf(i, j, s), s);
      // Keep every vertex at least `clear` outside the form's section at
      // its height (the shoulder slope and the neckline can dip inside).
      const sec = sectionAt(p[1] - FORM_BASE);
      if (sec) {
        const e = Math.hypot(p[0] / (sec[0] + clear), p[2] / (sec[1] + clear));
        if (e < 1 && e > 0) {
          p[0] /= e;
          p[2] /= e;
        }
      }
      pos.push(...p);
    }
    return v;
  };
  // The neckline: the topmost vertex of each column below the neck moves
  // (by at most half a row) onto the neck ellipse, so the cut is smooth.
  const neckRow = new Map(); // "s,i" -> [top row, row it is drawn at]
  for (const s of [1, -1]) {
    const depth = s > 0 ? neckFront : neckBack;
    for (let i = -W; i <= W; i++) {
      let topRow = -1;
      for (let j = r; j >= 0 && topRow < 0; j--) {
        const used = [[i - 1, j - 1], [i, j - 1], [i - 1, j], [i, j]].some(([ci, cj]) => cj >= 0 && cj < r && cellIn(ci, cj) && !neckCut(ci, cj, s));
        if (used) topRow = j;
      }
      if (topRow < 0 || topRow === r || Math.abs(xOf(i)) >= neckW) continue;
      const d = depth * Math.sqrt(Math.max(0, 1 - (xOf(i) / neckW) ** 2));
      const want = r - d / dy;
      neckRow.set(`${s},${i}`, [topRow, Math.min(topRow + 0.5, Math.max(topRow - 0.5, want))]);
    }
  }
  const rowOf = (i, j, s) => {
    const n = neckRow.get(`${s},${i}`);
    return n && n[0] === j ? n[1] : j;
  };
  for (const s of [1, -1]) {
    for (let j = 0; j < r; j++) {
      for (let i = -W; i < W; i++) {
        if (!cellIn(i, j) || neckCut(i, j, s)) continue;
        const a = id(i, j, s), b = id(i + 1, j, s), c = id(i + 1, j + 1, s), d = id(i, j + 1, s);
        // Front faces +z, back faces -z (outward).
        quads.push(...(s > 0 ? [a, b, c, d] : [a, d, c, b]));
      }
    }
  }
  // Pins: the shoulder line and the collar (vertices within 1.3 cm of the
  // top on the body, off the sleeves).
  const pins = [];
  for (const [key, v] of ids) {
    const [, i, j] = key.split(',').map(Number);
    if (Math.abs(i) < cb - 1 && (r - j) * dy <= 0.013 && Math.abs(xOf(i)) <= 0.16) pins.push(v);
  }
  pins.sort((a, b) => a - b);
  return {
    positions: new Float32Array(pos),
    indices: new Uint32Array(quads),
    faceSizes: new Uint32Array(quads.length / 4).fill(4),
    pins: new Uint32Array(pins),
    cell: h,
  };
}

/**
 * The form's motion at time t (s): a turn about Y of up to 30 degrees, a
 * slight sideways tilt and sway, as a column-major 4x4 (THREE.Matrix4
 * elements) about the form's base. Identity at t = 0.
 */
export function formMatrix(t, { turnDeg = 30, period = 4, swayM = 0.03 } = {}) {
  const yaw = ((turnDeg * Math.PI) / 180) * Math.sin((2 * Math.PI * t) / period);
  const roll = ((3 * Math.PI) / 180) * Math.sin((2 * Math.PI * t) / (period / 2));
  const tx = swayM * Math.sin((2 * Math.PI * t) / (period * 0.625));
  const [cy, sy, cr, sr] = [Math.cos(yaw), Math.sin(yaw), Math.cos(roll), Math.sin(roll)];
  // R = Ry(yaw) * Rz(roll)
  const R = [
    [cy * cr, -cy * sr, sy],
    [sr, cr, 0],
    [-sy * cr, sy * sr, cy],
  ];
  const p = [0, FORM_BASE, 0];
  // M = T(tx,0,0) * T(p) * R * T(-p)
  const t3 = [0, 1, 2].map((k) => p[k] - (R[k][0] * p[0] + R[k][1] * p[1] + R[k][2] * p[2]) + (k === 0 ? tx : 0));
  return [R[0][0], R[1][0], R[2][0], 0, R[0][1], R[1][1], R[2][1], 0, R[0][2], R[1][2], R[2][2], 0, t3[0], t3[1], t3[2], 1];
}
