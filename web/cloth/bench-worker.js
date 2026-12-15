// Runs runBench (bench.js) in a module Worker: the threads build's rayon
// pool blocks the calling thread while it waits for its workers, which a
// page's main thread may not do (Atomics.wait). All builds are timed here,
// so the rows compare like with like.
//
// SPDX-License-Identifier: MIT OR Apache-2.0
import { runBench } from './bench.js';

self.onmessage = async ({ data }) => {
  try {
    const r = await runBench({ ...data, log: (s) => self.postMessage({ log: s }) });
    self.postMessage({ result: r });
  } catch (e) {
    self.postMessage({ result: { error: String(e?.stack ?? e) } });
  }
};
