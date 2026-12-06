// The launch video's centrepiece: a small courtyard (lawn, hills, paving, a
// workshop, trees, rocks, crates, a lamp, the robot arm and gear train of
// video 5 and the dressed mannequin of video 1), built as JSON command
// batches. Synthetic only; metres, y up, the camera mostly on +z.
// SPDX-License-Identifier: MIT OR Apache-2.0
import { machineSteps, machinePivots } from './scenes.mjs';
import { figureSteps, figureObjects } from './figure.mjs';

const circle = (n, r = 1) => Array.from({ length: n }, (_, i) => {
  const a = (i / n) * Math.PI * 2;
  return [+(Math.cos(a) * r).toFixed(5), +(Math.sin(a) * r).toFixed(5)];
});
const mat = (object, name, color, roughness = 0.8, extra = {}) => ({ op: 'set_material', object, name, color, roughness, ...extra });

const tree = (name, x, z, s, seed) => [
  { op: 'loft', name, sections: [
    { points: circle(8, 0.07 * s), y: 0, offset: [x, 0, z] },
    { y: 0.45 * s, scale: 0.7, offset: [x, 0, z] },
  ] },
  mat(name, 'bark', [0.22, 0.12, 0.05], 0.9),
  { op: 'create_primitive', kind: 'cone', name: `${name}_c`, radius: 0.42 * s, height: 0.75 * s, segments: 14, center: [x, 0.72 * s, z] },
  { op: 'subdivide', object: `${name}_c`, levels: 1 },
  { op: 'displace', object: `${name}_c`, noise: { seed, amplitude: 0.05 * s, frequency: 5 / s, octaves: 2 } },
  { op: 'array', object: `${name}_c`, count: 3, offset: [0, 0.32 * s, 0] },
  mat(`${name}_c`, 'leaves', [0.07, 0.3, 0.08], 0.85),
  { op: 'join', objects: [name, `${name}_c`], name },
];

// Where the machine and the mannequin stand on the paving.
// The paving's inset top is at 0.08 - 0.015; each group is also dropped onto it
// with place (full contact), so nothing hovers.
export const MACHINE_AT = [0.9, 0.065, -0.6];
export const FIGURE_AT = [-1.7, 0.065, 0.7];
const machineObjects = ['base', 'turret', 'upper', 'fore', 'hand', 'gearA', 'gearB', 'frame'];
const moveAll = (names, at) => names.map((object) => ({ op: 'transform', object, target: 'object', translate: at }));
export const launchPivots = Object.fromEntries(Object.entries(machinePivots).map(([k, p]) => [k, { ...p, at: p.at.map((v, i) => v + MACHINE_AT[i]) }]));

export const courtyardSteps = [
  {
    caption: 'ground: a lawn disc and a revolved ring of hills',
    cmds: [
      { op: 'create_primitive', kind: 'cylinder', name: 'lawn', radius: 7.2, height: 0.2, segments: 96, center: [0, -0.1, 0] },
      mat('lawn', 'grass', [0.2, 0.36, 0.1], 0.95),
      { op: 'revolve', name: 'hills', profile: [[6.4, -0.3], [8.5, 0.5], [11, 1.9], [14, 2.8], [17, 1.6], [20, -0.4], [6.4, -0.4]], segments: 64 },
      { op: 'subdivide', object: 'hills', levels: 2 },
      mat('hills', 'grass', [0.2, 0.36, 0.1], 0.95),
    ],
  },
  {
    caption: 'displace the hills with seeded noise',
    cmds: [{ op: 'displace', object: 'hills', noise: { seed: 11, amplitude: 0.7, frequency: 0.22, octaves: 4 } }],
  },
  {
    caption: 'paving: a disc, inset the top',
    cmds: [
      { op: 'create_primitive', kind: 'cylinder', name: 'paving', radius: 3.8, height: 0.08, segments: 72, center: [0, 0.04, -0.4] },
      mat('paving', 'stone', [0.5, 0.48, 0.45], 0.9),
      { op: 'select', object: 'paving', select: { tag: 'top' } },
      { op: 'inset', object: 'paving', thickness: 0.3, depth: -0.015 },
      mat('paving', 'flags', [0.62, 0.6, 0.56], 0.85, { target: 'selection' }),
    ],
  },
  {
    caption: 'workshop: a box, loop cut, window band',
    cmds: [
      { op: 'create_primitive', kind: 'cube', name: 'workshop', size: [4.4, 2.8, 3.0], center: [-0.6, 1.4, -5.8] },
      mat('workshop', 'wall', [0.8, 0.74, 0.64], 0.9),
      // Fully on the lawn, clear of the paving's edge, resting on it.
      { op: 'place', object: 'workshop', on: 'lawn' },
      { op: 'loop_cut', object: 'workshop', select: { edges: 'vertical' }, cuts: 2 },
      { op: 'select', object: 'workshop', select: { tag: 'front' } },
      { op: 'select', object: 'workshop', select: { in_box: { min: [-5, 1.92, -9], max: [5, 2.52, 9] } }, mode: 'intersect' },
      { op: 'inset', object: 'workshop', thickness: 0.12, depth: -0.06, individual: true },
      mat('workshop', 'glass', [0.12, 0.2, 0.28], 0.15, { target: 'selection' }),
    ],
  },
  {
    caption: 'a door: boolean difference',
    cmds: [
      { op: 'create_primitive', kind: 'cube', name: 'door', size: [1.5, 1.7, 0.5], center: [-0.6, 0.85, -4.3] },
      mat('door', 'door', [0.32, 0.17, 0.07], 0.7),
      { op: 'boolean', object: 'workshop', with: 'door', mode: 'difference' },
      { op: 'delete_object', object: 'door' },
    ],
  },
  {
    caption: 'roof: sweep a triangle, a flue',
    cmds: [
      { op: 'sweep', name: 'roof', profile: [[-2.5, 0], [2.5, 0], [0, 1.15]], path: [[-0.6, 2.8, -7.5], [-0.6, 2.8, -4.1]] },
      mat('roof', 'tiles', [0.42, 0.13, 0.08], 0.8),
      { op: 'create_primitive', kind: 'cylinder', name: 'flue', radius: 0.12, height: 1.0, segments: 16, center: [0.6, 3.52, -6.4] },
      mat('flue', 'steel', [0.18, 0.19, 0.21], 0.45, { metallic: 0.7 }),
      { op: 'join', objects: ['roof', 'flue'], name: 'roof' },
    ],
  },
  {
    caption: 'trees: lofted trunks, noisy cones',
    cmds: [
      ...tree('tree', -5.0, -2.6, 3.2, 1),
      { op: 'duplicate', object: 'tree', name: 'tree2', translate: [9.6, 0, -0.9], scale: 1.15, pivot: [-5.0, 0, -2.6] },
      { op: 'duplicate', object: 'tree', name: 'tree3', translate: [1.6, 0, -4.4], scale: 0.85, pivot: [-5.0, 0, -2.6] },
      { op: 'duplicate', object: 'tree', name: 'tree4', translate: [10.2, 0, 4.6], scale: 0.8, pivot: [-5.0, 0, -2.6] },
      { op: 'join', objects: ['tree', 'tree2', 'tree3', 'tree4'], name: 'trees' },
    ],
  },
  {
    caption: 'rocks: sphere, noise, radial array',
    cmds: [
      { op: 'create_primitive', kind: 'uv_sphere', name: 'rocks', radius: 0.45, segments: 16, rings: 10, center: [6.6, 0.05, 0] },
      { op: 'transform', object: 'rocks', target: 'object', scale: [1.2, 0.7, 1] },
      { op: 'subdivide', object: 'rocks', levels: 1 },
      { op: 'displace', object: 'rocks', noise: { seed: 4, amplitude: 0.14, frequency: 2.5, octaves: 3 } },
      { op: 'array', object: 'rocks', count: 7, axis: 'y', angle_deg: 330, center: [0, 0, 0] },
      mat('rocks', 'rock', [0.32, 0.31, 0.29], 0.9),
    ],
  },
  {
    caption: 'crates: bevelled boxes, arrayed',
    cmds: [
      { op: 'create_primitive', kind: 'cube', name: 'crates', size: [0.6, 0.6, 0.6], center: [1.0, 0.38, -2.2] },
      { op: 'bevel', object: 'crates', select: { all: true }, width: 0.04, segments: 2 },
      { op: 'array', object: 'crates', count: 3, offset: [0.66, 0, 0] },
      { op: 'duplicate', object: 'crates', name: 'crate_top', translate: [0.33, 0.6, 0.02], scale: 1 },
      { op: 'join', objects: ['crates', 'crate_top'], name: 'crates' },
      { op: 'place', object: 'crates', on: 'paving' },
      mat('crates', 'wood', [0.5, 0.32, 0.15], 0.85),
    ],
  },
  {
    caption: 'a lamp: pipe along a curve, a globe',
    cmds: [
      { op: 'pipe', name: 'lamp', path: [[2.7, 0.08, 1.4], [2.7, 2.5, 1.4], [2.6, 2.85, 1.4], [2.2, 2.8, 1.4]], radius: 0.05, segments: 12, smooth: 6 },
      mat('lamp', 'iron', [0.08, 0.08, 0.09], 0.5, { metallic: 0.6 }),
      { op: 'create_primitive', kind: 'uv_sphere', name: 'globe', radius: 0.16, segments: 16, rings: 10, center: [2.15, 2.6, 1.4] },
      mat('globe', 'glow', [1.0, 0.86, 0.55], 0.3),
      { op: 'join', objects: ['lamp', 'globe'], name: 'lamp' },
      { op: 'place', object: 'lamp', on: 'paving' },
    ],
  },
  {
    caption: 'the robot arm (video 5)',
    cmds: [...machineSteps.slice(0, 7).flatMap((s) => s.cmds), ...moveAll(['base', 'turret', 'upper', 'fore', 'hand'], MACHINE_AT), { op: 'place', object: 'base', on: 'paving', with: ['turret', 'upper', 'fore', 'hand'] }],
  },
  {
    caption: 'the gear train',
    cmds: [...machineSteps.slice(7).flatMap((s) => s.cmds), ...moveAll(['gearA', 'gearB', 'frame'], MACHINE_AT), { op: 'place', object: 'frame', on: 'paving', with: ['gearA', 'gearB'] }],
  },
  {
    caption: 'the mannequin: trousers and shoes',
    cmds: [...figureSteps.slice(0, 7).flatMap((s) => s.cmds), ...moveAll(['trousers', 'shoes'], FIGURE_AT)],
  },
  {
    caption: 'the mannequin: shirt, collar, hands, head',
    cmds: [...figureSteps.slice(7).flatMap((s) => s.cmds), ...moveAll(figureObjects.filter((o) => o !== 'trousers' && o !== 'shoes'), FIGURE_AT), { op: 'place', object: 'shoes', on: 'paving', with: figureObjects.filter((o) => o !== 'shoes') }],
  },
];
export { machineObjects };
