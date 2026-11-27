// Unit tests for the page's pure logic. Run: node --test web/test/*.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { BASE_COLOR, SELECTED_COLOR, EXAMPLES, abbreviate, affectedObjects, faceColors, label, parseInput } from '../core.js';

const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-6, `${a} != ${b}`);

test('faceColors paints the triangles of selected faces and reuses the buffer', () => {
  const triFaces = new Uint32Array([0, 0, 1, 1, 7]);
  const c = faceColors(triFaces, [1, 7]);
  assert.equal(c.length, 45);
  near(c[0], BASE_COLOR[0]);
  near(c[9 * 2], SELECTED_COLOR[0]);
  near(c[9 * 3 + 8], SELECTED_COLOR[2]);
  near(c[9 * 4 + 1], SELECTED_COLOR[1]);
  const again = faceColors(triFaces, [], c);
  assert.equal(again, c);
  near(again[9 * 2], BASE_COLOR[0]);
  assert.equal(faceColors(triFaces, [0], new Float32Array(3)).length, 45);
});

test('affectedObjects for single and batch replies', () => {
  assert.deepEqual(
    affectedObjects({ ok: true, result: { op: 'select', object: 'a', selection: { ids: [] } } }),
    { redraw: [], recolor: ['a'], remove: [] },
  );
  assert.deepEqual(
    affectedObjects({
      ok: true,
      results: [
        { op: 'create_primitive', object: 'b', created_objects: ['b'], changed_objects: ['b'] },
        { op: 'delete_object', object: 'a', deleted_objects: ['a'], changed_objects: ['a'] },
      ],
    }),
    { redraw: ['b'], recolor: [], remove: ['a'] },
  );
  assert.deepEqual(affectedObjects({ ok: false, error: { code: 'parse' } }), { redraw: [], recolor: [], remove: [] });
});

test('parseInput, label, abbreviate', () => {
  assert.equal(parseInput('  ').ok, false);
  assert.match(parseInput('{bad').error, /not JSON/);
  assert.deepEqual(parseInput('{"op":"undo"}').value, { op: 'undo' });
  assert.equal(label({ op: 'select', object: 'a', select: { faces_facing: [0, 1, 0] } }), 'select a faces_facing');
  assert.equal(label([{}, {}]), 'batch of 2');
  assert.match(abbreviate({ glb_base64: 'x'.repeat(500) }), /\(500 chars\)/);
  for (const [name, cmd] of EXAMPLES) assert.ok(name && (cmd.op || Array.isArray(cmd)));
});
