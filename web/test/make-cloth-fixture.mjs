// Writes crates/meshforge-wasm/tests/fixtures/cloth-shirt.bin: a small demo
// shirt (about 600 vertices) on a coarse dress form, and the form's pose for
// each frame. Both the native Rust test (crates/meshforge-wasm/src/cloth.rs,
// `pinned_shirt_hash`) and the wasm test (web/test/cloth.test.mjs) run it
// through ClothEngine and check the same pinned hash of the positions, so
// the two targets and the JS wrapper are held to the same bits. The file is
// the input: it does not change when web/cloth/garment.js does. Rewrite it
// (and re-pin the hash in both tests) only on purpose.
//
//   node web/test/make-cloth-fixture.mjs
//
// Layout, little-endian: "MFCS", u32 version (1), u32 counts: vertices,
// indices, faces, pins, form vertices, form triangles, frames; then f32
// positions (3 per vertex), u32 indices, u32 face sizes, u32 pins, f32 form
// positions, u32 form triangles (3 each), f32 matrices (16 per frame,
// column-major, the form's pose at the end of frame 1, 2, ...).
// SPDX-License-Identifier: MIT OR Apache-2.0
import { writeFileSync } from 'node:fs';
import { tshirt, dressForm, formMatrix } from '../cloth/garment.js';

const FRAMES = 30;
const shirt = tshirt({ targetVerts: 600 });
const form = dressForm(12);
const mats = new Float32Array(FRAMES * 16);
for (let f = 1; f <= FRAMES; f++) mats.set(Float32Array.from(formMatrix(f / 30)), (f - 1) * 16);
const parts = [
  Float32Array.from(shirt.positions),
  Uint32Array.from(shirt.indices),
  Uint32Array.from(shirt.faceSizes),
  Uint32Array.from(shirt.pins),
  Float32Array.from(form.positions),
  Uint32Array.from(form.indices),
  mats,
];
const head = new Uint32Array([0x5343464d, 1, shirt.positions.length / 3, shirt.indices.length, shirt.faceSizes.length, shirt.pins.length, form.positions.length / 3, form.indices.length / 3, FRAMES]);
const bytes = Buffer.concat([head, ...parts].map((a) => Buffer.from(a.buffer, a.byteOffset, a.byteLength)));
const out = new URL('../../crates/meshforge-wasm/tests/fixtures/cloth-shirt.bin', import.meta.url);
writeFileSync(out, bytes);
console.log(`wrote ${out.pathname}: ${bytes.length} bytes (${head[2]} vertices, ${head[4]} faces, ${head[5]} pins, form ${head[6]} vertices, ${FRAMES} frames)`);
