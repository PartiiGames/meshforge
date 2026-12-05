// Commands for demo 4 (a small island scene) and demo 5 (a robot arm and a
// gear train). Synthetic only. Each step is one apply() batch.
// SPDX-License-Identifier: MIT OR Apache-2.0

const circle = (n, r = 1) => Array.from({ length: n }, (_, i) => {
  const a = (i / n) * Math.PI * 2;
  return [+(Math.cos(a) * r).toFixed(5), +(Math.sin(a) * r).toFixed(5)];
});
const mat = (object, name, color, roughness = 0.8, extra = {}) => ({ op: 'set_material', object, name, color, roughness, ...extra });

// ------------------------------------------------------------- scenery ---
const tree = (name, x, z, s, seed) => [
  { op: 'loft', name, sections: [
    { points: circle(8, 0.07 * s), y: 0, offset: [x, 0, z] },
    { y: 0.45 * s, scale: 0.7, offset: [x, 0, z] },
  ] },
  mat(name, 'bark', [0.22, 0.12, 0.05], 0.9),
  { op: 'create_primitive', kind: 'cone', name: `${name}_c`, radius: 0.42 * s, height: 0.75 * s, segments: 14, center: [x, 0.72 * s, z] },
  { op: 'subdivide', object: `${name}_c`, levels: 1 },
  { op: 'displace', object: `${name}_c`, noise: { seed, amplitude: 0.05 * s, frequency: 5, octaves: 2 } },
  { op: 'array', object: `${name}_c`, count: 3, offset: [0, 0.32 * s, 0] },
  mat(`${name}_c`, 'leaves', [0.07, 0.3, 0.08], 0.85),
  { op: 'join', objects: [name, `${name}_c`], name },
];

export const sceneSteps = [
  {
    caption: 'island: revolve a profile, subdivide twice',
    cmds: [
      { op: 'revolve', name: 'island', profile: [[0, 0.42], [1.2, 0.38], [1.9, 0.22], [2.4, 0.02], [2.7, -0.3], [0, -0.3]], segments: 48 },
      { op: 'subdivide', object: 'island', levels: 2 },
      mat('island', 'grass', [0.16, 0.32, 0.08], 0.95),
    ],
  },
  {
    caption: 'displace it with seeded noise: hills',
    cmds: [{ op: 'displace', object: 'island', noise: { seed: 11, amplitude: 0.22, frequency: 0.7, octaves: 4 } }],
  },
  {
    caption: 'sea: a wide flat cylinder',
    cmds: [
      { op: 'create_primitive', kind: 'cylinder', name: 'sea', radius: 6, height: 0.04, segments: 96, center: [0, 0.02, 0] },
      mat('sea', 'water', [0.03, 0.17, 0.3], 0.4),
    ],
  },
  {
    caption: 'a rock: sphere, subdivide, noise',
    cmds: [
      { op: 'create_primitive', kind: 'uv_sphere', name: 'rocks', radius: 0.22, segments: 16, rings: 10, center: [2.45, 0.05, 0] },
      { op: 'transform', object: 'rocks', target: 'object', scale: [1, 0.7, 1.2] },
      { op: 'subdivide', object: 'rocks', levels: 1 },
      { op: 'displace', object: 'rocks', noise: { seed: 4, amplitude: 0.07, frequency: 5, octaves: 3 } },
      mat('rocks', 'stone', [0.3, 0.29, 0.27], 0.9),
    ],
  },
  {
    caption: 'array the rock round the shore: 7 copies',
    cmds: [{ op: 'array', object: 'rocks', count: 7, axis: 'y', angle_deg: 300, center: [0, 0, 0] }],
  },
  {
    caption: 'a tree: lofted trunk, three noisy cones',
    cmds: tree('tree', -0.9, -0.5, 1, 1),
  },
  {
    caption: 'three more trees: duplicate, move, scale',
    cmds: [
      { op: 'duplicate', object: 'tree', name: 'tree2', translate: [-0.35, 0.02, 1.25], scale: 0.8, pivot: [-0.9, 0, -0.5] },
      { op: 'duplicate', object: 'tree', name: 'tree3', translate: [0.45, -0.04, -0.75], scale: 1.15, pivot: [-0.9, 0, -0.5] },
      { op: 'duplicate', object: 'tree', name: 'tree4', translate: [-0.75, -0.08, 0.35], scale: 0.7, pivot: [-0.9, 0, -0.5] },
      { op: 'join', objects: ['tree', 'tree2', 'tree3', 'tree4'], name: 'trees' },
    ],
  },
  {
    caption: 'a cottage: box, inset windows, boolean a door',
    cmds: [
      { op: 'create_primitive', kind: 'cube', name: 'cottage', size: [0.8, 0.5, 0.6], center: [0.55, 0.62, 0.35] },
      mat('cottage', 'wall', [0.78, 0.72, 0.6], 0.9),
      { op: 'loop_cut', object: 'cottage', select: { edges: 'vertical' }, cuts: 1 },
      { op: 'select', object: 'cottage', select: { tag: 'left' } },
      { op: 'select', object: 'cottage', select: { tag: 'right' }, mode: 'add' },
      { op: 'select', object: 'cottage', select: { in_box: { min: [-1, 0.6, -1], max: [2, 1, 1] } }, mode: 'intersect' },
      { op: 'inset', object: 'cottage', thickness: 0.06, depth: -0.03, individual: true },
      mat('cottage', 'glass', [0.12, 0.2, 0.28], 0.2, { target: 'selection' }),
      { op: 'create_primitive', kind: 'cube', name: 'door', size: [0.18, 0.3, 0.2], center: [0.55, 0.5, 0.65] },
      mat('door', 'door', [0.3, 0.15, 0.06], 0.7),
      { op: 'boolean', object: 'cottage', with: 'door', mode: 'difference' },
      { op: 'delete_object', object: 'door' },
    ],
  },
  {
    caption: 'roof: sweep a triangle, add a chimney',
    cmds: [
      { op: 'sweep', name: 'roof', profile: [[-0.5, 0], [0.5, 0], [0, 0.36]], path: [[0.55, 0.86, 0.0], [0.55, 0.86, 0.7]] },
      mat('roof', 'tiles', [0.45, 0.12, 0.07], 0.8),
      { op: 'create_primitive', kind: 'cube', name: 'chimney', size: [0.1, 0.3, 0.1], center: [0.75, 1.1, 0.25] },
      mat('chimney', 'brick', [0.4, 0.2, 0.15], 0.9),
      { op: 'join', objects: ['roof', 'chimney'], name: 'roof' },
    ],
  },
  {
    caption: 'a bridge deck: sweep a plank along an arch',
    cmds: [
      { op: 'sweep', name: 'bridge', profile: [[-0.16, -0.025], [0.16, -0.025], [0.16, 0.025], [-0.16, 0.025]], path: [[-1.7, 0.3, 1.4], [-2.3, 0.55, 1.95], [-2.9, 0.35, 2.5]], smooth: 10 },
      mat('bridge', 'wood', [0.42, 0.26, 0.12], 0.85),
    ],
  },
  {
    caption: 'railings: pipes along the same arch',
    cmds: [
      { op: 'pipe', name: 'rail', path: [[-1.6, 0.5, 1.52], [-2.2, 0.75, 2.07], [-2.8, 0.55, 2.62]], radius: 0.015, segments: 8, smooth: 10 },
      // Posts from the deck up to the rail at each control point.
      ...[[-1.6, 0.5, 1.52], [-2.2, 0.75, 2.07], [-2.8, 0.55, 2.62]].map(([x, y, z], i) => (
        { op: 'create_primitive', kind: 'cylinder', name: `post${i}`, radius: 0.012, height: 0.26, segments: 8, center: [x, y - 0.12, z] })),
      { op: 'join', objects: ['rail', 'post0', 'post1', 'post2'], name: 'rail' },
      { op: 'duplicate', object: 'rail', name: 'rail2', translate: [-0.22, 0, -0.24] },
      { op: 'join', objects: ['rail', 'rail2'], name: 'rail' },
      mat('rail', 'wood', [0.42, 0.26, 0.12], 0.85),
    ],
  },
  {
    caption: 'an islet for the bridge to land on',
    cmds: [
      { op: 'create_primitive', kind: 'uv_sphere', name: 'islet', radius: 0.6, segments: 24, rings: 12, center: [-3.15, -0.05, 2.75] },
      { op: 'transform', object: 'islet', target: 'object', scale: [1, 0.55, 1] },
      { op: 'displace', object: 'islet', noise: { seed: 9, amplitude: 0.08, frequency: 3, octaves: 3 } },
      mat('islet', 'stone', [0.3, 0.29, 0.27], 0.9),
      // Rest the bridge (and its railings) on both banks.
      { op: 'place', object: 'bridge', on: ['island', 'islet'], contact: 'first', with: ['rail'] },
    ],
  },
];

// ------------------------------------------------------------- machine ---
// Robot arm in the XY plane at x = 0; a gear train beside it at x = 1.4.
// Pivots (world): turret y axis at (0, 0.3, 0); shoulder z axis at
// (0, 0.62, 0); elbow at (0, 1.32, 0)... see machinePivots.
const gear = (name, teeth, r, cx, cy, cz, color) => [
  { op: 'create_primitive', kind: 'cylinder', name, radius: r, height: 0.08, segments: teeth * 4, center: [0, 0, 0] },
  { op: 'create_primitive', kind: 'cube', name: `${name}_t`, size: [0.07, 0.08, Math.PI * 2 * r / teeth * 0.5], center: [r + 0.025, 0, 0] },
  { op: 'array', object: `${name}_t`, count: teeth, axis: 'y', angle_deg: 360, center: [0, 0, 0] },
  { op: 'boolean', object: name, with: `${name}_t`, mode: 'union' },
  { op: 'delete_object', object: `${name}_t` },
  { op: 'create_primitive', kind: 'cylinder', name: `${name}_h`, radius: r * 0.25, height: 0.3, segments: 24 },
  { op: 'boolean', object: name, with: `${name}_h`, mode: 'difference' },
  { op: 'delete_object', object: `${name}_h` },
  { op: 'transform', object: name, target: 'object', rotate_deg: [90, 0, 0], translate: [cx, cy, cz], pivot: 'origin' },
  mat(name, `${name}_m`, color, 0.35, { metallic: 0.8 }),
];

export const machinePivots = {
  turret: { at: [0, 0.3, 0], axis: 'y', parent: null },
  upper: { at: [0, 0.62, 0], axis: 'z', parent: 'turret' },
  fore: { at: [0, 1.3, 0], axis: 'z', parent: 'upper' },
  hand: { at: [0.6, 1.3, 0], axis: 'x', parent: 'fore' },
  gearA: { at: [1.5, 0.75, -0.4], axis: 'z', parent: null },
  gearB: { at: [1.5 + 0.3 + 0.18 + 0.05, 0.75, -0.4], axis: 'z', parent: null },
};

export const machineSteps = [
  {
    caption: 'base: revolve a stepped profile',
    cmds: [
      { op: 'revolve', name: 'base', profile: [[0, 0], [0.42, 0], [0.42, 0.08], [0.32, 0.12], [0.26, 0.3], [0, 0.3]], segments: 48, sharp: [1, 2, 3] },
      mat('base', 'steel', [0.18, 0.19, 0.21], 0.45, { metallic: 0.7 }),
    ],
  },
  {
    caption: 'bolts: array a cylinder round the rim',
    cmds: [
      { op: 'create_primitive', kind: 'cylinder', name: 'bolts', radius: 0.022, height: 0.04, segments: 6, center: [0.37, 0.1, 0] },
      { op: 'array', object: 'bolts', count: 8, axis: 'y', angle_deg: 360, center: [0, 0, 0] },
      mat('bolts', 'chrome', [0.8, 0.8, 0.82], 0.25, { metallic: 1 }),
      { op: 'join', objects: ['base', 'bolts'], name: 'base' },
    ],
  },
  {
    caption: 'turret: cylinder, bevel, union a shoulder axle',
    cmds: [
      { op: 'create_primitive', kind: 'cylinder', name: 'turret', radius: 0.22, height: 0.34, segments: 32, center: [0, 0.47, 0] },
      { op: 'bevel', object: 'turret', select: { edges: 'border', of: { tag: 'top' } }, width: 0.03, segments: 2 },
      mat('turret', 'orange', [0.85, 0.32, 0.03], 0.5),
      { op: 'create_primitive', kind: 'cylinder', name: 'shoulder', radius: 0.12, height: 0.36, segments: 24, center: [0, 0.62, 0] },
      { op: 'transform', object: 'shoulder', target: 'object', rotate_deg: [90, 0, 0] },
      mat('shoulder', 'steel', [0.18, 0.19, 0.21], 0.45, { metallic: 0.7 }),
      { op: 'boolean', object: 'turret', with: 'shoulder', mode: 'union' },
      { op: 'delete_object', object: 'shoulder' },
    ],
  },
  {
    caption: 'upper arm: a box, loop cuts, bevel',
    cmds: [
      { op: 'create_primitive', kind: 'cube', name: 'upper', size: [0.16, 0.8, 0.14], center: [0, 0.96, 0] },
      { op: 'loop_cut', object: 'upper', select: { edges: 'vertical' }, cuts: 2 },
      { op: 'select', object: 'upper', select: { in_box: { min: [-1, 0.8, -1], max: [1, 1.12, 1] } } },
      { op: 'transform', object: 'upper', scale: [0.8, 1, 0.8] },
      { op: 'bevel', object: 'upper', select: { edges: 'vertical', within_deg: 20 }, width: 0.025, segments: 2 },
      mat('upper', 'orange', [0.85, 0.32, 0.03], 0.5),
    ],
  },
  {
    caption: 'elbow: a torus and an axle, boolean union',
    cmds: [
      { op: 'create_primitive', kind: 'cylinder', name: 'elbow', radius: 0.1, height: 0.22, segments: 24, center: [0, 1.3, 0] },
      { op: 'transform', object: 'elbow', target: 'object', rotate_deg: [90, 0, 0] },
      { op: 'create_primitive', kind: 'torus', name: 'ring', radius: 0.1, minor_radius: 0.025, segments: 32, rings: 10, center: [0, 1.3, 0] },
      { op: 'transform', object: 'ring', target: 'object', rotate_deg: [90, 0, 0] },
      { op: 'boolean', object: 'elbow', with: 'ring', mode: 'union' },
      { op: 'delete_object', object: 'ring' },
      mat('elbow', 'steel', [0.18, 0.19, 0.21], 0.45, { metallic: 0.7 }),
    ],
  },
  {
    caption: 'forearm: loft a tapered section',
    cmds: [
      { op: 'loft', name: 'fore', sections: [
        { points: [[-0.07, -0.06], [0.07, -0.06], [0.07, 0.06], [-0.07, 0.06]], y: 0, rotate_deg: [0, 0, -90], offset: [0.05, 1.3, 0] },
        { y: 0, scale: 0.7, rotate_deg: [0, 0, -90], offset: [0.56, 1.3, 0] },
      ] },
      mat('fore', 'orange', [0.85, 0.32, 0.03], 0.5),
      { op: 'join', objects: ['fore', 'elbow'], name: 'fore' },
    ],
  },
  {
    caption: 'wrist and gripper: cylinder, extruded fingers',
    cmds: [
      { op: 'create_primitive', kind: 'cylinder', name: 'hand', radius: 0.06, height: 0.08, segments: 20, center: [0.6, 1.3, 0] },
      { op: 'transform', object: 'hand', target: 'object', rotate_deg: [0, 0, 90] },
      { op: 'create_primitive', kind: 'cube', name: 'palm', size: [0.04, 0.16, 0.06], center: [0.66, 1.3, 0] },
      { op: 'loop_cut', object: 'palm', select: { edges: 'vertical' }, cuts: 2 },
      { op: 'select', object: 'palm', select: { in_box: { min: [0.67, 1.33, -1], max: [0.7, 1.4, 1] } } },
      { op: 'select', object: 'palm', select: { in_box: { min: [0.67, 1.2, -1], max: [0.7, 1.27, 1] } }, mode: 'add' },
      { op: 'select', object: 'palm', select: { faces_facing: [1, 0, 0] }, mode: 'intersect' },
      { op: 'extrude', object: 'palm', distance: 0.12 },
      { op: 'join', objects: ['hand', 'palm'], name: 'hand' },
      mat('hand', 'chrome', [0.8, 0.8, 0.82], 0.25, { metallic: 1 }),
    ],
  },
  {
    caption: 'a 24-tooth gear: cylinder + arrayed teeth, union, bore',
    cmds: gear('gearA', 24, 0.3, 1.5, 0.75, -0.4, [0.75, 0.6, 0.2]),
  },
  {
    caption: 'a 15-tooth gear, the same way',
    cmds: gear('gearB', 15, 0.18, 1.5 + 0.3 + 0.18 + 0.05, 0.75, -0.4, [0.55, 0.57, 0.62]),
  },
  {
    caption: 'a frame for the gears: box, inset, bevel, two axles',
    cmds: [
      { op: 'create_primitive', kind: 'cube', name: 'frame', size: [1.3, 1.1, 0.06], center: [1.75, 0.55, -0.5] },
      { op: 'select', object: 'frame', select: { tag: 'front' } },
      { op: 'inset', object: 'frame', thickness: 0.06, depth: -0.02 },
      { op: 'bevel', object: 'frame', select: { edges: 'border', of: { tag: 'front' } }, width: 0.012, segments: 2 },
      { op: 'create_primitive', kind: 'cylinder', name: 'axles', radius: 0.05, height: 0.2, segments: 16, center: [1.5, 0.75, -0.42] },
      { op: 'transform', object: 'axles', target: 'object', rotate_deg: [90, 0, 0] },
      { op: 'duplicate', object: 'axles', name: 'axle2', translate: [0.53, 0, 0] },
      { op: 'join', objects: ['frame', 'axles', 'axle2'], name: 'frame' },
      mat('frame', 'steel', [0.18, 0.19, 0.21], 0.45, { metallic: 0.7 }),
    ],
  },
];
