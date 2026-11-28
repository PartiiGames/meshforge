// meshforge module worker: runs the runtime API off the main thread.
// Started by `meshforge.worker()`; speaks {id, method, args} -> {id, result|error}.
// Result typed arrays are transferred, not copied.
//
// SPDX-License-Identifier: MIT OR Apache-2.0
import { _transferables as transferables } from './meshforge-core.js';

let api = null;
const sessions = new Map();
let nextSid = 1;

const methods = {
  async init(moduleUrl, wasmUrl) {
    api = (await import(moduleUrl)).default;
    return api.init(wasmUrl);
  },
  session(opts) {
    const sid = nextSid++;
    sessions.set(sid, api.session(opts));
    return sid;
  },
  s(sid, name, ...args) {
    const s = sessions.get(sid);
    if (!s) throw { error: { code: 'freed', message: 'this session was freed', hint: 'create a new one with mf.session(); a freed session cannot be used again' } };
    const r = s[name](...args);
    if (name === 'free') sessions.delete(sid);
    return r;
  },
  autoWeights: (...a) => api.autoWeights(...a),
  transferWeights: (...a) => api.transferWeights(...a),
  decimate: (...a) => api.decimate(...a),
  schema: () => api.schema(),
};

self.onmessage = async (e) => {
  const { id, method, args } = e.data;
  try {
    const f = methods[method];
    if (!f) throw new Error(`unknown method ${method}`);
    const result = await f(...args);
    self.postMessage({ id, result }, transferables(result));
  } catch (err) {
    // MeshforgeError (and the freed-session object above) carry the reply-shaped error.
    const error = err?.error ?? { code: err?.code ?? 'error', message: String(err?.message ?? err) };
    self.postMessage({ id, error });
  }
};
