#!/usr/bin/env node
// Generates web/runtime/meshforge.d.ts: the runtime API (hand-written below)
// plus the command types (generated from the core's schema, read from the
// built full wasm via ops_schema_json(), so they cannot drift).
//
//   scripts/build-wasm.sh full && node scripts/gen-dts.mjs          # write
//   node scripts/gen-dts.mjs --check                                # exit 1 if stale
//
// The file is self-contained `declare module "meshforge" {...}`,
// `declare module "meshforge-weights" {...}` and `declare module
// "meshforge-cloth" {...}` blocks: the form Partii injects
// into a game's starter types.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const out = `${root}web/runtime/meshforge.d.ts`;

export async function generate() {
  const glue = await import(`${root}web/pkg/meshforge_wasm.js`);
  glue.initSync({ module: readFileSync(`${root}web/pkg/meshforge_wasm_bg.wasm`) });
  return render(JSON.parse(glue.ops_schema_json()));
}

const lit = (v) => JSON.stringify(v);
const ident = (k) => (/^[A-Za-z_$][\w$]*$/.test(k) ? k : lit(k));
const pascal = (s) => s.replace(/(^|_)([a-z0-9])/g, (_, __, c) => c.toUpperCase());

function tsType(f, indent) {
  const en = f.enum?.map(lit).join(' | ');
  switch (f.type) {
    case 'string': return en ?? 'string';
    case 'number':
    case 'int': return 'number';
    case 'bool': return 'boolean';
    case 'number[2]': return '[number, number]';
    case 'number[3]': return 'Vec3';
    case 'number[4]': return '[number, number, number, number]';
    case 'number[3|4]': return 'Vec3 | [number, number, number, number]';
    case 'number[3|4][]': return 'Array<Vec3 | [number, number, number, number]>';
    case 'int[]': return 'number[]';
    case 'int[2]': return '[number, number]';
    case 'int[2][]': return 'Array<[number, number]>';
    case 'int[][2]': return '[number[], number[]]';
    case 'int[3]': return '[number, number, number]';
    case 'lattice_point[]': return 'Array<{ index: [number, number, number]; offset?: Vec3; position?: Vec3 }>';
    case 'spline[]': return 'Array<{ points: Vec3[]; type?: "bezier" | "poly" | "nurbs"; cyclic?: boolean; handles?: HandleType | HandleType[]; handles_right?: HandleType | HandleType[]; left?: Vec3[]; right?: Vec3[]; tilt_deg?: number[]; radius?: number[]; weights?: number[]; order?: number; endpoint?: boolean; resolution?: number }>';
    case 'curve_point[]': return 'Array<{ index: number; position?: Vec3; offset?: Vec3; left?: Vec3; right?: Vec3; handles?: HandleType; handles_right?: HandleType; tilt_deg?: number; radius?: number; weight?: number }>';
    case 'number[2][]': return 'Array<[number, number]>';
    case 'number[3][]': return 'Vec3[]';
    case 'number | number[2]': return 'number | [number, number]';
    case 'section[]': return 'Array<{ points?: Array<[number, number]>; y?: number; offset?: Vec3; scale?: number | [number, number]; rotate_deg?: number | Vec3 }>';
    case 'joint[]': return 'Array<{ name: string; parent?: string; head: Vec3; tail?: Vec3 }>';
    case 'joint rotations': return 'Record<string, Vec3>';
    case 'joint transforms': return 'Record<string, { translation?: Vec3; rotation?: number[]; euler?: Vec3; scale?: Vec3 }>';
    case 'name weights': return 'Record<string, number>';
    case 'collider_motion[]': return 'Array<{ object: string; keys: Array<{ frame: number; rotations?: Record<string, Vec3>; rotate?: Vec3; translate?: Vec3 }>; pivot?: Vec3 }>';
    case 'cloth_region[]': return 'Array<{ select: Selector; bend_scale?: number; stretch_scale?: number; shape_stiffness?: number }>';
    case 'cloth_target_region[]': return 'Array<{ select: Selector; weight: number }>';
    case 'number[]': return 'number[]';
    case 'surface_point[]': return 'Array<{ face: number; weights: number[] }>';
    case 'light[]': return 'Array<{ type: "sun"; direction: Vec3; strength?: number; color?: Vec3 } | { type: "point"; position: Vec3; power?: number; color?: Vec3 }>';
    case 'string[]': return f.enum ? `Array<${en}>` : 'string[]';
    case 'string | string[]': return 'string | string[]';
    case 'number | number[3]': return 'number | Vec3';
    case 'string | number[3]': return `${en ?? 'string'} | Vec3`;
    case 'base64': return 'string';
    case 'modifier': return 'Modifier';
    case 'modifier[]': return 'Modifier[]';
    case 'constraint': return 'Constraint';
    case 'constraint keys': return 'Partial<Constraint>';
    case 'joint limits': return 'Record<string, { x?: [number, number]; y?: [number, number]; z?: [number, number] }>';
    case 'modifier keys': return 'ModifierKeys';
    case 'recipe': return 'Record<string, unknown>';
    case 'band_shape': return '{ oval: [number, number] } | { curve: Array<[number, number]> }';
    case 'sewing_pattern': return '{ panels: Array<{ name: string; edges: Array<{ name: string; points: Array<[number, number]> }> }>; seams: Array<{ a: [string, string]; b: [string, string] }>; front?: string[]; band?: Array<[string, string]> }';
    case 'selector': return 'Selector';
    case 'edge_selector': return 'EdgeSelector';
    case 'object': return objType(f.fields ?? [], indent);
  }
  const m = /^\{(.*)\}$/.exec(f.type);
  if (m) {
    const parts = [...m[1].matchAll(/"(\w+)":([^,]+)/g)].map(([, k, t]) => `${k}: ${tsType({ type: t.trim() }, indent)}`);
    return `{ ${parts.join('; ')} }`;
  }
  // A new type in the schema's vocabulary: teach this generator.
  throw new Error(`gen-dts: unknown schema type ${lit(f.type)} (field ${f.name ?? '?'})`);
}

const doc = (f, pad) => {
  const bits = [f.doc];
  if (f.default !== undefined) bits.push(`Default ${lit(f.default)}.`);
  if (f.range) {
    const r = f.range;
    bits.push(`Range ${r.min !== undefined ? (r.min_exclusive ? `> ${r.min}` : `>= ${r.min}`) : ''}${r.min !== undefined && r.max !== undefined ? ', ' : ''}${r.max !== undefined ? `<= ${r.max}` : ''}.`);
  }
  return `${pad}/** ${bits.join(' ').replace(/\*\//g, '*\\/')} */\n`;
};

function fieldLines(fields, indent) {
  const pad = '  '.repeat(indent);
  return fields.map((f) => `${doc(f, pad)}${pad}${ident(f.name)}${f.required ? '' : '?'}: ${tsType(f, indent + 1)};\n`).join('');
}

function objType(fields, indent) {
  return `{\n${fieldLines(fields, indent + 1)}${'  '.repeat(indent)}}`;
}

// Keys of error objects. The list of keys comes from the core schema
// (error_codes()[].fields); this table gives each one its TS type and doc.
// A key the schema adds without a line here fails the build: teach it here.
const ERROR_FIELDS = {
  field: ['string', 'The argument at fault (dotted path for nested keys, e.g. "noise.seed").'],
  detail: ['string', 'The parser\'s own message (the runtime leaves it out: `message` carries it).'],
  expected: ['string', 'The type the field takes, with its bound when a number breaks it ("int, count >= 1"); a "one of ..." list is left out by the runtime (`message` carries it).'],
  valid_range: ['string', 'What is accepted ("count >= 1", "< about 0.0500").'],
  reason: ['string', 'Why the value or the edit was refused.'],
  hint: ['string', 'What to do instead, often with an example command. Read it first. The runtime adds one to every failed reply (the same text as the CLI), and MeshforgeError carries one.'],
  name: ['string', 'The object name given.'],
  available: ['string[]', 'The object names that exist.'],
  object: ['string', 'The object the command acted on.'],
  face: ['number', 'The face id given.'],
  faces: ['number', 'Live faces of the object.'],
  face_slots: ['number', 'Face ids run 0..face_slots-1 (some may be deleted).'],
  vertex: ['number', 'The vertex id given.'],
  vertices: ['number', 'Live vertices of the object.'],
  vertex_slots: ['number', 'Vertex ids run 0..vertex_slots-1 (some may be deleted).'],
  edge: ['[number, number]', 'The two vertex ids given.'],
  needed: ['"faces" | "vertices"', 'The selection domain the command needs.'],
  current: ['"faces" | "vertices"', 'The domain of the current selection.'],
  op: ['string', 'The op at fault.'],
  estimated_faces: ['number', 'Faces the command would have made (predicted before allocating); with limit_kind "weights": vertices x deforming joints.'],
  limit: ['number', 'The limit it would break: faces (budget_exceeded), or checkpoint bytes or count (checkpoint_limit).'],
  limit_kind: ['"object" | "total" | "memory" | "count" | "weights"', '"object": max_faces for one object (session option maxFaces); "total": max_total_faces for all objects (maxTotalFaces); "weights": auto_weights / transfer_weights work (vertices x deforming joints); checkpoint_limit: "memory" (bytes) or "count" (checkpoints).'],
  would_hold: ['number', 'Bytes (limit_kind "memory") or checkpoints ("count") the store would hold with the new checkpoint.'],
  checkpoints: ['{ name: string; objects: number; bytes: number }[]', 'Existing checkpoints, largest first: drop one with drop_checkpoint.'],
  feature: ['string', 'The cargo feature the op needs.'],
  format: ['string', 'The file format being decoded.'],
  failures: ['{ object: string; problem: "floating" | "intersecting"; detail: string; fix?: Command | Command[] }[]', 'check_failed: one entry per failing object; detail says what to do, fix is a ready command (or batch) to run.'],
  failures_total: ['number', 'check_failed: how many failures there are, when `failures` holds only the first 100.'],
};

// Error codes the runtime wrapper itself uses (thrown as MeshforgeError or
// in a worker's rejection), besides the command API's own.
const RUNTIME_CODES = [
  ['not_initialized', 'a call before `await meshforge.init()` (thrown)'],
  ['init_failed', 'init() could not fetch or compile the .wasm (thrown; init() can be retried, or fall back to prebuilt .glb files)'],
  ['not_in_build', 'the call needs the full build (meshforge.js); this is the weights-only build (thrown)'],
  ['freed', 'a session used after free() (thrown); create a new one'],
  ['worker_error', 'the worker failed to start or crashed (e.g. a CSP that blocks blob: workers); use the main-thread API'],
  ['terminated', 'a worker call pending when terminate() was called'],
  ['not_supported', 'Worker is not available in this environment'],
  ['backend_unavailable', 'cloth(): the requested backend is not in this build or cannot run here (thrown); use backend "auto" or "cpu"'],
  ['busy', 'Cloth.report() while a step of a GPU cloth runs and no report was computed before it (thrown): await the step, then call it'],
  ['pose_refused', 'Cloth.setColliderTransform / setColliderPose: the backend refused a collider pose; thrown at the call when the pose applies directly, the next step() rejects when it was queued. MeshforgeError.collider is its index, .others the other colliders refused for the same step'],
];

// Error keys the runtime wrapper adds itself, with their codes.
const RUNTIME_ERROR_FIELDS = {
  collider: ['number', 'The collider whose pose the backend refused. On: pose_refused.'],
  others: ['{ collider: number; message: string }[]', 'Other colliders refused for the same step(), in call order (MeshforgeError.others has their errors). On: pose_refused.'],
};

function errorInfo(codes) {
  const on = new Map();
  for (const e of codes) for (const f of e.fields) (on.get(f) ?? on.set(f, []).get(f)).push(e.code);
  let t = '';
  for (const [f, list] of [...on].sort(([a], [b]) => Object.keys(ERROR_FIELDS).indexOf(a) - Object.keys(ERROR_FIELDS).indexOf(b))) {
    const def = ERROR_FIELDS[f];
    if (!def) throw new Error(`gen-dts: error field ${lit(f)} (on ${list.join(', ')}) has no ERROR_FIELDS entry`);
    const where = f === 'hint' ? '' : ` On: ${list.join(', ')}.`;
    t += `    /** ${def[1]}${where} */\n    ${ident(f)}?: ${def[0]};\n`;
  }
  // Keys only the runtime wrapper sets (not in the core schema).
  for (const [f, [ty, d]] of Object.entries(RUNTIME_ERROR_FIELDS)) t += `    /** ${d} */\n    ${ident(f)}?: ${ty};\n`;
  return t;
}

function render(s) {
  let t = '';
  // Commands.
  const names = [];
  for (const op of s.ops) {
    const n = `${pascal(op.op)}Command`;
    names.push(n);
    t += `  /** ${op.summary.replace(/\*\//g, '*\\/')}\n   *  @example ${JSON.stringify(op.example)} */\n`;
    t += `  export interface ${n} {\n    op: ${lit(op.op)};\n${fieldLines(op.fields, 2)}  }\n`;
  }
  t += `  /** Any command (the "op" field picks the variant). */\n  export type Command =\n${names.map((n) => `    | ${n}`).join('\n')};\n`;
  t += `  /** Every op name. */\n  export type OpName = Command['op'];\n`;
  // Modifiers.
  const mods = [];
  for (const m of s.modifier.types) {
    const n = `${pascal(m.type)}Modifier`;
    mods.push(n);
    t += `  /** ${m.summary} */\n  export interface ${n} {\n    type: ${lit(m.type)};\n    /** Run this modifier. Default true. */\n    enabled?: boolean;\n${fieldLines(m.fields, 2)}  }\n`;
  }
  t += `  /** A modifier object (see add_modifier). */\n  export type Modifier =\n${mods.map((n) => `    | ${n}`).join('\n')};\n`;
  t += `  /** Some keys of a modifier (set_modifier): its type's fields and "enabled". */\n  export type ModifierKeys = { enabled?: boolean; [key: string]: unknown };\n`;
  // Constraints.
  t += `  /** ${s.constraint.doc} */\n  export interface Constraint {\n${fieldLines(s.constraint.fields, 2)}  }\n`;
  // Selectors.
  const sels = [];
  for (const k of s.selector.exactly_one_of) {
    sels.push(`    /** ${k.doc} */\n    | { ${ident(k.key)}: ${tsType({ type: k.type, name: k.key }, 3)};${k.options.map((o) => ` ${ident(o.name)}?: ${tsType(o, 3)};`).join('')} }`);
  }
  t += `  /** The value of select's "select": exactly one key plus that key's options. */\n  export type Selector =\n${sels.join('\n')};\n`;
  const esels = [];
  for (const k of s.edge_selector.exactly_one_of) {
    const ty = k.key === 'edges' ? s.edge_selector.edges_rules.map(lit).join(' | ') : tsType({ type: k.type, name: k.key }, 3);
    esels.push(`    /** ${k.doc} */\n    | { ${ident(k.key)}: ${ty};${k.options.map((o) => ` ${ident(o.name)}?: ${tsType(o, 3)};`).join('')} }`);
  }
  t += `  /** Edges named by rule (bevel's "select"): exactly one key plus that key's options. */\n  export type EdgeSelector =\n${esels.join('\n')};\n`;
  const codes = [...s.error_codes.map((e) => [e.code, e.meaning]), ...RUNTIME_CODES.filter(([c]) => !s.error_codes.some((e) => e.code === c))];
  t += `  /** Error codes: replies' error.code, and MeshforgeError.code. */\n  export type ErrorCode =\n${codes.map(([c, m]) => `    /** ${m.replace(/\*\//g, '*\\/')} */\n    | ${lit(c)}`).join('\n')};\n`;
  return HEADER + API.replace('    //@@ERROR_FIELDS@@\n', errorInfo(s.error_codes)).replace('  //@@COMMANDS@@\n', t) + WEIGHTS;
}

const HEADER = `// meshforge browser runtime types. GENERATED by scripts/gen-dts.mjs from
// the command schema; edit the generator, not this file.
// SPDX-License-Identifier: MIT OR Apache-2.0
`;

const API = `declare module "meshforge" {
  export type Vec3 = [number, number, number];
  /** Bezier handle type of a curve point. */
  export type HandleType = 'auto' | 'vector' | 'aligned' | 'free';

  /** What init() resolves to. */
  export interface BuildInfo {
    /** The release (the folder in the URL), e.g. "0.7.1". */
    version: string;
    /** The meshforge crate version inside it, e.g. "0.7.1". */
    crateVersion: string;
    /** Cargo features compiled in. */
    features: string[];
    variant: "full" | "weights" | "cloth";
    /** Milliseconds init() took (fetch + compile + instantiate). */
    initMs: number;
  }

  /**
   * The error object of a failed reply (and MeshforgeError.error). Keys
   * besides code and message appear when they apply (see "On:"); hint is
   * on almost every error.
   */
  export interface CommandErrorInfo {
    code: ErrorCode | (string & {});
    /** What is wrong (in a batch: "command N (op) failed: ..."). */
    message: string;
    //@@ERROR_FIELDS@@
    [key: string]: unknown;
  }

  /** Reply to one command. \`result\` fields are listed in docs/command-api.md. */
  export type Reply =
    | { ok: true; result: CommandResult }
    | { ok: false; error: CommandErrorInfo };
  /** Reply to an array of commands (stops at the first failure). */
  export interface BatchReply {
    ok: boolean;
    results: CommandResult[];
    error?: CommandErrorInfo;
    failed_index?: number;
  }

  export interface CommandResult {
    op: string;
    object?: string;
    created_objects?: string[];
    deleted_objects?: string[];
    changed_objects?: string[];
    new_faces?: number[];
    new_vertices?: number[];
    deleted_faces?: number[];
    deleted_vertices?: number[];
    counts?: { vertices: number; edges: number; faces: number };
    selection?: { domain: "faces" | "vertices"; count: number; ids: number[]; truncated?: boolean };
    stats?: { tris: number; vertices: number; faces?: number; bbox?: BBox; cage_tris?: number; cage_vertices?: number; cage_faces?: number; cage_bbox?: BBox; glb_bytes?: number; line_segments?: number };
    history?: { undo: number; redo: number };
    warnings?: string[];
    renumbered?: boolean;
    /** sweep / pipe: face id ranges [first, count] by part. */
    face_groups?: { side: [number, number]; inner?: [number, number]; cap_start?: [number, number]; cap_end?: [number, number] };
    closed?: boolean;
    /** checkpoint, restore, list_checkpoints, drop_checkpoint: the checkpoint store after the command. */
    checkpoints?: { list: { name: string; objects: number; bytes: number }[]; bytes: number; memory_cap: number; max_checkpoints: number };
    /** create_skeleton, and auto_weights with inline joints: the new skeleton (tips: the <name>_end joints added). */
    skeleton?: { name: string; joints: number; tips?: string[] };
    /** auto_weights, transfer_weights: what was weighted (detail in full replies only). */
    skin?: { skeleton: string; objects: number; vertices: number; weighted: number; unweighted: number; max_influences: number; joints: number; joints_used: number; detail?: { dominant: { joint: string; vertices: number }[]; objects: { name: string; vertices: number; matched?: number; inpainted?: number }[]; fallback_used: boolean } };
    /** weights_normalize, weights_limit, weights_clean, weights_adjust, weights_mirror, weights_smooth, vertex_group_*: what changed (unmatched: vertices weights_mirror found no partner for); max_influences, unnormalized and unweighted describe the whole object's skin weights afterwards. */
    weights?: { group?: string; kind?: "joint" | "layer"; vertices: number; changed: number; removed: number; added: number; skipped?: number; capped?: number; unmatched?: number; max_influences?: number; unnormalized?: number; unweighted?: number };
    /** shrinkwrap: what moved (flipped: faces turned over; missed: project-mode vertices whose normal line missed). */
    fit?: { target: string; moved: number; max_displacement: number; flipped: number; flipped_faces?: number[]; missed?: number; degenerate?: number; self_intersections?: number };
    /** cloth_simulate: how the simulation went (strain: stretch past rest length, 0.01 = 1 %; penetrations: cloth vertices left inside a collider). */
    cloth?: { material: string; frames: number; seconds: number; at_rest: boolean; rest_frame?: number; rms_speed: number; max_strain: number; p95_strain: number; max_stretch: number; max_compression: number; worst_edges?: ClothEdgeStrain[]; crossings?: { before: number; after: number; new: number; before_pairs: Array<[number, number]>; after_pairs: Array<[number, number]>; complete: boolean }; pinned: number; penetrations: number; max_penetration?: number; target_distance?: { mean: number; p95: number; max: number }; colliders?: string[]; moving?: string[]; pins_bound?: number; pin_drift?: number };
    /** snap_to_surface: where the anchor landed, the surface normal there, the move and the turn. */
    snap?: { target: string; point: Vec3; normal: Vec3; translate: Vec3; rotation_deg: number };
    /** check_poke_through: garment vertices inside the body (deepest samples) and crossing triangle pairs. */
    poke_through?: { against: string; clean: boolean; vertices: number; inside: number; max_depth: number; samples?: { vertex: number; position: Vec3; depth: number }[]; crossings: number; crossing_points?: Vec3[]; complete?: false };
    /** place, align: the move (place adds gap_closed before sink, contact_points, embed_max, missed overhanging corners, rotation_deg). */
    placement?: { on: string[]; moved: Vec3; gap_closed?: number; sink?: number; contact_points?: Vec3[]; embed_max?: number; missed?: number; rotation_deg?: number };
    /** check_contacts: pair counts, floating objects with the gap to close and a fix, and (full replies) the pairs. */
    contacts?: { objects: number; ground: string; tolerance: number; contact: number; intersecting: number; gap: number; floating?: { object: string; gap?: number; below?: string; weak?: string[]; group?: string; fix?: Command | Command[] }[]; pairs?: { a: string; b: string; kind: "contact" | "intersecting" | "gap"; distance: number; support?: number; spread?: number }[] };
    /** pose: the object's pose now (rotations in Euler degrees; bbox posed, bind_bbox at rest). */
    pose?: { skeleton: string; rotations: Record<string, Vec3>; bbox?: BBox; bind_bbox?: BBox; max_offset: number; volume?: number; closed: boolean; objects?: string[] };
    /** shape_key_add, shape_key_set, shape_key_apply, shape_key_remove, shape_key_mirror: the object's shape keys now (mirrored / unmatched from shape_key_mirror). */
    shape_keys?: { keys: { name: string; value: number; relative_to?: string; slider: [number, number]; mute?: true; max_offset: number; moved_vertices: number }[]; blend_max_offset: number; mirrored?: number; unmatched?: number };
    /** keyframe, sample_action, delete_action, import_gltf: the action (time and posed from sample_action; actions lists every action). */
    action?: { name: string; fps: number; duration: number; channels: number; keys: number; targets: string[]; time?: number; posed?: string[]; actions: string[] };
    /** constraint_add, constraint_set, constraint_remove, query of an object: its rig constraints (order: names as they run; joints: world positions now; distance: what an ik misses its target by). */
    constraints?: { skeleton: string; list: { name: string; joint: string; constraint: Constraint; distance?: number; iterations?: number }[]; order: string[]; joints: Record<string, Vec3>; objects?: string[] };
    /** convex_hull: what the hull is made of (triangles before join_triangles, faces after). */
    hull?: { object: string; hull_vertices: number; triangles: number; faces: number; interior_points: number };
    /** hair_stroke: strands inside the brush, added and removed. */
    stroke?: { touched: number; added: number; removed: number };
    /** hair_generate, hair_interpolate, query of a hair object: the hair object's summary (length [min, mean, max], radius [root, tip]). */
    hair?: { kind: "guides" | "children"; strands: number; points: number; points_per_strand?: number; surface?: string; guides?: string; length: [number, number, number]; radius: [number, number]; colored: boolean };
    /** animal: triangles of the animal and of far_object, clips as the session names them (a file with one animal names them idle and walk), and the ground speed the walk is made for (null once the walk is changed or gone). */
    creature?: { roles_version: string; species: string; spec_version: number; seed: number; skeleton: string; far_object: string; triangles: number; far_triangles: number; materials: number; texture_px: number; height_m: number; clips: string[]; walk_speed_mps: number | null };
    /** hair_cards: the level objects (finest first) with cards and triangles per level; with bake, the material and the baked images. */
    hair_cards?: { strands: number; skipped: number; objects: string[]; cards: number[]; triangles: number[]; atlas_grid: [number, number]; material?: string; images?: string[] };
    /** hair_fur: the shells object (and the fins object), the layers' alpha cutoffs, triangles [shells, fins], the materials (one per layer, then the fins') and the two textures. */
    hair_fur?: { objects: string[]; layers: number; cutoffs: number[]; triangles: [number, number]; materials: string[]; images: string[] };
    [key: string]: unknown;
  }
  export interface BBox { min: Vec3; max: Vec3; center: Vec3; size: Vec3 }

  /** Unknown keys, and values that are not whole numbers in range, throw MeshforgeError invalid_argument. */
  export interface SessionOptions {
    /** Largest face count one object may reach (default 200000; 1..16777216). */
    maxFaces?: number;
    /** Largest face count of all objects together (default 1000000; 1..67108864). */
    maxTotalFaces?: number;
  }

  export interface MeshDataOptions {
    /** "object" (default: the object's own shading, as export_glb writes it; auto smooth at angleDeg without shading), "auto" (hard edges over angleDeg), "flat", "smooth", "keep". */
    normals?: "object" | "auto" | "flat" | "smooth" | "keep";
    /** Auto-smooth angle in degrees (0..=180, default 30). */
    angleDeg?: number;
    /** Ignore the modifier stack (the mesh that face ids refer to). Default false. */
    cage?: boolean;
  }

  export interface MaterialData {
    name: string;
    /** Linear RGBA. */
    color: [number, number, number, number];
    metallic: number;
    roughness: number;
    /** The whole glTF 2.0 material as exportGlb writes it (textures, alphaMode, doubleSided, emissiveFactor, extensions, ...); a texture's index is one of MeshData.textures. */
    gltf: Record<string, any>;
  }

  /** An image file of a material. Its bytes are copied out of wasm once and shared by later meshData() calls: do not change or transfer them. */
  export interface ImageFile {
    /** Equal keys are equal files. */
    key: string;
    name: string;
    mimeType: string | null;
    /** The PNG, JPEG or WebP file; null for an image referenced by uri. */
    bytes: Uint8Array | null;
    uri: string | null;
  }

  /** Indexed triangles, ready for a THREE.BufferGeometry. */
  export interface MeshData {
    positions: Float32Array;
    normals: Float32Array;
    uvs: Float32Array | null;
    /** UV sets 1, 2, ... (glTF TEXCOORD_1, ...), usually none. */
    extraUvs: Float32Array[];
    /** Vertex colours, linear RGBA (glTF COLOR_0: they multiply the material's colour). */
    colors: Float32Array | null;
    /** Tangents x, y, z, w, when the export writes them. */
    tangents: Float32Array | null;
    indices: Uint32Array;
    /** meshforge face id per triangle (index into it with a raycast's faceIndex). */
    triFaces: Uint32Array;
    /** start/count in index entries; material indexes \`materials\`. */
    groups: Array<{ start: number; count: number; material: number }>;
    materials: MaterialData[];
    /** An index into images, and a glTF sampler. */
    textures: Array<{ image: number; sampler: { magFilter?: number; minFilter?: number; wrapS?: number; wrapT?: number } }>;
    images: ImageFile[];
  }

  export interface ExportOptions {
    normals?: "object" | "auto" | "flat" | "smooth" | "keep";
    angleDeg?: number;
    applyModifiers?: boolean;
    /** Also export objects hidden with set_visibility (default false). */
    includeHidden?: boolean;
  }

  export interface Session {
    /** Runs a command (or a batch: one undo step; or JSON text). Never throws on a bad command: read \`ok\`. Throws \`freed\` after free(). */
    apply(cmd: Command | string): Reply;
    apply(cmds: Command[]): BatchReply;
    undo(steps?: number): Reply;
    redo(steps?: number): Reply;
    /** Object names in creation order. */
    objects(): string[];
    history(): { undo: number; redo: number };
    limits(): { maxFaces: number; maxTotalFaces: number; totalFaces: number };
    selection(name: string): { domain: "faces" | "vertices"; ids: Uint32Array } | null;
    /** Throws MeshforgeError: unknown_object if there is no such object, invalid_argument on a bad option. */
    meshData(name: string, opts?: MeshDataOptions): MeshData;
    /** Binary glTF of the named objects (default: every object not hidden with set_visibility). Throws MeshforgeError on failure. */
    exportGlb(names?: string | string[], opts?: ExportOptions): Uint8Array;
    /** Frees the session's wasm memory. */
    free(): void;
  }

  /** Same as Session, every method async (runs in the worker). */
  export interface WorkerSession {
    apply(cmd: Command | string): Promise<Reply>;
    apply(cmds: Command[]): Promise<BatchReply>;
    undo(steps?: number): Promise<Reply>;
    redo(steps?: number): Promise<Reply>;
    objects(): Promise<string[]>;
    history(): Promise<{ undo: number; redo: number }>;
    limits(): Promise<{ maxFaces: number; maxTotalFaces: number; totalFaces: number }>;
    selection(name: string): Promise<{ domain: "faces" | "vertices"; ids: Uint32Array } | null>;
    meshData(name: string, opts?: MeshDataOptions): Promise<MeshData>;
    exportGlb(names?: string | string[], opts?: ExportOptions): Promise<Uint8Array>;
    free(): Promise<void>;
  }

  /** Reply of the glb calls: the JSON report plus the result glb (null on error). */
  export type GlbReply =
    | ({ ok: true; glb: Uint8Array } & Record<string, unknown>)
    | { ok: false; glb: null; error: CommandErrorInfo };

  export interface AutoWeightsOptions { [key: string]: unknown }
  export interface TransferWeightsOptions { [key: string]: unknown }
  export interface DecimateOptions { [key: string]: unknown }

  export interface ToThreeOptions {
    /** Update this mesh in place (its old geometry and materials are disposed; textures the new ones share stay loaded). */
    mesh?: any;
    /** Extra material parameters for every material (e.g. {flatShading: true}). They win over the object's own: {map: null, vertexColors: false} draws plain colours. */
    material?: Record<string, unknown>;
  }

  /** What texturesReady() resolves to. */
  export interface TexturesState {
    /** Texture uses on the mesh's materials. */
    loaded: number;
    failed: Array<{ material: string; image: string; error: Error }>;
  }

  export interface WorkerApi {
    info: BuildInfo;
    session(opts?: SessionOptions): Promise<WorkerSession>;
    autoWeights(body: Uint8Array | ArrayBuffer, skeleton: Uint8Array | ArrayBuffer, opts?: AutoWeightsOptions): Promise<GlbReply>;
    transferWeights(source: Uint8Array | ArrayBuffer, target: Uint8Array | ArrayBuffer, opts?: TransferWeightsOptions): Promise<GlbReply>;
    decimate(glb: Uint8Array | ArrayBuffer, opts?: DecimateOptions): Promise<GlbReply>;
    schema(): Promise<any>;
    toThree: typeof toThree;
    texturesReady: typeof texturesReady;
    terminate(): void;
  }

  export class MeshforgeError extends Error {
    code: ErrorCode | (string & {});
    error: CommandErrorInfo;
    /** pose_refused: the index of the collider whose pose the backend refused. */
    collider?: number;
    /** pose_refused: the other colliders refused for the same step(), in call order. */
    others?: { collider: number; error: MeshforgeError }[];
  }

  /** The release version, e.g. "0.7.1" (null in a source checkout). */
  export const version: string | null;

  /** Loads the .wasm next to this module (or from \`src\`). Idempotent; rejects with MeshforgeError init_failed and can be retried. */
  export function init(src?: string | URL | BufferSource | WebAssembly.Module): Promise<BuildInfo>;
  export function session(opts?: SessionOptions): Session;
  export function autoWeights(body: Uint8Array | ArrayBuffer, skeleton: Uint8Array | ArrayBuffer, opts?: AutoWeightsOptions): GlbReply;
  export function transferWeights(source: Uint8Array | ArrayBuffer, target: Uint8Array | ArrayBuffer, opts?: TransferWeightsOptions): GlbReply;
  export function decimate(glb: Uint8Array | ArrayBuffer, opts?: DecimateOptions): GlbReply;
  /** The command schema (\`meshforge ops --all\`). */
  export function schema(): any;
  /** Bytes of wasm memory held: it grows and never shrinks; memory of freed sessions is reused. */
  export function memoryBytes(): number;
  /** THREE.Mesh from meshData() (pass your THREE namespace), drawn as the exported glb: textures, cut-outs, vertex colours, double-sidedness. Returns at once; textures appear when decoded (texturesReady). Throws invalid_argument without THREE or meshData. */
  export function toThree(THREE: any, data: MeshData, opts?: ToThreeOptions): any;
  /** Resolves when the textures of a mesh made by toThree() are decoded and on its materials. Never rejects. Await it before you clone the mesh's materials: a clone made earlier gets no textures, except the base colour picture of a cut-out or see-through material. */
  export function texturesReady(mesh: any): Promise<TexturesState>;
  /** The same API in a module Worker, every call async. */
  export function worker(opts?: { wasmUrl?: string | URL }): Promise<WorkerApi>;
  /** Alias of worker(). */
  export function createWorker(opts?: { wasmUrl?: string | URL }): Promise<WorkerApi>;

  /** A mesh as flat arrays: x,y,z per vertex and vertex ids per face. */
  export interface ClothMeshInput {
    positions: Float32Array | number[];
    /** Triangles (3 ids each), or polygons of faceSizes corners each. */
    indices: Uint32Array | number[];
    /** Corners per face (quads get shear springs across both diagonals). Leave out for triangles. */
    faceSizes?: Uint32Array | number[];
  }
  /** A collider: a closed surface as triangles (3 vertex ids each; no faceSizes). */
  export interface ClothColliderInput {
    positions: Float32Array | number[];
    indices: Uint32Array | number[];
  }
  /** Pinned vertices: held in place, or bound to a collider's surface (a collar on a mannequin) and carried by it. */
  export interface ClothPins {
    vertices: Uint32Array | number[];
    /** Index into colliders; leave out to hold the pins where they are. */
    collider?: number;
  }
  /** twill, twill_structured and felt are stiff hat and cap fabrics: they also turn shape matching on (shapeStiffness). */
  export type ClothPreset = "cotton" | "silk" | "denim" | "leather" | "rubber" | "wool" | "jersey" | "twill" | "twill_structured" | "felt";
  /**
   * A cloth's rest apart from its start shape (as cloth_simulate's
   * rest_from_pattern / rest_object / rest_bend / seam_bend_deg /
   * bend_model_from). Adds about 0.5 KiB per vertex to the memory budget.
   */
  export interface ClothRest {
    /** The flat sewing pattern: u, v (m) per corner of every triangle of mesh.indices (6 per triangle; Garment.pattern). Every edge rests at its length in its panel (a seam edge at the mean of its two sides). Triangle meshes only. */
    pattern?: Float32Array | number[];
    /** A rest shape of the same mesh, x, y, z per vertex: its lengths and, by default, its angles (with pattern, only its angles: so with pattern and bend "flat" or "start" they are not used, as in cloth_simulate). */
    positions?: Float32Array | number[];
    /** The rest angles: "flat" (cut cloth), "start" (the start shape's) or "rest" (positions'). Default "rest" with positions, else "flat" with pattern, else "start". */
    bend?: "flat" | "start" | "rest";
    /** With pattern: the seams' rest angle in degrees (-180..180), positive convex seen from the side the faces face. Default: as bend. */
    seamBendDeg?: number;
    /** Which angle picks each hinge's bending model: "target" (its rest angle; default) or "start" (isometric only where the start is flat too). Refused when the rest angles are the start's and no seamBendDeg is given. */
    bendModelFrom?: "target" | "start";
  }
  /**
   * cloth() options. Units: metres, kilograms, seconds; Y up. A preset sets
   * density, stretch, shear, bend and damping; fields given override it.
   * Unknown keys throw MeshforgeError invalid_argument.
   */
  export interface ClothOptions {
    /** The garment (welded: seams share vertices). Positions keep this vertex order. */
    mesh: ClothMeshInput;
    /** Closed surfaces the cloth rests on (a mannequin), triangles; each can move (setColliderTransform / setColliderPose). */
    colliders?: ClothColliderInput[];
    pins?: ClothPins[];
    preset?: ClothPreset;
    /** kg/m². */
    density?: number;
    /** Membrane stiffness, N/m. */
    stretch?: number;
    /** Shear stiffness of quad diagonals, N/m. */
    shear?: number;
    /** Bending stiffness, N·m. */
    bend?: number;
    /** Velocity damping, 1/s. */
    damping?: number;
    /** Distance kept from colliders, m. Default 0.005. Stiff cloth (shapeStiffness, no selfCollision) rests between half and the whole of it from a collider. */
    thickness?: number;
    /** Coulomb friction against colliders. Default 0.5. */
    friction?: number;
    /** Simulated frames per second. Default 24. */
    fps?: number;
    /** Substeps per frame (1..256). Default 32; the cost per frame grows with it. */
    substeps?: number;
    stretchIterations?: number;
    /** m/s². Default [0, -9.81, 0]. */
    gravity?: Vec3;
    /** Opt-in self-collision (costs time). Default false. */
    selfCollision?: boolean;
    /**
     * Which pairs self-collision leaves out. "rings" (default): triangles
     * within four links of a vertex, so a crease folding one to three edges
     * onto itself can pass through. "rest": only triangles nearer than the
     * contact distance at rest along the cloth, so creases are held apart
     * (more candidate pairs: slower; at most 64 a vertex, the nearest, so
     * where more are in reach a layer can still pass through). CPU only.
     */
    selfExclusion?: 'rings' | 'rest';
    attachments?: boolean;
    attachmentSlack?: number;
    /** Constraint iterations per substep (1..64). Default 1; more holds stiff cloth at fewer substeps. CPU only. */
    solverIterations?: number;
    /**
     * Shape matching (1/s², 0 = off): the cloth holds its modelled shape (a
     * cap's crown, a hat's brim) at few substeps. One number for every
     * vertex, or one per vertex. The stiff presets set it (twill 3e4,
     * twill_structured and felt 1e5) unless given. Touching cloth rests
     * between half and the whole thickness from a collider. With
     * selfCollision the strain where it touches grows on finer meshes. CPU
     * only.
     */
    shapeStiffness?: number | Float32Array | number[];
    /** Smallest shape-matching cluster radius, m (default a tenth of the square root of the stiff area; at least one mean edge). */
    shapeRadius?: number;
    /** Cluster sizes, each 3x the last (1..4, default 3). */
    shapeLevels?: number;
    /** Bending stiffness scale per vertex (a structured front panel: 300). */
    bendScale?: Float32Array | number[];
    /** Stretch and shear stiffness scale per vertex. */
    stretchScale?: Float32Array | number[];
    /** The cloth's rest apart from the shape it starts in (lengths, areas and rest angles); checked when the cloth is made. */
    rest?: ClothRest;
    /**
     * Which solver runs it: "auto" (default: the best available), "cpu"
     * (the wasm solver) or "gpu" (when a GPU backend is registered and can
     * run here; otherwise throws backend_unavailable). Cloth.backend says
     * which one ran; Cloth.fallback says why "auto" passed others over.
     * "auto" tries only "gpu" among registered backends; another name runs
     * only when asked for.
     */
    backend?: "auto" | "cpu" | "gpu" | (string & {});
  }
  /** What Cloth.step() resolves to. */
  export interface ClothStepInfo {
    frames: number;
    /** Frames simulated so far. */
    frame: number;
    /** Wall-clock milliseconds of this step (all its frames). */
    ms: number;
    backend: string;
  }
  /** A cloth edge against its rest length: vertices a, b; strain = length / rest - 1 (positive stretched, negative compressed). */
  export interface ClothEdgeStrain {
    a: number;
    b: number;
    rest: number;
    length: number;
    strain: number;
  }
  /** Cloth.report(opts): what to list beyond the fixed fields. */
  export interface ClothReportOptions {
    /** Worst edges to list, 0..1024 (8 shows where it stretches most). Default 0. */
    worstEdges?: number;
    /** Check the cloth for crossing triangle pairs now (report.crossings; coplanar overlap is not counted). About 13 ms on a 6k-vertex shirt in wasm. Default false. */
    crossings?: boolean;
    /** Most triangle pairs that check tests, 1..16777216 (report.crossings.complete is false if it stops there; it visits at most 4 times that many box overlaps). Default 1048576: at most about 80 ms on the worst layouts (every box overlapping most others). */
    crossingTests?: number;
  }
  /** Cloth.report(): the simulation so far. */
  export interface ClothReport {
    backend: string;
    preset: string;
    frames: number;
    seconds: number;
    at_rest: boolean;
    rest_frame: number | null;
    rms_speed: number;
    max_speed: number;
    max_strain: number;
    p95_strain: number;
    /** Largest positive edge strain (length / rest - 1; 0 if no edge is longer than at rest). */
    max_stretch: number;
    /** Most negative edge strain (0 if no edge is shorter than at rest). */
    max_compression: number;
    /** The edges furthest from their rest length (report({worstEdges: n}); empty unless asked), largest |strain| first. */
    worst_edges: ClothEdgeStrain[];
    /** report({crossings: true}) only: triangle pairs (of indices: triangle t is indices[3t..3t+3]) passing through each other now; triangles sharing an edge are not tested, coplanar overlap is not counted; the first 16 pairs, sorted; complete false if the scan stopped at its cap (crossingTests, default 1,048,576 tested pairs; count is then a lower bound). */
    crossings?: { count: number; pairs: Array<[number, number]>; complete: boolean };
    pinned: number;
    pins_bound: number;
    pin_drift: number;
    penetrations: number;
    max_penetration: number;
    /** Frames where a collider moved more than an eighth of its thickness in a substep (cloth may pass through; raise substeps). */
    fast_collider_frames: number;
    vertices: number;
    substeps: number;
    fps: number;
    threads: number;
    /** Shape-matching clusters (0 without shape matching or before the first step). */
    shape_clusters: number;
    /** Shape-matching warnings (no cluster formed, options that do nothing, capped memberships). */
    warnings: string[];
    /** Backends passed over before this one, and why (empty when the first choice ran); a backend that handed the cloth to the CPU mid-run is the last entry. */
    fallback: ClothFallback[];
    /** GPU cloth after it handed the cloth to the CPU: where and why ("frame N: ..."); backend is then "cpu (gpu failed)". */
    gpu_failure?: string;
    /** GPU cloth that can no longer step (the CPU could not finish the frame the GPU began): why. Steps and pose setters then throw. */
    dead?: string;
    [key: string]: unknown;
  }
  /** A backend "auto" could not use. */
  export interface ClothFallback {
    backend: string;
    /** The factory's error message, or that it returned null; for a mid-run hand-over, "frame N: ..." (and midRun is true). */
    reason: string;
    /** The backend ran this cloth, then failed mid-run and handed it to the CPU. */
    midRun?: boolean;
  }
  /**
   * A cloth simulation stepped frame by frame. positions and normals are
   * Float32Array views (x,y,z per vertex, the input's order), valid until
   * the next step: set them into a THREE.BufferAttribute each frame
   * (attr.array.set(cloth.positions); attr.needsUpdate = true).
   */
  export interface Cloth {
    /** The backend that runs it now: "cpu", "gpu", or "cpu (gpu failed)" once a GPU failure handed it to the CPU (read live). */
    readonly backend: string;
    readonly vertexCount: number;
    /** Render triangles: 3 vertex ids each (polygons fanned). */
    readonly indices: Uint32Array;
    readonly frame: number;
    readonly positions: Float32Array;
    readonly normals: Float32Array;
    /** Wall-clock ms of the last step(). */
    readonly lastStepMs: number;
    /** Backends "auto" passed over before this one, and why; plus, once a backend hands the cloth to the CPU mid-run, an entry for it (midRun: true). */
    readonly fallback: ClothFallback[];
    /**
     * Collider pose at the end of the next step(): its rest positions moved
     * by an affine column-major 4x4 (THREE.Matrix4.elements). Applies in
     * call order with step(): set(m1); step(); set(m2); step() reaches m1,
     * then m2. Throws invalid_argument at the call for a bad matrix. If the
     * backend refuses the pose: pose_refused, thrown at the call when it
     * applies directly (no step queued or running), or the next step()
     * rejects with it when it was queued. If the backend can no longer step
     * (report().dead), this and step() throw op_failed with why; poses
     * queued before that are dropped, not pose_refused.
     */
    setColliderTransform(index: number, matrix: ArrayLike<number>): void;
    /** Collider pose at the end of the next step(): x,y,z per collider vertex (in call order with step(), and checked and refused as setColliderTransform). */
    setColliderPose(index: number, positions: Float32Array | number[]): void;
    /**
     * Simulates frames (default 1, at most 100000), colliders moving
     * linearly to their new pose; onFrame runs after each frame. Calls run
     * one after another: a step() made while one is in flight waits for it.
     * Rejects with "freed" if the cloth is freed meanwhile, or with
     * pose_refused if the backend refused a queued collider pose
     * (MeshforgeError.collider, .others; the other poses still apply).
     * frames and onFrame are checked first: a bad call keeps the refusal
     * for the next step(). A call that would do more than cloth_simulate's
     * work budget (vertices x colliders and shape levels x substeps x
     * solverIterations x frames, about 2.7e8) is refused, with or without
     * onFrame and before any frame runs, with invalid_argument, field
     * "frames": step fewer frames per call. It too keeps a queued pose
     * refusal for the next step(). If the backend can no longer step
     * (report().dead), this and setColliderTransform throw op_failed with
     * why; poses queued before that are dropped, not pose_refused.
     */
    step(frames?: number, onFrame?: (frame: number, cloth: Cloth) => void): Promise<ClothStepInfo>;
    report(opts?: ClothReportOptions): ClothReport;
    /**
     * Untangles the cloth where it passes through itself: crossing regions
     * are pulled apart, smoothed and drawn back towards their rest lengths,
     * then pushed out of the colliders; pins never move, and a run that
     * gains nothing changes nothing. Runs after the steps called before it.
     * Unknown options, bad values and a run past the work budget (field
     * maxRounds) reject with invalid_argument, and so does a cloth whose
     * untangle copies and scans would pass the cloth memory cap (field
     * mesh); a backend other than the CPU rejects with op_failed.
     */
    untangle(opts?: ClothUntangleOptions): Promise<ClothUntangleReport>;
    memoryBytes(): number;
    free(): void;
  }
  /** Cloth.untangle(opts): every field optional. */
  export interface ClothUntangleOptions {
    /** Rounds of scan, separate, smooth and restore (0..1000). Default 40. */
    maxRounds?: number;
    /** Smoothing passes a round (0..64). Default 4. */
    smooth?: number;
    /** Passes back towards the rest lengths a round (0..64). Default 8. */
    restore?: number;
    /** Push each piercing edge's nearer end back across. Default true. */
    separate?: boolean;
    /** Rings the region may grow by when a round gains nothing (0..16). Default 4. */
    maxGrow?: number;
    /** Triangle pairs a scan may test per triangle (at least 1). Default 64. */
    testsPerTriangle?: number;
    /** Distance kept from colliders, m (0..1; 0: the cloth's thickness). Default 0. */
    clearance?: number;
  }
  /** Crossing triangle pairs before and after (a count is a lower bound when its complete is false). */
  export interface ClothUntangleReport { before: number; before_complete: boolean; after: number; complete: boolean; rounds: number; moved: number; max_move: number }
  /** A cloth backend's engine (registerClothBackend); see web/runtime/meshforge-cloth-core.js. */
  export interface ClothEngineLike {
    /** May change (a getter): e.g. "cpu (gpu failed)" after a mid-run hand-over. */
    readonly backend: string;
    /** Set once the backend handed the cloth to the CPU mid-run (Cloth.fallback shows it). */
    readonly fellBack?: { backend: string; reason: string } | null;
    /** Set once the cloth can no longer step: why. Cloth then refuses steps and poses with it (op_failed). */
    readonly dead?: string | null;
    vertexCount: number;
    indices: Uint32Array;
    readonly frame: number;
    readonly positions: Float32Array;
    readonly normals: Float32Array;
    /** The matrix is the caller's array, which it may change after the call: copy what you keep. */
    setColliderTransform(index: number, matrix: Float32Array): void;
    /** The positions are the caller's array, which it may change after the call: copy what you keep. */
    setColliderPose(index: number, positions: Float32Array): void;
    /** Run frames of a motion that reaches the set poses span frames after they were set. */
    advance(frames: number, span: number): void | Promise<void>;
    /** Throws (field "frames") if one step() of this many frames would pass the work budget; step() calls it once per call. */
    checkWork?(frames: number): void;
    /** Most frames one step() may run (default 100000). */
    maxFrames?: number;
    /** opts: checked (worstEdges, crossings and crossingTests all set), or undefined for the default report. */
    report(opts?: { worstEdges: number; crossings: boolean; crossingTests: number }): ClothReport;
    /** Optional (Cloth.untangle refuses without it): opts with the engine's snake_case keys. */
    untangle?(opts: Record<string, number | boolean>): ClothUntangleReport;
    memoryBytes(): number;
    free(): void;
  }
  export interface ClothPresetInfo { name: ClothPreset; density: number; stretch: number; shear: number; bend: number; damping: number; /** The stiff presets only. */ shape_stiffness?: number }

  /**
   * A cloth simulation (full and cloth-only builds; the weights-only build throws not_in_build).
   * A cloth whose estimated memory (cloth_simulate's estimate: about 0.8 KiB a vertex, up to 1.5 KiB
   * more per shape level, 448 bytes a collider triangle) passes 1 GiB is refused with
   * invalid_argument naming mesh, shapeLevels or colliders.
   */
  export function cloth(opts: ClothOptions): Promise<Cloth>;
  /**
   * Adds a cloth backend: factory returns (or resolves) an engine, or null
   * when it cannot run here, or throws; "auto" then falls back and records
   * why (Cloth.fallback). "auto" tries only "gpu" among registered names.
   */
  export function registerClothBackend(
    name: string,
    factory: (opts: { mesh: ClothMeshInput; colliders: ClothColliderInput[]; pins: ClothPins[]; backend: string; solver: Record<string, unknown> }, ctx: { glue: any; memory: WebAssembly.Memory }) => ClothEngineLike | null | Promise<ClothEngineLike | null>,
  ): void;
  /** Registered cloth backends, then "cpu" (which "auto" ends with). */
  export function clothBackends(): string[];
  export function clothPresets(): ClothPresetInfo[];

  /**
   * garment() options: a T-shirt sewn from a pattern (front, back, two
   * set-in sleeves; smooth outlines, welded seams) around a form. Sizes in
   * metres; defaults fit the built-in dress form. Unknown keys throw
   * MeshforgeError invalid_argument.
   */
  export interface GarmentOptions {
    kind?: "tshirt";
    /** About this many vertices (500..200000). Default 6000. */
    targetVertices?: number;
    /** Chest circumference. Default 1.04. */
    chest?: number;
    /** Shoulder beside the neck to the hem. Default 0.54. */
    length?: number;
    /** Top of the sleeve cap to the cuff. Default 0.17. */
    sleeveLength?: number;
    /** Sleeve opening circumference. Default 0.32. */
    cuff?: number;
    neckWidth?: number;
    neckDepth?: number;
    backNeckDepth?: number;
    shoulderWidth?: number;
    shoulderDrop?: number;
    armholeDepth?: number;
    capHeight?: number;
    /** Waist shaping: "boxy" (straight side seams; default), "regular" (each side seam up to 1.5 cm in at the form's narrowest section) or "slim" (up to 3 cm); less where the form leaves no room or the shirt is short (report.waist_inset says how far, with a warning when less than asked). */
    fit?: "boxy" | "regular" | "slim";
    /** Width of the neck band and hems a renderer draws (0..0.08), echoed as report.band; the mesh does not change with it. Default 0.018. */
    band?: number;
    /** The form to fit around (closed triangles, Y up, facing +Z, centred on the Y axis). Default: the built-in dress form with its arm stubs. Every piece of the form collides (vertices at the same position are welded first; at most 64 pieces). The piece with the biggest bounding box is the torso. A piece is an arm when it has at least 16 vertices, is at least 6 cm across, sits at least 5 cm off the centre line, points more sideways than down (away from the torso), and starts within 6 cm of the torso at armhole height; each sleeve follows its side's arm (its long axis, kept within 20 degrees up, 45 down and 45 forward or back; a piece with no clear long axis gives 40 degrees down), else starts 40 degrees down. Two arms on one side are refused (form), naming them. */
    form?: GarmentFormInput;
  }
  /** A form for garment(): triangles only (three indices each). */
  export interface GarmentFormInput {
    positions: Float32Array | ArrayLike<number>;
    indices: Uint32Array | ArrayLike<number>;
  }
  /** Per panel vertex (panels unwelded): what a renderer needs for hems and bands. */
  export interface GarmentRender {
    /** The welded (simulated) vertex each render vertex follows. */
    source: Uint32Array;
    /** Pattern coordinates in metres, u,v per render vertex. */
    uv: Float32Array;
    /** Distance in the pattern to the nearest finished edge (m). */
    edgeDistance: Float32Array;
    /** That edge: 1 neckline, 2 hem, 3 cuff. */
    edgeKind: Uint8Array;
    /** Arc length along that edge (m). */
    edgeAlong: Float32Array;
    /** Triangles over the render vertices, in the order of Garment.indices. */
    indices: Uint32Array;
  }
  export interface GarmentReport {
    vertices: number;
    triangles: number;
    pins: number;
    /** Triangle size in the pattern (m). */
    spacing: number;
    /** Largest |length / pattern length - 1| of the coarse placement, before it is relaxed (diagnostic). */
    placed_strain: number;
    /** Largest |length / pattern length - 1| of the shirt returned (0.04 = 4 %). */
    max_strain: number;
    /** Its 95th percentile. */
    p95_strain: number;
    panels: string[];
    /** How far each side seam comes in at the waist (m): fit's inset (regular 0.015, slim 0.03), less on a short shirt or a form with no room (then a warning says so); 0 for boxy. */
    waist_inset: number;
    /** Triangle pairs of the shirt passing through each other as returned: 0 normally (sharp folds are opened after each relaxation); a warning otherwise. */
    crossings: number;
    /** Present (false) only when the crossing scan stopped at its cap (64 triangle-pair tests per triangle): crossings is then a lower bound, with a warning. */
    crossings_complete?: false;
    /** The neckline's length over its pattern length: a rib band, exempt from the 1 % size bar (about 1.15 on the built-in form by default; about 1.06 at neck_width 0.25, neck_depth 0.03); a warning over 1.2. */
    neck_stretch: number;
    /** The band option (m), for the renderer. */
    band: number;
    /** Things worth knowing, e.g. a shirt that starts strained (p95_strain over 0.1: the sizes do not suit the form), or a fit that came in less than asked. */
    warnings: string[];
  }
  /** A garment ready for cloth(): mesh: {positions, indices}, pins: [{vertices: pins, collider: 0}]. */
  export interface Garment {
    kind: "tshirt";
    positions: Float32Array;
    indices: Uint32Array;
    /** Shoulder-seam vertices to bind to the form. */
    pins: Uint32Array;
    /** The flat pattern, u, v (m) per triangle corner in the order of indices: cloth({..., rest: {pattern}}) rests the shirt at its cut lengths. */
    pattern: Float32Array;
    render: GarmentRender;
    report: GarmentReport;
  }
  /** A garment sewn from a pattern around a form (full and cloth-only builds; the weights-only build throws not_in_build). */
  export function garment(opts?: GarmentOptions): Garment;

  const meshforge: {
    init: typeof init;
    session: typeof session;
    cloth: typeof cloth;
    registerClothBackend: typeof registerClothBackend;
    clothBackends: typeof clothBackends;
    clothPresets: typeof clothPresets;
    garment: typeof garment;
    autoWeights: typeof autoWeights;
    transferWeights: typeof transferWeights;
    decimate: typeof decimate;
    schema: typeof schema;
    memoryBytes: typeof memoryBytes;
    toThree: typeof toThree;
    texturesReady: typeof texturesReady;
    worker: typeof worker;
    createWorker: typeof createWorker;
    readonly info: BuildInfo | null;
    readonly version: string | null;
    MeshforgeError: typeof MeshforgeError;
  };
  export default meshforge;

  //@@COMMANDS@@
}
`;

const WEIGHTS = `
/** The weights-only build: same API, modelling calls throw not_in_build. */
declare module "meshforge-weights" {
  export * from "meshforge";
  import meshforge from "meshforge";
  export default meshforge;
}

/** The cloth-only build: cloth(), garment(), presets and backends. */
declare module "meshforge-cloth" {
  export type {
    BuildInfo, ErrorCode, Vec3, Cloth, ClothOptions, ClothMeshInput, ClothColliderInput, ClothPins, ClothPreset, ClothRest,
    ClothStepInfo, ClothReport, ClothReportOptions, ClothEdgeStrain, ClothFallback, ClothEngineLike, ClothPresetInfo,
    GarmentOptions, GarmentFormInput, GarmentRender, GarmentReport, Garment,
  } from "meshforge";
  export { init, cloth, garment, registerClothBackend, clothBackends, clothPresets, version, MeshforgeError } from "meshforge";
  import { init, cloth, garment, registerClothBackend, clothBackends, clothPresets, MeshforgeError, BuildInfo } from "meshforge";
  const meshforge: {
    init: typeof init;
    cloth: typeof cloth;
    garment: typeof garment;
    registerClothBackend: typeof registerClothBackend;
    clothBackends: typeof clothBackends;
    clothPresets: typeof clothPresets;
    readonly info: BuildInfo | null;
    readonly version: string | null;
    MeshforgeError: typeof MeshforgeError;
  };
  export default meshforge;
}
`;

if (import.meta.url === `file://${process.argv[1]}`) {
  const text = await generate();
  if (process.argv.includes('--check')) {
    const cur = readFileSync(out, 'utf8');
    if (cur !== text) {
      console.error('web/runtime/meshforge.d.ts is stale: run node scripts/gen-dts.mjs');
      process.exit(1);
    }
    console.log('meshforge.d.ts is up to date');
  } else {
    writeFileSync(out, text);
    console.log(`wrote ${out} (${text.length} bytes)`);
  }
}
