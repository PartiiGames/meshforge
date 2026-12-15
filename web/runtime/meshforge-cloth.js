// meshforge browser runtime, cloth-only build: a garment on moving colliders,
// stepped frame by frame for a three.js preview (no modelling sessions).
//
//   import meshforge from "meshforge-cloth";
//   await meshforge.init();
//   const cloth = await meshforge.cloth({ mesh, colliders, pins, preset: "cotton" });
//
// Docs: docs/partii-runtime.md. Types: meshforge.d.ts.
// SPDX-License-Identifier: MIT OR Apache-2.0
import * as glue from './meshforge-cloth_glue.js';
import { createApi, MeshforgeError } from './meshforge-core.js';

const api = createApi(glue, {
  variant: 'cloth',
  wasmUrl: new URL('./meshforge-cloth_bg.wasm', import.meta.url),
  moduleUrl: import.meta.url,
});

export default api;
export const { init, cloth, registerClothBackend, clothBackends, clothPresets, garment, version } = api;
export { MeshforgeError };
