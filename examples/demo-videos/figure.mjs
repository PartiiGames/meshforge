// The dressed mannequin of the demo videos, as meshforge commands.
// Synthetic, all ages: the legs are built as trousers and the torso as a
// shirt from the first step, so no frame ever shows a bare body. Only the
// head, neck and hands are plain "mannequin" material (no anatomy).
// SPDX-License-Identifier: MIT OR Apache-2.0

const circle = (n) => Array.from({ length: n }, (_, i) => {
  const a = (i / n) * Math.PI * 2;
  return [+Math.cos(a).toFixed(5), +Math.sin(a).toFixed(5)];
});
const ring = circle(16);

export const colors = {
  trousers: [0.04, 0.07, 0.2],
  shirt: [0.03, 0.32, 0.36],
  shoes: [0.06, 0.035, 0.02],
  mannequin: [0.5, 0.33, 0.2],
  buttons: [0.9, 0.88, 0.8],
};

// One step = one caption + one batch (one apply call, timed in the page).
// `show` lists the objects visible after the step.
export const figureSteps = [
  {
    caption: 'loft a trouser leg from four sections',
    cmds: [
      { op: 'loft', name: 'trousers', sections: [
        { points: ring, y: 0.06, scale: 0.052, offset: [0.095, 0, 0] },
        { y: 0.5, scale: 0.062, offset: [0.095, 0, 0] },
        { y: 0.76, scale: 0.078, offset: [0.093, 0, 0] },
        { y: 0.99, scale: 0.082, offset: [0.09, 0, 0] },
      ] },
      { op: 'set_material', object: 'trousers', name: 'denim', color: colors.trousers, roughness: 0.9 },
    ],
  },
  {
    caption: 'loop cut the leg so the knee can bend',
    cmds: [{ op: 'loop_cut', object: 'trousers', select: { edges: 'vertical', within_deg: 25 }, cuts: 3 }],
  },
  {
    caption: 'mirror the leg',
    cmds: [{ op: 'mirror', object: 'trousers', axis: 'x' }],
  },
  {
    caption: 'a box for the seat, bevelled round',
    cmds: [
      { op: 'create_primitive', kind: 'cube', name: 'seat', size: [0.3, 0.17, 0.18], center: [0, 0.97, 0] },
      { op: 'bevel', object: 'seat', select: { all: true }, width: 0.06, segments: 3 },
      { op: 'set_material', object: 'seat', name: 'denim', color: colors.trousers, roughness: 0.9 },
    ],
  },
  {
    caption: 'boolean union: one pair of trousers',
    cmds: [
      { op: 'boolean', object: 'trousers', with: 'seat', mode: 'union' },
      { op: 'delete_object', object: 'seat' },
    ],
  },
  {
    caption: 'a shoe: box, extrude the toe, subdivide',
    cmds: [
      { op: 'create_primitive', kind: 'cube', name: 'shoes', size: [0.1, 0.08, 0.14], center: [0.095, 0.04, -0.005] },
      { op: 'select', object: 'shoes', select: { tag: 'front' } },
      { op: 'extrude', object: 'shoes', distance: 0.1 },
      { op: 'transform', object: 'shoes', scale: [1, 0.6, 1], translate: [0, -0.012, 0] },
      { op: 'subdivide', object: 'shoes', levels: 2 },
      { op: 'set_material', object: 'shoes', name: 'leather', color: colors.shoes, roughness: 0.5 },
    ],
  },
  {
    caption: 'mirror the shoe',
    cmds: [{ op: 'mirror', object: 'shoes', axis: 'x' }],
  },
  {
    caption: 'loft the shirt body',
    cmds: [
      { op: 'loft', name: 'shirt', sections: [
        { points: ring, y: 0.86, scale: [0.185, 0.13] },
        { y: 1.05, scale: [0.172, 0.118] },
        { y: 1.25, scale: [0.19, 0.128] },
        { y: 1.38, scale: [0.2, 0.112] },
        { y: 1.445, scale: [0.13, 0.088] },
        { y: 1.48, scale: [0.07, 0.064] },
      ] },
      { op: 'loop_cut', object: 'shirt', select: { edges: 'vertical', within_deg: 30 }, cuts: 2 },
      { op: 'set_material', object: 'shirt', name: 'cotton', color: colors.shirt, roughness: 0.85 },
    ],
  },
  {
    caption: 'sweep a sleeve down the arm',
    cmds: [
      { op: 'pipe', name: 'sleeve', path: [[0.09, 1.36, 0], [0.2, 1.335, 0], [0.3, 1.1, 0], [0.385, 0.88, 0.02]], radius: 0.056, scale: [1, 0.72], segments: 14, smooth: 6 },
      { op: 'set_material', object: 'sleeve', name: 'cotton', color: colors.shirt, roughness: 0.85 },
    ],
  },
  {
    caption: 'mirror the sleeve',
    cmds: [{ op: 'mirror', object: 'sleeve', axis: 'x' }],
  },
  {
    caption: 'boolean union: shirt and sleeves',
    cmds: [
      { op: 'boolean', object: 'shirt', with: 'sleeve', mode: 'union' },
      { op: 'delete_object', object: 'sleeve' },
    ],
  },
  {
    caption: 'a collar ring and an array of buttons',
    cmds: [
      { op: 'create_primitive', kind: 'torus', name: 'collar', radius: 0.068, minor_radius: 0.016, segments: 24, rings: 8, center: [0, 1.462, 0] },
      { op: 'set_material', object: 'collar', name: 'cotton', color: colors.shirt, roughness: 0.85 },
      { op: 'create_primitive', kind: 'uv_sphere', name: 'buttons', radius: 0.011, segments: 10, rings: 6, center: [0, 1.33, 0.118] },
      { op: 'transform', object: 'buttons', target: 'object', scale: [1, 1, 0.5] },
      { op: 'array', object: 'buttons', count: 4, offset: [0, -0.085, 0] },
      { op: 'set_material', object: 'buttons', name: 'button', color: colors.buttons, roughness: 0.3 },
    ],
  },
  {
    caption: 'hands: a capsule, flattened and turned',
    cmds: [
      { op: 'create_primitive', kind: 'capsule', name: 'hands', radius: 0.042, height: 0.17, segments: 12, rings: 3, center: [0.41, 0.81, 0.025] },
      { op: 'transform', object: 'hands', target: 'object', scale: [1, 1, 0.62], rotate_deg: [0, 0, 22] },
      { op: 'mirror', object: 'hands', axis: 'x' },
      { op: 'set_material', object: 'hands', name: 'mannequin', color: colors.mannequin, roughness: 0.6 },
    ],
  },
  {
    caption: 'neck and head: cylinder plus a stretched sphere',
    cmds: [
      { op: 'create_primitive', kind: 'cylinder', name: 'head', radius: 0.047, height: 0.14, segments: 16, center: [0, 1.5, 0] },
      { op: 'create_primitive', kind: 'uv_sphere', name: 'skull', radius: 0.1, segments: 24, rings: 14, center: [0, 1.64, 0.008] },
      { op: 'transform', object: 'skull', target: 'object', scale: [0.88, 1.13, 1] },
      { op: 'boolean', object: 'head', with: 'skull', mode: 'union' },
      { op: 'delete_object', object: 'skull' },
      { op: 'set_material', object: 'head', name: 'mannequin', color: colors.mannequin, roughness: 0.6 },
    ],
  },
];

// Rig for video 2. Left is +X; the right side mirrors it.
const side = (s, P) => {
  const m = ([x, y, z]) => [s * x, y, z];
  return [
    { name: `${P}shoulder`, parent: 'chest', head: m([0.06, 1.38, 0]) },
    { name: `${P}upperarm`, parent: `${P}shoulder`, head: m([0.2, 1.335, 0]) },
    { name: `${P}forearm`, parent: `${P}upperarm`, head: m([0.3, 1.1, 0]) },
    { name: `${P}hand`, parent: `${P}forearm`, head: m([0.385, 0.88, 0.02]), tail: m([0.44, 0.73, 0.03]) },
    { name: `${P}thigh`, parent: 'hips', head: m([0.095, 0.92, 0]) },
    { name: `${P}shin`, parent: `${P}thigh`, head: m([0.095, 0.5, 0]) },
    { name: `${P}foot`, parent: `${P}shin`, head: m([0.095, 0.08, 0]), tail: m([0.095, 0.03, 0.15]) },
  ];
};
export const figureJoints = [
  { name: 'hips', head: [0, 0.95, 0] },
  { name: 'spine', parent: 'hips', head: [0, 1.1, 0] },
  { name: 'chest', parent: 'spine', head: [0, 1.28, 0] },
  { name: 'neck', parent: 'chest', head: [0, 1.46, 0] },
  { name: 'head', parent: 'neck', head: [0, 1.56, 0], tail: [0, 1.76, 0] },
  ...side(1, 'L_'),
  ...side(-1, 'R_'),
];

export const figureObjects = ['trousers', 'shoes', 'shirt', 'collar', 'buttons', 'hands', 'head'];

// Video 3: a jacket over the shirt, 1.5 to 2 cm off it, 3/4 sleeves.
export const jacketCmds = [
  { op: 'loft', name: 'jacket', sections: [
    { points: ring, y: 0.83, scale: [0.207, 0.152] },
    { y: 1.05, scale: [0.193, 0.14] },
    { y: 1.25, scale: [0.212, 0.15] },
    { y: 1.38, scale: [0.222, 0.134] },
    { y: 1.45, scale: [0.15, 0.106] },
    { y: 1.495, scale: [0.088, 0.082] },
  ] },
  { op: 'loop_cut', object: 'jacket', select: { edges: 'vertical', within_deg: 30 }, cuts: 2 },
  { op: 'pipe', name: 'jsleeve', path: [[0.09, 1.36, 0], [0.2, 1.335, 0], [0.3, 1.1, 0], [0.355, 0.96, 0.012]], radius: 0.072, scale: [1, 0.86], segments: 14, smooth: 6 },
  { op: 'mirror', object: 'jsleeve', axis: 'x' },
  { op: 'boolean', object: 'jacket', with: 'jsleeve', mode: 'union' },
  { op: 'delete_object', object: 'jsleeve' },
  { op: 'set_material', object: 'jacket', name: 'jacket', color: [0.62, 0.36, 0.06], roughness: 0.75 },
];
