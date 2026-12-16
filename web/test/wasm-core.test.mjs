// Optional lean package. Run scripts/build-wasm.sh core before this test.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';

const wasm = new URL('../pkg-core/meshforge_core_bg.wasm', import.meta.url);

test('core package edits, previews and exports without optional solvers', { skip: !existsSync(wasm) }, async () => {
  const { initSync, Session, build_info } = await import('../pkg-core/meshforge_core.js');
  initSync({ module: readFileSync(wasm) });
  assert.match(build_info(), /\bcommand\b/);
  assert.doesNotMatch(build_info(), /\b(weights|uv|boolean|ttf|cloth)\b/);
  const s = new Session();
  try {
    const apply = (cmd) => JSON.parse(s.apply_json(JSON.stringify(cmd)));
    const batch = apply([
      { op: 'create_primitive', kind: 'cube', name: 'box' },
      { op: 'bevel', object: 'box', select: { sharper_than_deg: 30 }, width: 0.04 },
      { op: 'export_glb' },
    ]);
    assert.equal(batch.ok, true);
    assert.ok(batch.results[2].glb_bytes > 100);
    const buffers = s.mesh_buffers('box', true);
    assert.ok(buffers.triangle_count() > 12);
    buffers.free();
    assert.equal(apply({ op: 'uv_unwrap', object: 'box' }).error.code, 'unsupported_op');
    assert.equal(apply({ op: 'undo' }).ok, true);
    assert.deepEqual(s.object_names(), []);
  } finally {
    s.free();
  }
});
