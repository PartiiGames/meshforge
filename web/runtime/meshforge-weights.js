// meshforge browser runtime, weights-only build: auto weights and weight transfer for characters (no modelling sessions).
//
//   import meshforge from "meshforge-weights";
//   await meshforge.init();
//   const r = meshforge.autoWeights(bodyGlb, skeletonGlb);
//
// Docs: docs/partii-runtime.md. Types: meshforge.d.ts.
// SPDX-License-Identifier: MIT OR Apache-2.0
import * as glue from './meshforge-weights_glue.js';
import { createApi, toThree, MeshforgeError } from './meshforge-core.js';

const api = createApi(glue, {
  variant: 'weights',
  wasmUrl: new URL('./meshforge-weights_bg.wasm', import.meta.url),
  moduleUrl: import.meta.url,
});

export default api;
export const { init, session, autoWeights, transferWeights, decimate, schema, worker, createWorker } = api;
export { toThree, MeshforgeError };
