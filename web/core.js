// Pure logic of the preview page (no DOM, no three.js), so node can test it.

export const BASE_COLOR = [0.70, 0.72, 0.76];
export const SELECTED_COLOR = [1.0, 0.52, 0.12];

/**
 * Per-render-vertex RGB colours for flat buffers (3 render vertices per
 * triangle): selected faces get SELECTED_COLOR. Reuses `out` when its length
 * fits, so a selection change does not allocate.
 */
export function faceColors(triFaces, selectedFaces, out) {
  const n = triFaces.length * 9;
  const colors = out && out.length === n ? out : new Float32Array(n);
  let maxId = 0;
  for (const f of selectedFaces) if (f > maxId) maxId = f;
  const mask = new Uint8Array(selectedFaces.length ? maxId + 1 : 0);
  for (const f of selectedFaces) mask[f] = 1;
  for (let t = 0; t < triFaces.length; t++) {
    const c = mask[triFaces[t]] === 1 ? SELECTED_COLOR : BASE_COLOR;
    const o = t * 9;
    for (let k = 0; k < 9; k += 3) {
      colors[o + k] = c[0];
      colors[o + k + 1] = c[1];
      colors[o + k + 2] = c[2];
    }
  }
  return colors;
}

/** Parses the command box: one JSON command or an array. */
export function parseInput(text) {
  const t = text.trim();
  if (!t) return { ok: false, error: 'empty command' };
  try {
    return { ok: true, value: JSON.parse(t) };
  } catch (e) {
    return { ok: false, error: `not JSON: ${e.message}` };
  }
}

/**
 * Which objects a reply touches: `redraw` (geometry changed or created),
 * `recolor` (selection may have changed), `remove` (gone). Works for a
 * single reply and for a batch reply.
 */
export function affectedObjects(reply) {
  const results = reply.results ?? (reply.result ? [reply.result] : []);
  const redraw = new Set();
  const recolor = new Set();
  const remove = new Set();
  for (const r of results) {
    for (const n of r.changed_objects ?? []) redraw.add(n);
    for (const n of r.created_objects ?? []) redraw.add(n);
    for (const n of r.deleted_objects ?? []) remove.add(n);
    if (r.object && r.selection) recolor.add(r.object);
  }
  for (const n of remove) redraw.delete(n);
  return { redraw: [...redraw], recolor: [...recolor], remove: [...remove] };
}

/** Short label for a command (history list). */
export function label(cmd) {
  if (Array.isArray(cmd)) return `batch of ${cmd.length}`;
  if (!cmd || typeof cmd !== 'object') return String(cmd);
  const parts = [cmd.op ?? '?'];
  if (cmd.object) parts.push(cmd.object);
  if (cmd.kind) parts.push(cmd.kind);
  if (cmd.select) parts.push(Object.keys(cmd.select)[0]);
  return parts.join(' ');
}

/** Shortens long strings (base64 payloads) for display. */
export function abbreviate(json, max = 120) {
  return JSON.stringify(
    json,
    (_, v) => (typeof v === 'string' && v.length > max ? `${v.slice(0, max)}... (${v.length} chars)` : v),
    2,
  );
}

export const EXAMPLES = [
  ['cube', { op: 'create_primitive', kind: 'cube', name: 'box' }],
  ['select top faces', { op: 'select', object: 'box', select: { faces_facing: [0, 1, 0], within_deg: 10 } }],
  ['move selection up', { op: 'transform', object: 'box', translate: [0, 0.5, 0] }],
  ['taper selection', { op: 'transform', object: 'box', scale: [0.5, 1, 0.5] }],
  ['grow selection', { op: 'select', object: 'box', select: { grow: 1 } }],
  ['twist object', { op: 'transform', object: 'box', target: 'object', rotate_deg: [0, 30, 0], pivot: 'origin' }],
  ['extrude selection', { op: 'extrude', object: 'box', distance: 0.3 }],
  ['delete selected faces', { op: 'delete_faces', object: 'box' }],
  ['sphere', { op: 'create_primitive', kind: 'uv_sphere', name: 'ball', radius: 0.5, segments: 32, rings: 16, center: [2, 0.5, 0] }],
  ['cylinder', { op: 'create_primitive', kind: 'cylinder', name: 'pillar', radius: 0.25, height: 2, segments: 24, center: [-2, 1, 0] }],
  ['grid 200x200 (40k quads)', { op: 'create_primitive', kind: 'grid', name: 'plane', nx: 200, ny: 200, size_x: 6, size_y: 6, center: [0, -1, 0] }],
  ['query box', { op: 'query', object: 'box', include: ['counts', 'bbox', 'selection'] }],
  ['list objects', { op: 'query', include: ['objects'] }],
  ['bevel sharp edges', { op: 'bevel', object: 'box', select: { sharper_than_deg: 30 }, width: 0.05, segments: 3 }],
  ['bevel selected faces outline', { op: 'bevel', object: 'box', width: 0.03, segments: 2 }],
  ['array: 4 copies along x', { op: 'array', object: 'box', count: 4, offset: [1.5, 0, 0] }],
  ['array: radial ring of 8', [
    { op: 'create_primitive', kind: 'cube', name: 'tooth', size: 0.2, center: [1.5, 0, 0] },
    { op: 'array', object: 'tooth', count: 8, axis: 'y' },
  ]],
  ['solidify grid', [
    { op: 'create_primitive', kind: 'grid', name: 'sheet', nx: 4, ny: 4, size_x: 2, size_y: 2, center: [0, 0, -2] },
    { op: 'solidify', object: 'sheet', thickness: 0.1 },
  ]],
  ['modifier: rounded bevel', { op: 'add_modifier', object: 'box', modifier: { type: 'bevel', width: 0.08, segments: 4, angle_deg: 30 } }],
  ['modifier: radial array', { op: 'add_modifier', object: 'box', modifier: { type: 'array', count: 6, axis: 'y', center: [0, 0, -2] } }],
  ['modifier: subdivide', { op: 'add_modifier', object: 'box', modifier: { type: 'subdivide', levels: 1 } }],
  ['toggle modifier 0 off', { op: 'set_modifier', object: 'box', index: 0, enabled: false }],
  ['show modifier stack', { op: 'query', object: 'box', include: ['modifiers'] }],
  ['apply all modifiers', { op: 'apply_modifier', object: 'box', all: true }],
  ['sweep: railing', { op: 'sweep', name: 'rail', profile: [[-0.04, -0.03], [0.04, -0.03], [0.04, 0.03], [-0.04, 0.03]], path: [[-1.5, 1, 1.5], [1.5, 1, 1.5], [1.5, 1, -1.5]], smooth: 8 }],
  ['sweep: twisted horn', { op: 'sweep', name: 'horn', profile: [[0.15, 0], [0, 0.15], [-0.15, 0], [0, -0.15]], path: [[2, 0, 0], [2, 0.5, 0.2], [2.2, 0.9, 0.7]], smooth: 8, scale: [1, 0.05], twist_deg: 90 }],
  ['pipe: hollow handle', { op: 'pipe', name: 'handle', path: [[0.5, 0.2, 0], [0.8, 0.2, 0], [0.8, 0.8, 0], [0.5, 0.8, 0]], radius: 0.05, inner_radius: 0.035, segments: 12, smooth: 6 }],
  ['tube: closed hoop', { op: 'tube', name: 'hoop', path: [[1, -1, 0], [0, -1, 1], [-1, -1, 0], [0, -1, -1]], closed: true, smooth: 8, radius: 0.05 }],
  ['export glb', { op: 'export_glb' }],
  ['batch: new cube, raise top', [
    { op: 'create_primitive', kind: 'cube', name: 'tower', center: [0, 0.5, 2] },
    { op: 'select', object: 'tower', select: { faces_facing: [0, 1, 0] } },
    { op: 'transform', object: 'tower', translate: [0, 1, 0], scale: 0.6 },
  ]],
];
