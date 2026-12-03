// Test fixtures for the runtime tests, served as the docs' game assets: a
// prop "character" (a tall cylinder, the tail of a toy creature; a prop, not
// a body), a hand-built rig glb (3 joints up the Y axis, a glTF skin and no
// mesh), and a "scarf" (a slightly larger ring around it).

/** A glb whose only content is a 3-joint chain along +Y with a skin. */
export function makeRigGlb(ys = [-1, 0, 1]) {
  const ibm = new Float32Array(16 * ys.length);
  ys.forEach((y, i) => {
    // Inverse bind = translation(0, -y, 0), column-major.
    ibm.set([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, -y, 0, 1], i * 16);
  });
  const nodes = ys.map((y, i) => {
    const n = { name: `joint${i}`, translation: [0, i === 0 ? y : y - ys[i - 1], 0] };
    if (i + 1 < ys.length) n.children = [i + 1];
    return n;
  });
  const json = {
    asset: { version: '2.0', generator: 'meshforge-test' },
    scene: 0,
    scenes: [{ nodes: [0] }],
    nodes,
    skins: [{ joints: ys.map((_, i) => i), inverseBindMatrices: 0, skeleton: 0 }],
    accessors: [{ bufferView: 0, componentType: 5126, count: ys.length, type: 'MAT4' }],
    bufferViews: [{ buffer: 0, byteOffset: 0, byteLength: ibm.byteLength }],
    buffers: [{ byteLength: ibm.byteLength }],
  };
  return glb(json, new Uint8Array(ibm.buffer));
}

function glb(json, bin) {
  const enc = new TextEncoder();
  let j = enc.encode(JSON.stringify(json));
  const jpad = (4 - (j.length % 4)) % 4;
  const bpad = (4 - (bin.length % 4)) % 4;
  const total = 12 + 8 + j.length + jpad + 8 + bin.length + bpad;
  const out = new Uint8Array(total);
  const dv = new DataView(out.buffer);
  dv.setUint32(0, 0x46546c67, true);
  dv.setUint32(4, 2, true);
  dv.setUint32(8, total, true);
  dv.setUint32(12, j.length + jpad, true);
  dv.setUint32(16, 0x4e4f534a, true);
  out.set(j, 20);
  out.fill(0x20, 20 + j.length, 20 + j.length + jpad);
  let o = 20 + j.length + jpad;
  dv.setUint32(o, bin.length + bpad, true);
  dv.setUint32(o + 4, 0x004e4942, true);
  out.set(bin, o + 8);
  return out;
}

/** {characterGlb, rigGlb, scarfGlb} built with a meshforge API object. */
export function makeFixtures(meshforge) {
  const s = meshforge.session();
  const ok = (r) => {
    if (!r.ok) throw new Error(JSON.stringify(r.error));
    return r;
  };
  ok(s.apply({ op: 'create_primitive', kind: 'cylinder', name: 'tail', radius: 0.2, height: 2, segments: 16 }));
  ok(s.apply({ op: 'create_primitive', kind: 'cylinder', name: 'band', radius: 0.25, height: 0.4, segments: 16, capped: false }));
  const characterGlb = s.exportGlb('tail');
  const scarfGlb = s.exportGlb('band');
  s.free();
  return { characterGlb, rigGlb: makeRigGlb(), scarfGlb };
}

/**
 * A font load_font must refuse as CFF: the TrueType font's `glyf` table
 * renamed `CFF ` (table records re-sorted by tag, as the sfnt format
 * requires), so it has CFF outlines and no TrueType ones.
 */
export function makeCffFont(ttf) {
  const out = new Uint8Array(ttf);
  const dv = new DataView(out.buffer);
  const n = dv.getUint16(4);
  const recs = [];
  for (let i = 0; i < n; i++) recs.push(out.slice(12 + 16 * i, 28 + 16 * i));
  const tag = (r) => String.fromCharCode(...r.subarray(0, 4));
  const glyf = recs.find((r) => tag(r) === 'glyf');
  if (!glyf) throw new Error('makeCffFont: the font has no glyf table');
  glyf.set([0x43, 0x46, 0x46, 0x20]); // "CFF "
  recs.sort((a, b) => (tag(a) < tag(b) ? -1 : tag(a) > tag(b) ? 1 : 0));
  recs.forEach((r, i) => out.set(r, 12 + 16 * i));
  return out;
}
