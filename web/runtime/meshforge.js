// meshforge browser runtime, full build: modelling sessions, booleans, UV, bevel, modifiers, decimate, skin weights, cloth.
//
//   import meshforge from "meshforge";
//   await meshforge.init();
//
// Docs: docs/partii-runtime.md. Types: meshforge.d.ts.
// SPDX-License-Identifier: MIT OR Apache-2.0
import * as glue from './meshforge_glue.js';
import { createApi, toThree, texturesReady, MeshforgeError } from './meshforge-core.js';

const api = createApi(glue, {
  variant: 'full',
  wasmUrl: new URL('./meshforge_bg.wasm', import.meta.url),
  moduleUrl: import.meta.url,
});

export default api;
export const { init, session, cloth, registerClothBackend, clothBackends, clothPresets, garment, autoWeights, transferWeights, decimate, schema, worker, createWorker, version } = api;
export { toThree, texturesReady, MeshforgeError };
