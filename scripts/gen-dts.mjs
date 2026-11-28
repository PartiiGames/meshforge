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
    case 'number[3]': return 'Vec3';
    case 'number[3|4]': return 'Vec3 | [number, number, number, number]';
    case 'int[]': return 'number[]';
    case 'int[2]': return '[number, number]';
    case 'int[2][]': return 'Array<[number, number]>';
    case 'string[]': return f.enum ? `Array<${en}>` : 'string[]';
    case 'number | number[3]': return 'number | Vec3';
    case 'string | number[3]': return `${en ?? 'string'} | Vec3`;
    case 'base64': return 'string';
    case 'modifier': return 'Modifier';
    case 'modifier[]': return 'Modifier[]';
    case 'modifier keys': return 'ModifierKeys';
    case 'selector': return 'Selector';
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
  t += `  /** Error codes in replies' error.code. */\n  export type ErrorCode =\n${s.error_codes.map((e) => `    /** ${e.meaning} */\n    | ${lit(e.code)}`).join('\n')};\n`;
  return HEADER + API.replace('  //@@COMMANDS@@\n', t) + WEIGHTS;
}

const HEADER = `// meshforge browser runtime types. GENERATED by scripts/gen-dts.mjs from
// the command schema; edit the generator, not this file.
// SPDX-License-Identifier: MIT OR Apache-2.0
`;

const API = `declare module "meshforge" {
  export type Vec3 = [number, number, number];

  /** What init() resolves to. */
  export interface BuildInfo {
    /** meshforge crate version, e.g. "0.1.0". */
    version: string;
    /** Cargo features compiled in. */
    features: string[];
    variant: "full" | "weights";
    /** Milliseconds init() took (fetch + compile + instantiate). */
    initMs: number;
  }

  /** The error object of a failed reply. */
  export interface CommandErrorInfo {
    code: ErrorCode | (string & {});
    message: string;
    /** The argument at fault (dotted path for nested keys). */
    field?: string;
    /** The allowed range or type, when there is one. */
    range?: string;
    expected?: string;
    /** What to do instead. */
    hint?: string;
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
    stats?: { tris: number; vertices: number; faces?: number; bbox?: BBox; cage_tris?: number; cage_vertices?: number; cage_faces?: number; cage_bbox?: BBox; glb_bytes?: number };
    history?: { undo: number; redo: number };
    warnings?: string[];
    renumbered?: boolean;
    [key: string]: unknown;
  }
  export interface BBox { min: Vec3; max: Vec3; center: Vec3; size: Vec3 }

  export interface SessionOptions {
    /** Largest face count one object may reach (default 200000). */
    maxFaces?: number;
    /** Largest face count of all objects together (default 1000000). */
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
    /** Runs a command (or a batch, or JSON text). Never throws on a bad command: read \`ok\`. */
    apply(cmd: Command | string): Reply;
    apply(cmds: Command[]): BatchReply;
    undo(steps?: number): Reply;
    redo(steps?: number): Reply;
    /** Object names in creation order. */
    objects(): string[];
    history(): { undo: number; redo: number };
    limits(): { maxFaces: number; maxTotalFaces: number; totalFaces: number };
    selection(name: string): { domain: "faces" | "vertices"; ids: Uint32Array } | null;
    /** null if there is no such object. Throws MeshforgeError on a bad option. */
    meshData(name: string, opts?: MeshDataOptions): MeshData | null;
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
    meshData(name: string, opts?: MeshDataOptions): Promise<MeshData | null>;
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
    code: string;
    error: CommandErrorInfo;
  }

  /** Loads the .wasm next to this module (or from \`src\`). Idempotent. */
  export function init(src?: string | URL | BufferSource | WebAssembly.Module): Promise<BuildInfo>;
  export function session(opts?: SessionOptions): Session;
  export function autoWeights(body: Uint8Array | ArrayBuffer, skeleton: Uint8Array | ArrayBuffer, opts?: AutoWeightsOptions): GlbReply;
  export function transferWeights(source: Uint8Array | ArrayBuffer, target: Uint8Array | ArrayBuffer, opts?: TransferWeightsOptions): GlbReply;
  export function decimate(glb: Uint8Array | ArrayBuffer, opts?: DecimateOptions): GlbReply;
  /** The command schema (\`meshforge ops --json\`). */
  export function schema(): any;
  /** THREE.Mesh from meshData() (pass your THREE namespace). */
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
    toThree: typeof toThree;
    worker: typeof worker;
    createWorker: typeof createWorker;
    readonly info: BuildInfo | null;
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
