// The look of a simulated garment in three.js: what meshforge's cloth look
// (crates/meshforge/src/ops/cloth/look.rs: thickness with rims, smooth
// shading) does on the CPU after a simulation, done here every frame for
// a live preview, from meshforge.garment()'s render data:
//
// * two shells (outside and inside) offset from the simulated surface
//   along its normals, so no raw inside faces show at the sleeve ends and
//   the hem;
// * rounded rims along every finished edge (the neckline, the hem, the
//   cuffs), so the edges read as folded hems, thicker than the body;
// * a rib band at the neckline and a double row of cover stitches at the
//   hems, drawn as bump in the fragment shader from the distance to the
//   edge (no textures, smooth at any mesh resolution);
// * panels unwelded, so pattern coordinates break at the seams like cut
//   fabric does, and a seam line where panels meet.
//
// Per frame: `update(positions, normals)` with the cloth's views (welded
// vertices); everything else is fixed at build time.
//
// SPDX-License-Identifier: MIT OR Apache-2.0

/** Look settings (metres). */
export const LOOK = {
  /** Half the fabric thickness (each shell's offset from the simulated surface). */
  half: 0.0007,
  /** Extra thickness of a hem or the neck band (a folded double layer), inside. */
  fold: 0.0013,
  /** How far a hem or the band stands out from the body on the outside. */
  raise: 0.0005,
  /** Width of the band and the hems (as the garment's `band`). */
  band: 0.018,
};

/**
 * Builds the garment's render mesh.
 * @param {typeof import('three')} THREE
 * @param {{indices: Uint32Array, render: {source: Uint32Array, uv: Float32Array, edgeDistance: Float32Array, edgeKind: Uint8Array, edgeAlong: Float32Array, indices: Uint32Array}}} garment
 * @param {{color?: number, band?: number}} [o]
 * @returns {{mesh: THREE.Mesh, update(positions: Float32Array, normals: Float32Array): void}}
 */
export function garmentLook(THREE, garment, o = {}) {
  const band = o.band ?? garment.report?.band ?? LOOK.band;
  const r = garment.render;
  const R = r.source.length;
  const tris = garment.indices;
  const rtris = r.indices;
  // Finished edges: welded edges with one triangle (seams are welded).
  const count = new Map();
  const key = (a, b) => (a < b ? a * 4294967296 + b : b * 4294967296 + a);
  for (let t = 0; t < tris.length; t += 3) {
    for (let k = 0; k < 3; k++) {
      const kk = key(tris[t + k], tris[t + ((k + 1) % 3)]);
      count.set(kk, (count.get(kk) ?? 0) + 1);
    }
  }
  const rimOf = new Map(); // render vertex -> rim slot
  const rimVerts = [];
  const rimEdges = []; // [render a, render b] in triangle order (outside CCW)
  for (let t = 0; t < tris.length; t += 3) {
    for (let k = 0; k < 3; k++) {
      if (count.get(key(tris[t + k], tris[t + ((k + 1) % 3)])) !== 1) continue;
      const ra = rtris[t + k], rb = rtris[t + ((k + 1) % 3)];
      for (const v of [ra, rb]) if (!rimOf.has(v)) { rimOf.set(v, rimVerts.length); rimVerts.push(v); }
      rimEdges.push(ra, rb);
    }
  }
  const B = rimVerts.length;
  const N = 2 * R + 3 * B;
  const pos = new Float32Array(N * 3);
  const nrm = new Float32Array(N * 3);
  const edge = new Float32Array(N);
  const kind = new Float32Array(N);
  const along = new Float32Array(N);
  const side = new Float32Array(N); // 0 outside, 1 inside, 2 rim
  const tOut = new Float32Array(R);
  const tIn = new Float32Array(R);
  const smooth = (e0, e1, x) => {
    const t = Math.min(1, Math.max(0, (x - e0) / (e1 - e0)));
    return t * t * (3 - 2 * t);
  };
  for (let i = 0; i < R; i++) {
    const e = r.edgeDistance[i];
    const k = r.edgeKind[i];
    // Inside the band or a hem: a double layer (folded under; the neck
    // band sewn on), a little proud of the body outside.
    const f = k ? 1 - smooth(band - 0.003, band + 0.002, e) : 0;
    tOut[i] = LOOK.half + LOOK.raise * f;
    tIn[i] = LOOK.half + LOOK.fold * f;
    for (const base of [0, R]) {
      edge[base + i] = e;
      kind[base + i] = k;
      along[base + i] = r.edgeAlong[i];
    }
    side[R + i] = 1;
  }
  for (let j = 0; j < B; j++) {
    const v = rimVerts[j];
    for (let row = 0; row < 3; row++) {
      const s = 2 * R + 3 * j + row;
      edge[s] = 0;
      kind[s] = r.edgeKind[v];
      along[s] = r.edgeAlong[v];
      side[s] = 2;
    }
  }
  const idx = [];
  for (let t = 0; t < rtris.length; t += 3) idx.push(rtris[t], rtris[t + 1], rtris[t + 2]);
  for (let t = 0; t < rtris.length; t += 3) idx.push(R + rtris[t], R + rtris[t + 2], R + rtris[t + 1]);
  for (let e = 0; e < rimEdges.length; e += 2) {
    const a = 2 * R + 3 * rimOf.get(rimEdges[e]);
    const b = 2 * R + 3 * rimOf.get(rimEdges[e + 1]);
    for (let row = 0; row < 2; row++) idx.push(a + row, a + row + 1, b + row + 1, a + row, b + row + 1, b + row);
  }

  const g = new THREE.BufferGeometry();
  g.setAttribute('position', new THREE.BufferAttribute(pos, 3).setUsage(THREE.DynamicDrawUsage));
  g.setAttribute('normal', new THREE.BufferAttribute(nrm, 3).setUsage(THREE.DynamicDrawUsage));
  g.setAttribute('aEdge', new THREE.BufferAttribute(edge, 1));
  g.setAttribute('aKind', new THREE.BufferAttribute(kind, 1));
  g.setAttribute('aAlong', new THREE.BufferAttribute(along, 1));
  g.setAttribute('aSide', new THREE.BufferAttribute(side, 1));
  g.setIndex(idx);

  const mat = new THREE.MeshPhysicalMaterial({
    color: o.color ?? 0x2f5a9e,
    roughness: 0.9,
    sheen: 0.6,
    sheenRoughness: 0.8,
    sheenColor: new THREE.Color(o.color ?? 0x2f5a9e).lerp(new THREE.Color(0xffffff), 0.2),
  });
  mat.onBeforeCompile = (sh) => {
    sh.uniforms.uBand = { value: band };
    sh.vertexShader = sh.vertexShader
      .replace('#include <common>', '#include <common>\nattribute float aEdge;\nattribute float aKind;\nattribute float aAlong;\nattribute float aSide;\nvarying float vEdge;\nvarying float vKind;\nvarying float vAlong;\nvarying float vSide;')
      .replace('#include <begin_vertex>', '#include <begin_vertex>\nvEdge = aEdge; vKind = aKind; vAlong = aAlong; vSide = aSide;');
    sh.fragmentShader = sh.fragmentShader
      .replace(
        '#include <common>',
        `#include <common>
uniform float uBand;
varying float vEdge;
varying float vKind;
varying float vAlong;
varying float vSide;
// A groove of width w (m) at distance c from the edge: 0..1.
float groove(float e, float c, float w) { float d = (e - c) / w; return exp(-d * d); }
// The fabric's relief (m) at this fragment: neck rib, the band seam,
// cover stitches at the hems. Faded where it would alias.
float relief() {
  if (vSide > 0.5 || vKind < 0.5) return 0.0;
  float e = vEdge;
  float h = 0.0;
  float inBand = 1.0 - smoothstep(uBand - 0.0015, uBand + 0.0005, e);
  if (vKind < 1.5) {
    // Rib: ridges across the band, every 3 mm.
    float fw = fwidth(vAlong);
    float rib = 0.5 + 0.5 * cos(6.2831853 * vAlong / 0.003);
    h += 0.00035 * rib * inBand * (1.0 - smoothstep(0.0008, 0.0016, fw));
  } else {
    // Two rows of cover stitches near the top of the hem.
    float fw = fwidth(vAlong);
    float st = 0.5 + 0.5 * cos(6.2831853 * vAlong / 0.0035);
    float aa = 1.0 - smoothstep(0.001, 0.002, fw);
    // The rows are grooves across the edge distance: fade them where they
    // are finer than a pixel (they sparkle there), as the stitches fade
    // along the edge.
    float fe = fwidth(e);
    float rows = (groove(e, uBand - 0.004, 0.0007) + groove(e, uBand - 0.0105, 0.0007))
      * (1.0 - smoothstep(0.0006, 0.0014, fe));
    h -= 0.0003 * rows * mix(1.0, st, aa);
  }
  // Where the band or the hem meets the body.
  h -= 0.0004 * groove(e, uBand + 0.0002, 0.0012);
  return h;
}
vec3 bumpNormal(vec3 pos, vec3 n, float h, float faceDir) {
  vec3 sx = dFdx(pos);
  vec3 sy = dFdy(pos);
  vec3 r1 = cross(sy, n);
  vec3 r2 = cross(n, sx);
  float det = dot(sx, r1) * faceDir;
  vec3 grad = sign(det) * (dFdx(h) * r1 + dFdy(h) * r2);
  return normalize(abs(det) * n - grad);
}`,
      )
      .replace(
        '#include <normal_fragment_maps>',
        `#include <normal_fragment_maps>
{
  float h = relief();
  normal = bumpNormal(-vViewPosition, normal, h, faceDirection);
  // Grooves are a little darker (cavity).
  diffuseColor.rgb *= 1.0 + 400.0 * min(h, 0.0);
}`,
      );
  };
  const mesh = new THREE.Mesh(g, mat);

  const rimDir = new Float32Array(B * 3);
  function update(P, Nm) {
    for (let i = 0; i < R; i++) {
      const s = r.source[i] * 3;
      const o1 = i * 3, o2 = (R + i) * 3;
      const nx = Nm[s], ny = Nm[s + 1], nz = Nm[s + 2];
      const a = tOut[i], b = tIn[i];
      pos[o1] = P[s] + nx * a; pos[o1 + 1] = P[s + 1] + ny * a; pos[o1 + 2] = P[s + 2] + nz * a;
      pos[o2] = P[s] - nx * b; pos[o2 + 1] = P[s + 1] - ny * b; pos[o2 + 2] = P[s + 2] - nz * b;
      nrm[o1] = nx; nrm[o1 + 1] = ny; nrm[o1 + 2] = nz;
      nrm[o2] = -nx; nrm[o2 + 1] = -ny; nrm[o2 + 2] = -nz;
    }
    // Rim directions: outwards in the surface, from the edges either side.
    rimDir.fill(0);
    for (let e = 0; e < rimEdges.length; e += 2) {
      const ra = rimEdges[e], rb = rimEdges[e + 1];
      const sa = r.source[ra] * 3, sb = r.source[rb] * 3;
      const tx = P[sb] - P[sa], ty = P[sb + 1] - P[sa + 1], tz = P[sb + 2] - P[sa + 2];
      const nx = Nm[sa] + Nm[sb], ny = Nm[sa + 1] + Nm[sb + 1], nz = Nm[sa + 2] + Nm[sb + 2];
      const ox = ty * nz - tz * ny, oy = tz * nx - tx * nz, oz = tx * ny - ty * nx;
      for (const v of [rimOf.get(ra), rimOf.get(rb)]) {
        rimDir[v * 3] += ox; rimDir[v * 3 + 1] += oy; rimDir[v * 3 + 2] += oz;
      }
    }
    for (let j = 0; j < B; j++) {
      let dx = rimDir[j * 3], dy = rimDir[j * 3 + 1], dz = rimDir[j * 3 + 2];
      const l = Math.hypot(dx, dy, dz) || 1;
      dx /= l; dy /= l; dz /= l;
      const v = rimVerts[j];
      const s = r.source[v] * 3;
      const nx = Nm[s], ny = Nm[s + 1], nz = Nm[s + 2];
      const a = tOut[v], b = tIn[v];
      // Round: outside shell, the middle pushed out by the half
      // thickness, inside shell; normals turning with it.
      const mid = (a - b) / 2, rad = (a + b) / 2;
      const rows = [
        [nx * a, ny * a, nz * a, nx, ny, nz],
        [nx * mid + dx * rad, ny * mid + dy * rad, nz * mid + dz * rad, dx, dy, dz],
        [-nx * b, -ny * b, -nz * b, -nx, -ny, -nz],
      ];
      for (let row = 0; row < 3; row++) {
        const o = (2 * R + 3 * j + row) * 3;
        const q = rows[row];
        pos[o] = P[s] + q[0]; pos[o + 1] = P[s + 1] + q[1]; pos[o + 2] = P[s + 2] + q[2];
        nrm[o] = q[3]; nrm[o + 1] = q[4]; nrm[o + 2] = q[5];
      }
    }
    g.attributes.position.needsUpdate = true;
    g.attributes.normal.needsUpdate = true;
    g.computeBoundingSphere();
  }
  return { mesh, update, renderVertices: N, rimVertices: B };
}
