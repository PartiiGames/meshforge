#!/usr/bin/env node
// Generates web/runtime/meshforge.d.ts: the runtime API (hand-written below)
// plus the command types (generated from the core's schema, read from the
// built full wasm via ops_schema_json(), so they cannot drift).
//
//   scripts/build-wasm.sh full && node scripts/gen-dts.mjs          # write
//   node scripts/gen-dts.mjs --check                                # exit 1 if stale
//
// The file is self-contained `declare module "meshforge" {...}` and
// `declare module "meshforge-weights" {...}` blocks: the form Partii injects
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
    case 'number[3|4]': return 'Vec3 | [number, number, number, number]';
    case 'number[3|4][]': return 'Array<Vec3 | [number, number, number, number]>';
    case 'int[]': return 'number[]';
    case 'int[2]': return '[number, number]';
    case 'int[2][]': return 'Array<[number, number]>';
    case 'number[2][]': return 'Array<[number, number]>';
    case 'number[3][]': return 'Vec3[]';
    case 'number | number[2]': return 'number | [number, number]';
    case 'section[]': return 'Array<{ points?: Array<[number, number]>; y?: number; offset?: Vec3; scale?: number | [number, number]; rotate_deg?: number | Vec3 }>';
    case 'joint[]': return 'Array<{ name: string; parent?: string; head: Vec3; tail?: Vec3 }>';
    case 'joint rotations': return 'Record<string, Vec3>';
    case 'collider_motion[]': return 'Array<{ object: string; keys: Array<{ frame: number; rotations?: Record<string, Vec3>; rotate?: Vec3; translate?: Vec3 }>; pivot?: Vec3 }>';
    case 'cloth_region[]': return 'Array<{ select: Selector; bend_scale?: number; stretch_scale?: number }>';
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
    case 'modifier keys': return 'ModifierKeys';
    case 'recipe': return 'Record<string, unknown>';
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
];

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

  /** What init() resolves to. */
  export interface BuildInfo {
    /** The release (the folder in the URL), e.g. "0.4.0". */
    version: string;
    /** The meshforge crate version inside it, e.g. "0.4.0". */
    crateVersion: string;
    /** Cargo features compiled in. */
    features: string[];
    variant: "full" | "weights";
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
    /** shrinkwrap: what moved (flipped: faces turned over; missed: project-mode vertices whose normal line missed). */
    fit?: { target: string; moved: number; max_displacement: number; flipped: number; flipped_faces?: number[]; missed?: number; degenerate?: number; self_intersections?: number };
    /** cloth_simulate: how the simulation went (strain: stretch past rest length, 0.01 = 1 %; penetrations: cloth vertices left inside a collider). */
    cloth?: { material: string; frames: number; seconds: number; at_rest: boolean; rest_frame?: number; rms_speed: number; max_strain: number; p95_strain: number; pinned: number; penetrations: number; max_penetration?: number; colliders?: string[]; moving?: string[]; pins_bound?: number; pin_drift?: number };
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
    /** hair_stroke: strands inside the brush, added and removed. */
    stroke?: { touched: number; added: number; removed: number };
    /** hair_generate, hair_interpolate, query of a hair object: the hair object's summary (length [min, mean, max], radius [root, tip]). */
    hair?: { kind: "guides" | "children"; strands: number; points: number; points_per_strand?: number; surface?: string; guides?: string; length: [number, number, number]; radius: [number, number]; colored: boolean };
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
    /** "auto" (hard edges over angleDeg; default), "flat", "smooth", "keep". */
    normals?: "auto" | "flat" | "smooth" | "keep";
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
  }

  /** Indexed triangles, ready for a THREE.BufferGeometry. */
  export interface MeshData {
    positions: Float32Array;
    normals: Float32Array;
    uvs: Float32Array | null;
    indices: Uint32Array;
    /** meshforge face id per triangle (index into it with a raycast's faceIndex). */
    triFaces: Uint32Array;
    /** start/count in index entries; material indexes \`materials\`. */
    groups: Array<{ start: number; count: number; material: number }>;
    materials: MaterialData[];
  }

  export interface ExportOptions {
    normals?: "auto" | "flat" | "smooth" | "keep";
    angleDeg?: number;
    applyModifiers?: boolean;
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
    /** Binary glTF of the named objects (default all). Throws MeshforgeError on failure. */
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
    /** Update this mesh in place (its old geometry and materials are disposed). */
    mesh?: any;
    /** Extra MeshStandardMaterial parameters for every material (e.g. {flatShading: true}). */
    material?: Record<string, unknown>;
  }

  export interface WorkerApi {
    info: BuildInfo;
    session(opts?: SessionOptions): Promise<WorkerSession>;
    autoWeights(body: Uint8Array | ArrayBuffer, skeleton: Uint8Array | ArrayBuffer, opts?: AutoWeightsOptions): Promise<GlbReply>;
    transferWeights(source: Uint8Array | ArrayBuffer, target: Uint8Array | ArrayBuffer, opts?: TransferWeightsOptions): Promise<GlbReply>;
    decimate(glb: Uint8Array | ArrayBuffer, opts?: DecimateOptions): Promise<GlbReply>;
    schema(): Promise<any>;
    toThree: typeof toThree;
    terminate(): void;
  }

  export class MeshforgeError extends Error {
    code: ErrorCode | (string & {});
    error: CommandErrorInfo;
  }

  /** The release version, e.g. "0.4.0" (null in a source checkout). */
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
  /** THREE.Mesh from meshData() (pass your THREE namespace). Throws invalid_argument without THREE or meshData. */
  export function toThree(THREE: any, data: MeshData, opts?: ToThreeOptions): any;
  /** The same API in a module Worker, every call async. */
  export function worker(opts?: { wasmUrl?: string | URL }): Promise<WorkerApi>;
  /** Alias of worker(). */
  export function createWorker(opts?: { wasmUrl?: string | URL }): Promise<WorkerApi>;

  const meshforge: {
    init: typeof init;
    session: typeof session;
    autoWeights: typeof autoWeights;
    transferWeights: typeof transferWeights;
    decimate: typeof decimate;
    schema: typeof schema;
    memoryBytes: typeof memoryBytes;
    toThree: typeof toThree;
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
