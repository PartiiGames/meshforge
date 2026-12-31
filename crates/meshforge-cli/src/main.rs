//! `meshforge`: command-line front end of the meshforge modelling kernel.
//!
//! `apply`, `info`, `validate` and `ops` print one JSON object on stdout by
//! default (`--text` for humans; `apply` is always JSON); `preview`, `weights`
//! and `transfer` print text, or JSON with `--json`. Diagnostics go to
//! stderr. Exit codes:
//! 0 ok, 1 command error, 2 usage error, 3 a model failed `check`. See docs/cli.md.
// Unsafe only in alloc.rs (one glibc mallopt call) and wall.rs (the global
// allocator, an abort handler and a write that must not allocate).
#![deny(unsafe_code)]

mod alloc;

mod apidoc;
mod b64;
mod check;
mod commands;
mod error;
#[cfg(feature = "experimental")]
mod face;
#[cfg(feature = "experimental")]
mod hair;
#[cfg(feature = "experimental")]
mod hair_cov;
#[cfg(feature = "experimental")]
mod hair_cov_cli;
#[cfg(feature = "experimental")]
mod hair_look;
#[cfg(feature = "experimental")]
mod hair_ops;
#[cfg(feature = "experimental")]
mod hair_render;
mod hints;
mod inspect;
mod limits;
mod load;
mod make;
mod objwrite;
mod render;
mod run;
mod session_file;
mod wall;
mod weights;

use clap::{Parser, Subcommand};
use error::{CliError, CliResult};
use serde_json::{json, Value};
use std::io::Write;
use std::process::ExitCode;

/// Result of a subcommand: JSON (default for agents), or text.
pub struct Out {
    pub json: Value,
    pub text: String,
}

const TOP_HELP: &str = "\
Examples:
  meshforge ops                                       list every JSON command (ops OP: its fields, short; --all: everything)
  meshforge apply crate.json -o out/crate.glb         run a batch, write the GLB
  meshforge apply crate.json --dry-run                validate + counts/bbox, write nothing
  cat steps.json | meshforge apply - --session crate.mfs
  meshforge apply --session crate.mfs -e '{\"op\":\"extrude\",\"object\":\"crate\",\"distance\":0.1}'
  meshforge preview crate.mfs -o out/crate.png --wireframe
  meshforge info crate.mfs                            per-object counts and bbox (JSON; --text for humans)
  meshforge validate chair.glb --text
  meshforge make '{\"kind\":\"barrel\"}' -o out             finished prop: GLB, far version, picture, check
  meshforge check chair.glb --budget prop             ready for a game? pass or fail, each with a fix
  meshforge weights body.glb --skeleton-from rig.glb --out skinned.glb
  meshforge transfer skinned.glb jacket.glb --out jacket_skinned.glb

Exit codes: 0 ok, 1 command error (incl. unreadable files; JSON error on stdout), 2 usage error,
3 'check' / 'make': the model was read or made, but failed a check (the result is on stdout).
'apply', 'info', 'validate', 'check', 'make' and 'ops' print one JSON object on stdout (--text for humans);
'preview', 'weights' and 'transfer' print text, or JSON with --json. On failure the JSON is
{\"ok\":false,\"error\":{...}}. Logs and diagnostics go to stderr. Missing output
directories are created (and reported on stderr).";

#[derive(Parser)]
#[command(name = "meshforge", version, about = "meshforge: modelling, rigging and mesh editing from the shell (pure Rust, CPU only).", after_help = TOP_HELP)]
struct Cli {
    /// Print one machine-readable JSON object on stdout (already the default
    /// for apply, info, validate and ops).
    #[arg(long, global = true)]
    json: bool,
    /// Print human-readable text instead of JSON (info, validate, ops).
    #[arg(long, global = true, conflicts_with = "json")]
    text: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Apply JSON commands (the command API) to a session and write results. Alias: run.
    #[command(
        visible_alias = "run",
        after_help = "\
Examples:
  meshforge apply crate.json -o out/crate.glb               run a batch, write the GLB
  meshforge apply crate.json --dry-run                       validate + counts/bbox, write nothing
  cat steps.json | meshforge apply - --session crate.mfs     state persists between calls
  meshforge apply --session crate.mfs -e '{\"op\":\"extrude\",\"object\":\"crate\",\"distance\":0.1}'
  meshforge apply -e '{\"op\":\"query\"}' --in chair.glb        load a file first (object 'chair')
  meshforge apply --in model.obj -o model.glb                 convert, no commands

stdout is the JSON reply of the command API (apply_json), with exported files written to disk
and reported as \"glb_path\" instead of base64. Logs go to stderr. A batch stops at the first
failure (\"failed_index\"); earlier commands stay applied (and are saved to --session).
Commands come from FILE, '-' (stdin) and/or -e '<json>' (repeatable). Objects loaded with --in
are named after the file stem (or NAME with --in NAME=path). A command that needs \"object\" and
omits it gets --object, or the session's only mesh. --session FILE.mfs keeps quads, names,
ids, selections and undo history between calls (a GLB round trip triangulates).
'meshforge ops' lists every command; 'meshforge ops OP' its fields (short; --long: in full)."
    )]
    Apply {
        /// Commands: a .json file, or '-' for stdin.
        commands: Option<String>,
        /// Inline command JSON (object or array); repeatable, applied after FILE.
        #[arg(short = 'e', long = "eval", value_name = "JSON")]
        exprs: Vec<String>,
        /// Persist state in this .mfs session file (created if missing).
        #[arg(long, value_name = "FILE.mfs")]
        session: Option<String>,
        /// Do not keep a copy (FILE.mfs.v1.bak) when this call raises the session
        /// file to a format that older versions of meshforge cannot open.
        #[arg(long, requires = "session")]
        no_session_backup: bool,
        /// Do not wait for other calls on this session file, nor make them wait.
        /// For callers who hold a lock (flock) on it themselves.
        #[arg(long, requires = "session")]
        no_session_lock: bool,
        /// Apply in memory and report counts/bbox, but write nothing (no -o, no export paths, no session save).
        #[arg(long)]
        dry_run: bool,
        /// Input .glb/.gltf/.obj/.ply/.stl to load first (repeatable). NAME=path names the object.
        #[arg(long = "in", short = 'i', value_name = "[NAME=]PATH")]
        inputs: Vec<String>,
        /// After the commands, write every object here (.glb; .obj or .ply to keep quads; .stl or .3mf to print).
        #[arg(long, short = 'o', value_name = "OUT.glb")]
        out: Option<String>,
        /// Default object for commands that need one and do not name it.
        #[arg(long, value_name = "NAME")]
        object: Option<String>,
        /// Face budget for this session (stored in --session). Enforced by the core.
        #[arg(long, value_name = "N")]
        max_faces: Option<u64>,
        /// Face budget for all objects together (default 1000000; stored in --session).
        #[arg(long, value_name = "N")]
        max_total_faces: Option<u64>,
        /// Also render a preview PNG contact sheet (same defaults as 'meshforge preview':
        /// export shading, material colours, no wireframe, no selection highlight).
        #[arg(long, value_name = "OUT.png")]
        preview: Option<String>,
        /// --preview: overlay polygon edges.
        #[arg(long, requires = "preview")]
        wireframe: bool,
        /// --preview: colour the current selection (orange faces, yellow vertices).
        #[arg(long, requires = "preview")]
        highlight_selection: bool,
        /// --preview: shape only, every face grey (ignore materials).
        #[arg(long, requires = "preview")]
        no_materials: bool,
        /// --preview: debug (default: back faces hatched, depth cue) or beauty
        /// (presentation: no hatch, no depth cue; back faces still counted).
        #[arg(long, value_name = "STYLE", requires = "preview")]
        style: Option<String>,
        /// Keep export_glb's base64 in the reply when it has no path (elided by default).
        #[arg(long)]
        keep_base64: bool,
        /// Brief replies (the default, kept for compatibility): a short line per command
        /// with news (an empty results list is left out) plus a final per-object
        /// summary (tris, shells, bbox; boundary_loops only for open objects, absent =
        /// closed); errors stay full.
        #[arg(long, conflicts_with = "full")]
        brief: bool,
        /// Full replies (every command's counts, selection, stats, ids, history, and the
        /// session path); "reply":"full" on one command does it for that command.
        #[arg(long)]
        full: bool,
    },
    // Experimental (hidden from --help; see docs/cli.md "Experimental commands").
    #[cfg(feature = "experimental")]
    /// Open-mouth corner roundness of a head GLB (docs/face-corner-target.md).
    #[command(hide = true, after_help = "\
Examples:
  meshforge face-corner-metrics hero.glb
  meshforge face-corner-metrics game.glb --landmarks-from hero.glb --text

Poses: jawOpen at 0.5 and 0.8, the --preset expression and smile (from
the file's expression presets in /meshes/0/extras, when present). Per pose: corner opening angle
(pinched V small, round U towards 180), RMS deviation from the target quarter
ellipse, and the corner patch's min angle and flipped triangles. Compare a build
with its own unrounded build: no flips or min-angle loss, smile corner within 0.2 mm.")]
    FaceCornerMetrics {
        /// Head .glb with a jawOpen morph target.
        file: String,
        /// Head primitive of mesh 0 (default: the highest 'skin' primitive, else 0).
        #[arg(long)]
        prim: Option<usize>,
        /// Expression preset to measure besides jaw 0.5/0.8 and smile.
        #[arg(long, default_value = "scream")]
        preset: String,
        /// Find the mouth on this full-detail head and carry the corners
        /// over (decimated tiers keep too little of the lip slit).
        #[arg(long, value_name = "FULL.glb")]
        landmarks_from: Option<String>,
    },
    // Experimental (hidden from --help; see docs/cli.md "Experimental commands").
    #[cfg(feature = "experimental")]
    /// Hair cards from guide strands: one card per clump, tier budget, shell clamp,
    /// head push-out, coverage fill, head + hair_{k}_{i} chain weights (JSON report).
    #[command(hide = true, after_help = "\
Examples:
  meshforge hair-cards bob.guides.json bob.scalp.json --tier game --head bob.head.glb -o bob_game.glb
  meshforge hair-cards g.json scalp.json --tier phone --render out/phone.png --metrics
  meshforge hair-cards g.json scalp.json --tier 3000 --atlas 0.5,0,1,0.5 --strips 4

Tiers: hero (2,000 cards / 25,000 tris), game (0.13 x 20,500 = 2,665 tris), phone (0.13 x 10,000 =
1,300 tris), or a number. Guides: meshforge-hair-guides/1 JSON (root tri + bary, points, width, clump,
kind). Scalp: JSON with positions, triangles, coverage (and optional parting), or a GLB (coverage 1).
--render writes front | back | top clay views (head skin, shoulders clothed, cards).")]
    HairCards {
        /// Guide strands (.json).
        guides: String,
        /// Scalp (.json with coverage, or .glb).
        scalp: String,
        /// Tier: hero, game, phone or a triangle budget.
        #[arg(long, default_value = "game")]
        tier: String,
        /// Head mesh for push-out and renders (.glb; objects named shoulders/body are drawn clothed).
        #[arg(long, value_name = "FILE")]
        head: Option<String>,
        /// Write the skinned cards here.
        #[arg(long, short = 'o', value_name = "OUT.glb")]
        out: Option<String>,
        /// Clay render sheet (front | back | top).
        #[arg(long, value_name = "OUT.png")]
        render: Option<String>,
        /// Atlas rectangle u0,v0,u1,v1 (default the whole texture).
        #[arg(long, value_name = "U0,V0,U1,V1")]
        atlas: Option<String>,
        /// Alpha strips across the atlas rectangle.
        #[arg(long, default_value_t = 8)]
        strips: u32,
        /// No coverage fill cards.
        #[arg(long)]
        no_fill: bool,
        /// Use this file's skeleton (its head bone and hair_{k}_{i} chains).
        #[arg(long, value_name = "FILE")]
        skeleton_from: Option<String>,
        /// Also run every metric on the result.
        #[arg(long)]
        metrics: bool,
    },
    // Experimental (hidden from --help; see docs/cli.md "Experimental commands").
    #[cfg(feature = "experimental")]
    /// Hair card metrics of any card GLB (ours or another tool's bake).
    #[command(hide = true, after_help = "\
Examples:
  meshforge hair-metrics bob_game.glb --guides bob.guides.json --scalp bob.scalp.json --head bob.head.glb
  meshforge hair-metrics bake.glb --scalp scalp.json --object hair

Scalp coverage gaps (bare scalp pixels front/top/back and the parting band), stray cards (mm outside
the guide shell; needs --guides), card-card and card-head crossings, alpha overdraw, and physics
stability of the file's hair_{k}_{i} chains (verlet, gravity, head/shoulder collision, scripted clip).")]
    HairMetrics {
        /// Card mesh (.glb).
        cards: String,
        /// Guide strands (.json) for the stray-card shell.
        #[arg(long, value_name = "FILE")]
        guides: Option<String>,
        /// Scalp (.json with coverage, or .glb).
        #[arg(long, value_name = "FILE")]
        scalp: String,
        /// Head mesh (.glb; default the scalp).
        #[arg(long, value_name = "FILE")]
        head: Option<String>,
        /// Only these objects of the card file (repeatable; default all).
        #[arg(long, value_name = "NAME")]
        object: Vec<String>,
        /// Raster resolution for coverage and overdraw.
        #[arg(long, default_value_t = 256)]
        res: usize,
    },
    // Experimental (hidden from --help; see docs/cli.md "Experimental commands").
    #[cfg(feature = "experimental")]
    /// Write a synthetic groom (guides, scalp, head GLB) for tests.
    #[command(hide = true, after_help = "Examples:\n  meshforge hair-synth bob --out-dir testdata/hair --strands 150 --head-segments 24\n\nStyles: short, bob, centre-part, long.")]
    HairSynth {
        /// Style.
        style: String,
        /// Output directory.
        #[arg(long, default_value = ".")]
        out_dir: String,
        /// Strands.
        #[arg(long, default_value_t = 3000)]
        strands: u32,
        /// Strands per clump.
        #[arg(long, default_value_t = 6)]
        per_clump: u32,
        /// Head sphere segments.
        #[arg(long, default_value_t = 64)]
        head_segments: u32,
    },
    // Experimental (hidden from --help; see docs/cli.md "Experimental commands").
    #[cfg(feature = "experimental")]
    /// Run grooming steps on a curve file (hair score geometry comparison vs Blender).
    #[command(hide = true, after_help = "Examples:\n  meshforge hair-ops long/groom.bin steps.json -o long.mf.mfhc\n\nInput MFH1 (hair-look) or MFHC; output MFHC. Steps: trim, smooth, straighten, frizz, curl, clump\n(see bench-hair-look/geom_cases.json).")]
    HairOps {
        /// Input curves (MFH1 or MFHC).
        input: String,
        /// Steps JSON (a list, or an object with \"steps\").
        steps: String,
        /// Output MFHC file.
        #[arg(short, long)]
        out: String,
    },
    // Experimental (hidden from --help; see docs/cli.md "Experimental commands").
    #[cfg(feature = "experimental")]
    /// Hair look harness: build the test grooms, render turntables with the strand renderer, export for Blender.
    #[command(hide = true, after_help = "Examples:\n  meshforge hair-look --out-dir out/look\n  meshforge hair-look --grooms short,fur --size 256 --strands-scale 0.25 --no-export\n\nGrooms: short, long, curly, ponytail, fur. Writes <out-dir>/<groom>/mf_v<k>.png, scene.json, groom.bin, *.obj\nand <out-dir>/mf_run.json. bench-hair-look/ renders the same grooms in Blender and builds the council sheets.")]
    HairLook {
        /// Output directory.
        #[arg(long, default_value = "hair-look")]
        out_dir: String,
        /// Grooms (comma list).
        #[arg(long, default_value = "short,long,curly,ponytail,fur")]
        grooms: String,
        /// Image size in pixels (square).
        #[arg(long, default_value_t = 512)]
        size: usize,
        /// Turntable azimuths in degrees (comma list).
        #[arg(long, default_value = "25,115,205,295")]
        azimuths: String,
        /// Strand count multiplier.
        #[arg(long, default_value_t = 1.0)]
        strands_scale: f32,
        /// Shading model: physical or kajiya-kay.
        #[arg(long, default_value = "physical")]
        model: String,
        /// Sub-samples per pixel side.
        #[arg(long, default_value_t = 3)]
        ss: usize,
        /// Skip writing groom.bin, OBJ and scene.json.
        #[arg(long)]
        no_export: bool,
        /// Multiple-scattering strength (calibration).
        #[arg(long, default_value_t = 1.0)]
        ms: f32,
    },
    // Experimental (hidden from --help; see docs/cli.md "Experimental commands").
    #[cfg(feature = "experimental")]
    /// Benchmark hair cards on every synthetic style and tier: time, metrics, renders.
    #[command(hide = true, after_help = "Examples:\n  meshforge hair-bench --out-dir bench-results/hair --repeat 5")]
    HairBench {
        /// Output directory (hair_bench.json, hair_bench.md, one PNG per style and tier).
        #[arg(long, default_value = "bench-results/hair")]
        out_dir: String,
        /// Timed runs per case (median reported).
        #[arg(long, default_value_t = 5)]
        repeat: usize,
        /// Strands per synthetic groom.
        #[arg(long, default_value_t = 3000)]
        strands: u32,
        /// Metric raster resolution.
        #[arg(long, default_value_t = 256)]
        res: usize,
    },
    // Experimental (hidden from --help; see docs/cli.md "Experimental commands").
    #[cfg(feature = "experimental")]
    /// Render-based bare scalp and holes of a hair-card bake (hair style folder), per view and run frame.
    #[command(hide = true, after_help = "Examples:\n  meshforge hair-coverage styles/bob-fringe --tiers hero,game --out bob.cov.json\n  meshforge hair-coverage styles/bob-fringe --tiers game --cards my_cards.json --debug-dir dbg\n\nThe folder holds scalp.json, template_head.glb, hero.glb, game.glb (for --tiers game),\nand optionally forge.log and cast.spec.json. See docs/hair-coverage.md.")]
    HairCoverage {
        /// Hair style folder.
        dir: String,
        /// Tiers (hero, game).
        #[arg(long, default_value = "hero,game")]
        tiers: String,
        /// Cards JSON instead of the tier's bake (positions mm, triangles, uvs, optional weights).
        #[arg(long, value_name = "FILE")]
        cards: Option<String>,
        /// Write the JSON here.
        #[arg(long, value_name = "FILE")]
        out: Option<String>,
        /// Write debug renders of the stills here (cov_NNN.png: scalp in red; holes_NNN.png: holes in magenta).
        #[arg(long, value_name = "DIR")]
        debug_dir: Option<String>,
    },
    /// Counts, bounding box, skins, morph targets, attributes and manifold stats of a file or session.
    #[command(
        after_help = "Examples:\n  meshforge info chair.glb\n  meshforge info crate.mfs          (a session: per-object counts, bbox, selection, history)\n  meshforge info chair.glb --text"
    )]
    Info {
        /// .glb, .gltf, .obj or .mfs file.
        file: String,
    },
    /// Import a file and report problems, each with how to fix it (exit 1 if any error).
    #[command(
        after_help = "Examples:\n  meshforge validate chair.glb\n  meshforge validate crate.mfs\n  meshforge validate chair.glb --text"
    )]
    Validate {
        /// .glb, .gltf, .obj or .mfs file.
        file: String,
    },
    /// Is a model ready for a game? Budget, textures, UVs, floating parts, holes, skin (exit 3 if not).
    #[command(after_help = "\
Examples:
  meshforge check barrel.glb                              the prop budget: 5,000 triangles, 1 MB
  meshforge check dog.glb --budget animal                 10,000 triangles, 2 MB, one material
  meshforge check rock.glb --max-triangles 800 --text     your own limits
  meshforge check --schema                                JSON Schema of the result

Budgets: prop 5,000 triangles and 1,000,000 bytes; vehicle and animal 10,000 and 2,000,000. Textures
at most 1024 pixels. The result lists every check with its value, limit and, when it failed, a fix.
Parts that overlap or touch are fine; one that touches nothing is floating.
Exit codes: 0 pass, 3 fail, 1 the file could not be read, 2 usage error.")]
    Check {
        /// .glb, .gltf, .obj, .stl or .mfs file.
        #[arg(required_unless_present = "schema")]
        file: Option<String>,
        /// prop (default), vehicle or animal.
        #[arg(long, value_name = "BUDGET", default_value = "prop", value_parser = check::BUDGET_NAMES)]
        budget: String,
        /// Most triangles.
        #[arg(long, value_name = "N")]
        max_triangles: Option<u64>,
        /// Largest file, bytes.
        #[arg(long, value_name = "N")]
        max_bytes: Option<u64>,
        /// Longest side of a texture, pixels.
        #[arg(long, value_name = "N")]
        max_texture: Option<u64>,
        /// Most materials.
        #[arg(long, value_name = "N")]
        max_materials: Option<u64>,
        /// Print the JSON Schema of the result instead.
        #[arg(long)]
        schema: bool,
    },
    /// Make a finished model from one recipe: GLB, far version, picture and check result.
    #[command(after_help = "\
Examples:
  meshforge make '{\"kind\":\"barrel\"}' -o out
  meshforge make '{\"kind\":\"tree\",\"seed\":7,\"name\":\"old_oak\",\"size\":[3,4,3]}' -o out
  meshforge make '{\"kind\":\"car\",\"color\":\"blue\"}' -o out
  meshforge make '{\"kind\":\"dog\",\"leg_length\":0.3}' -o out     an animal: walks, and writes creature.json too
  meshforge make lantern.json -o out         {\"name\":\"lantern\",\"commands\":[...]}
  meshforge make - -o out --agent            a recipe from an AI agent, on stdin

A recipe is {\"kind\":...} with that kind's fields ('meshforge ops asset'; for a car
'meshforge ops vehicle', for a dog, cat or fox 'meshforge ops animal'), or {\"commands\":[...]}
('meshforge ops'), plus optional \"name\", \"budget\" (prop, vehicle, animal, or {\"triangles\",\"bytes\",
\"texture\",\"materials\"}) and \"seed\". Writes NAME.glb, NAME_far.glb (a quarter of the triangles),
NAME.png and NAME.json (what is printed: 'meshforge check --schema').
Exit codes: 0 made and passed; 3 made, all files written, but a check failed; 1 a command or the
recipe is wrong, 2 usage error (then nothing is written).")]
    Make {
        /// The recipe: a .json file, inline JSON, or '-' for stdin.
        recipe: String,
        /// Folder for the files (created if missing).
        #[arg(long, short = 'o', value_name = "DIR", default_value = ".")]
        out: String,
        /// Stop when it takes longer: exit 1, nothing written; while fixes are tried, exit 3, files kept.
        #[arg(long, value_name = "N", default_value_t = make::MAX_SECONDS, value_parser = clap::value_parser!(u64).range(1..=3600))]
        max_seconds: u64,
        /// For a tool that passes on an agent's recipes: "budget" by name only, no bytes of images, fonts or
        /// models in the recipe, at most 900 MB of memory (else 2 GB), and errors that speak of the recipe only.
        #[arg(long)]
        agent: bool,
    },
    /// Automatic skin weights (bone heat) for a mesh against a skeleton.
    #[command(after_help = "\
Examples:
  meshforge weights robot.glb --skeleton-from rig.glb --out robot_skinned.glb
  meshforge weights robot_rigged.glb --out robot_skinned.glb      (skeleton from the same file)

All meshes of the first file are weighted together. The skeleton is the first glTF skin of
--skeleton-from (or --skin N). Prints the weights report; writes a skinned .glb with --out.")]
    Weights {
        /// Mesh to weight (.glb/.gltf/.obj).
        body: String,
        /// glTF whose skin provides the skeleton (default: the body file).
        #[arg(long, value_name = "FILE")]
        skeleton_from: Option<String>,
        /// Which skin of that file (default 0).
        #[arg(long, default_value_t = 0)]
        skin: usize,
        /// Shoulder weighting: heat (default) or correctives (a wider
        /// falloff, for bodies that ship shoulder corrective shapes).
        #[arg(long, value_name = "STYLE", default_value = "heat", value_parser = clap::builder::PossibleValuesParser::new([
            clap::builder::PossibleValue::new("heat"),
            clap::builder::PossibleValue::new("correctives"),
            clap::builder::PossibleValue::new("hlab").hide(true),
        ]))]
        shoulder_style: String,
        /// Write the skinned result here.
        #[arg(long, short = 'o', value_name = "OUT.glb")]
        out: Option<String>,
    },
    /// Transfer skin weights from a skinned mesh onto another mesh (e.g. a prop or garment).
    #[command(after_help = "\
Examples:
  meshforge transfer skinned_robot.glb backpack.glb --out backpack_skinned.glb
  meshforge transfer skinned_robot.glb antenna.obj --exclude-joints arm_ --out antenna_skinned.glb

--exclude-joints takes joint-name prefixes (repeatable or comma-separated); those joints get no weight.")]
    Transfer {
        /// Skinned source .glb/.gltf.
        src: String,
        /// Destination mesh (.glb/.gltf/.obj); every object in it is weighted.
        dst: String,
        /// Write the skinned destination here.
        #[arg(long, short = 'o', value_name = "OUT.glb")]
        out: Option<String>,
        /// Joint-name prefixes to exclude.
        #[arg(long, value_name = "PREFIX")]
        exclude_joints: Vec<String>,
    },
    /// Render a PNG contact sheet on the CPU (labelled views tiled in one image). Alias: render-preview.
    #[command(
        visible_alias = "render-preview",
        after_help = "\
Examples:
  meshforge preview crate.mfs -o out/crate.png
  meshforge preview out/tree.glb -o tree.png --views front,side,top,iso --wireframe --size 512
  meshforge preview chair.glb -o rows.png --per-object
  meshforge preview crate.mfs -o sel.png --highlight-selection
  meshforge preview crate.mfs -o uv.png --uv              (UV layout of uv0, one tile per object)
  meshforge preview chair.glb -o show.png --style beauty   (presentation: no hatch, no depth cue)

Input: a session (.mfs) or a model (.glb/.gltf/.obj). Views: front (camera on +Z), back,
side/right (+X), left, iso/three-quarter, top (+Y), bottom; tiled 2 per row (2x2 for 4).
Shading uses the normals the GLB export writes (default: export_glb's default, auto with
hard edges above 30 degrees), so the sheet looks like the asset in the game; --shading flat
shows the facets. A .glb/.gltf/.obj whose objects all carry normals is drawn with the file's
own normals (\"shading\":\"keep\"), so a flat-shaded export previews flat; --shading auto
recomputes them. The reply reports \"shading\" (and \"angle_deg\").
Faces are coloured by their material (set_material, or the file's glTF materials; others grey).
A depth cue darkens surfaces farther along the view axis and outlines depth jumps, so stacked
parts read apart from above (--no-depth-cue turns it off).
Visible back faces are drawn as a magenta/black diagonal hatch, on any material (no material
colour looks like it): flipped normals, an inside-out extrusion, or open geometry seen from
inside. The reply counts them: \"back_faces_visible\" (triangles with real visible area,
summed over views; specks along silhouettes are left out), \"back_face_pixels\" (their
visible pixels) and \"back_faces_by_view\"; a clean closed prop has 0. --no-materials draws every face grey.
Selected faces are orange (selected vertices: yellow dots). Objects with a modifier stack are
drawn evaluated, as exported; --cage draws their own meshes (and their selection) instead. The gizmo shows X red, Y green, Z blue.
--style beauty is for showing a model, not checking it: back faces in their material colour,
key + fill + hemisphere light, 2x2 anti-aliasing, no depth cue, see-through materials (alpha < 1)
blended over what is behind them; the reply still counts back faces (not those of see-through
faces: debug draws them opaque, hatched and counted).
Hair objects (hair_generate, hair_interpolate) are drawn as shaded strands, hidden and shadowed by the meshes.
Rigs: posed objects (the 'pose' op) are drawn in their pose; --pose '{\"knee\":[60,0,0]}' poses every
skinned object for this preview only (Euler degrees about X, then Y, then Z, in the joint's frame).
--skeleton draws the joints (dots) and bones (lines) over the mesh, in the pose; skeletons no
drawn object is bound to (create_skeleton before auto_weights) are drawn in bind pose.
--weights JOINT colours skinned faces by that joint's weight: blue 0, green, yellow, red 1."
    )]
    Preview {
        /// .mfs session, or .glb/.gltf/.obj file.
        file: String,
        /// Output .png.
        #[arg(long, short = 'o', value_name = "OUT.png")]
        out: String,
        /// Pixel size of each view tile.
        #[arg(long, default_value_t = 512)]
        size: u32,
        /// Comma-separated views.
        #[arg(long, default_value = "front,side,top,iso")]
        views: String,
        /// Overlay polygon edges.
        #[arg(long)]
        wireframe: bool,
        /// Colour the current selection (from a session, or set with --commands).
        #[arg(long)]
        highlight_selection: bool,
        /// Normals to shade with, as export_glb's "normals": object (the default), auto, flat, smooth or keep
        /// (default: a model file's own normals when it has them, else what a plain
        /// export writes, i.e. auto at 30 degrees).
        #[arg(long, value_name = "MODE")]
        shading: Option<String>,
        /// Hard-edge angle for --shading auto (default 30).
        #[arg(long, value_name = "DEG")]
        angle_deg: Option<f32>,
        /// Same as --shading smooth (kept for compatibility).
        #[arg(long, hide = true, conflicts_with = "shading")]
        smooth: bool,
        /// Draw the objects' own meshes (the cages edit commands act on) instead of
        /// their evaluated modifier stacks (what export writes; the default).
        #[arg(long)]
        cage: bool,
        /// One row of views per object, labelled with its name.
        #[arg(long)]
        per_object: bool,
        /// No view labels.
        #[arg(long)]
        no_labels: bool,
        /// No depth cue (fog along the view axis and outlines at depth jumps).
        #[arg(long)]
        no_depth_cue: bool,
        /// Shape only: every face grey, materials ignored.
        #[arg(long)]
        no_materials: bool,
        /// debug (default): back faces hatched magenta, depth cue; for checking a model.
        /// beauty: for showing one: back faces in their material colour, key + fill +
        /// hemisphere light, anti-aliased, no depth cue (back faces still counted).
        #[arg(long, value_name = "STYLE", default_value = "debug")]
        style: String,
        /// Draw the UV layout of this corner layer instead of 3D views (default uv0):
        /// the unit square, faces filled per chart, chart borders dark, flipped faces red.
        #[arg(long, value_name = "LAYER", num_args = 0..=1, default_missing_value = "uv0")]
        uv: Option<String>,
        /// Only these objects (repeatable; default all).
        #[arg(long, value_name = "NAME")]
        object: Vec<String>,
        /// JSON commands to apply before rendering (file, '-' or inline); not saved.
        #[arg(long, value_name = "JSON")]
        commands: Option<String>,
        /// Pose every skinned object for this preview (not saved): joint name ->
        /// [rx, ry, rz] Euler degrees, e.g. '{"knee":[60,0,0]}'. Default: each
        /// object's stored pose.
        #[arg(long, value_name = "JSON")]
        pose: Option<String>,
        /// Overlay the skeleton: joints as dots, bones as lines, in the pose.
        #[arg(long)]
        skeleton: bool,
        /// Colour skinned faces by this joint's weight (blue 0 to red 1).
        #[arg(long, value_name = "JOINT", conflicts_with = "uv")]
        weights: Option<String>,
    },
    /// The JSON command API: an index of every op, or the ops you name. Alias: commands.
    #[command(
        visible_alias = "commands",
        after_help = "Examples:\n  meshforge ops                          index: every op name, grouped (JSON; --text for plain text)\n  meshforge ops boolean                  one op, short: summary, fields with types and defaults, an example\n  meshforge ops boolean --long           one op in full: every field's doc, ranges, errors, reply\n  meshforge ops transform array          several ops: one line of fields, types and defaults each, plus an example\n  meshforge ops transform array --long   several ops in full\n  meshforge ops --sig                    every op as a signature\n  meshforge ops --all                    everything: every op, selector, modifier types, error codes\n  meshforge ops --format json-schema     JSON Schema of a command (or batch)\n  meshforge ops --format gbnf            GBNF grammar for constrained decoding"
    )]
    Ops {
        /// Ops to show (any number). None: an index of every op name. One op:
        /// short (summary, fields with types and defaults, an example);
        /// several: one line of fields each; --long for full entries.
        op: Vec<String>,
        /// Signatures only: per op, its fields with types and defaults on one
        /// line, then an example (no summary). Alone: every op.
        #[arg(long, visible_alias = "signature")]
        sig: bool,
        /// Full entries: every field's doc, the prose, errors and the reply.
        #[arg(long, conflicts_with_all = ["sig", "all"])]
        long: bool,
        /// The whole API (the full listing; with --format json, the machine-readable schema).
        /// Takes no op names.
        #[arg(long, conflicts_with_all = ["sig", "op"])]
        all: bool,
        /// Output format: json (default; the API schema with docs), json-schema
        /// (JSON Schema 2020-12 of a command or batch), or gbnf (a llama.cpp
        /// grammar for constrained decoding). The last two are generated from
        /// the same tables as json.
        #[arg(long, value_name = "FORMAT", default_value = "json",
              value_parser = ["json", "json-schema", "gbnf"])]
        format: String,
    },
}

#[allow(clippy::too_many_arguments)]
fn render_preview(
    file: &str,
    out: &str,
    mut opts: render::RenderOptions,
    shading_given: bool,
    objects: Vec<String>,
    commands: Option<String>,
    uv: Option<String>,
    pose: Option<String>,
) -> CliResult<Out> {
    render::check_png_path(out)?;
    let is_mfs = file.to_ascii_lowercase().ends_with(".mfs");
    // What the import could not keep (e.g. an unreadable texture).
    let mut warnings: Vec<String> = Vec::new();
    let mut session = if is_mfs {
        if !std::path::Path::new(file).exists() {
            return Err(CliError::io(format!("session '{file}' does not exist"))
                .hint("create it with 'meshforge apply ... --session FILE.mfs'"));
        }
        session_file::SessionFile::open(file)?.1
    } else {
        let f = load::read_model(file)?;
        let mut s = meshforge::command::Session::new();
        let r = load::load_into(&mut s, &f, &load::stem(file))?;
        warnings.extend(
            r["warnings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| w.as_str().map(str::to_string)),
        );
        s
    };
    let created: Vec<String> = session.objects().iter().map(|o| o.name.clone()).collect();
    if let Some(src) = commands {
        let (text, origin) = run::read_commands(&src)?;
        let v = run::parse_json(&text, &origin)?;
        let reply: Value =
            serde_json::from_str(&session.apply_json(&v.to_string())).unwrap_or(Value::Null);
        if reply["ok"] != json!(true) {
            let err = &reply["error"];
            let ctx = hints::HintCtx {
                inputs: created
                    .iter()
                    .map(|o| (o.clone(), file.to_string()))
                    .collect(),
                session: None,
            };
            let cmd = match (&v, reply["failed_index"].as_u64()) {
                (Value::Array(a), Some(i)) => a.get(i as usize),
                (Value::Array(_), None) => None,
                (c, _) => Some(c),
            };
            return Err(CliError::command(
                err["code"].as_str().unwrap_or("error"),
                format!(
                    "--commands failed: {}",
                    err["message"].as_str().unwrap_or("")
                ),
            )
            .hint(hints::for_api_error(err, cmd, &ctx)));
        }
    }
    let names: Vec<String> = if objects.is_empty() {
        session.objects().iter().map(|o| o.name.clone()).collect()
    } else {
        objects
    };
    let posed = match &pose {
        Some(p) => preview_pose(&mut session, &names, p)?,
        None => Vec::new(),
    };
    // A model file is drawn with its own normals (flat, smooth or custom,
    // as the game will show them) unless --shading says otherwise; if any
    // object has none (not in the file, or dropped by an edit in
    // --commands), or the sheet is posed, it uses the export default.
    if !shading_given
        && !is_mfs
        && posed.is_empty()
        && render::all_have_normals(&session, &names)
    {
        opts.shading = render::Shading::Keep;
    }
    let t0 = std::time::Instant::now();
    if let Some(layer) = uv {
        let (png, charts) =
            render::uv::render_uv(&session, &names, &layer, opts.size, opts.labels)?;
        error::write_file(out, &png.bytes)?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        return Ok(Out {
            json: json!({"file": file, "out": out, "width": png.width, "height": png.height,
                "bytes": png.bytes.len(), "uv": layer, "objects": charts,
                "ms": (ms * 10.0).round() / 10.0}),
            text: format!(
                "wrote {out} ({}x{}, UV layout of '{layer}', {ms:.0} ms)\n",
                png.width, png.height
            ),
        });
    }
    let png = render::render_session(&session, &names, &opts)?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    error::write_file(out, &png.bytes)?;
    warnings.extend(png.warnings.iter().cloned());
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    let views: Vec<&str> = opts.views.iter().map(|v| v.name()).collect();
    let back_note = if png.back_faces_visible > 0 {
        format!(
            "; {} visible back faces ({} px{}): flipped normals or open geometry seen from inside",
            png.back_faces_visible,
            png.back_face_pixels,
            if opts.style == render::Style::Debug {
                ", hatched"
            } else {
                "; --style debug hatches them"
            }
        )
    } else {
        String::new()
    };
    let mut j = json!({"file": file, "out": out, "width": png.width, "height": png.height, "bytes": png.bytes.len(),
            "triangles": png.triangles, "views": views, "objects": names,
            "shading": opts.shading.name(), "angle_deg": opts.shading.angle_deg(),
            "highlight": opts.highlight, "wireframe": opts.wireframe, "depth_cue": opts.depth_cue,
            "materials": opts.materials, "style": opts.style.name(),
            "modifiers": if opts.cage { "cage" } else { "evaluated" },
            "ms": (ms * 10.0).round() / 10.0});
    let posed_now: Vec<&str> = names
        .iter()
        .filter(|n| session.object(n).is_some_and(|o| o.pose().is_some()))
        .map(String::as_str)
        .collect();
    if !posed_now.is_empty() {
        j["posed"] = json!(posed_now);
    }
    if !posed.is_empty() {
        j["pose_warnings"] = json!(posed);
    }
    if opts.skeleton {
        j["skeleton"] = json!(true);
    }
    if let Some(w) = &opts.weights {
        j["weights"] = json!(w);
    }
    if let Some(o) = j.as_object_mut() {
        o.extend(png.back_faces_json());
        if !warnings.is_empty() {
            o.insert("warnings".into(), json!(warnings));
        }
    }
    Ok(Out {
        json: j,
        text: format!(
            "wrote {out} ({}x{}, {} views, {} triangles, {} shading, {ms:.0} ms){back_note}\n",
            png.width,
            png.height,
            opts.views.len(),
            png.triangles,
            shading_label(opts.shading)
        ),
    })
}

/// `preview --pose`: poses every skinned object of `names` (in `session`,
/// which is not saved). Returns the pose replies' warnings.
fn preview_pose(
    session: &mut meshforge::command::Session,
    names: &[String],
    pose: &str,
) -> CliResult<Vec<String>> {
    let rot: Value = serde_json::from_str(pose).map_err(|e| {
        CliError::usage(format!("--pose is not JSON: {e}"))
            .hint("give joint name -> [rx, ry, rz] degrees, e.g. --pose '{\"knee\":[60,0,0]}'")
    })?;
    if !rot.is_object() {
        return Err(CliError::usage("--pose must be a JSON object")
            .hint("joint name -> [rx, ry, rz] degrees, e.g. --pose '{\"knee\":[60,0,0]}'"));
    }
    let skinned: Vec<String> = names
        .iter()
        .filter(|n| {
            session
                .object(n)
                .is_some_and(|o| o.skeleton.is_some() && o.mesh.skin_weights().is_some())
        })
        .cloned()
        .collect();
    if skinned.is_empty() {
        return Err(CliError::usage("--pose: no drawn object is skinned").hint(
            "weight one first with auto_weights (e.g. in --commands), or pick a skinned object with --object",
        ));
    }
    let mut warnings = Vec::new();
    for n in &skinned {
        let cmd = json!({"op": "pose", "object": n, "rotations": rot});
        let reply: Value =
            serde_json::from_str(&session.apply_json(&cmd.to_string())).unwrap_or(Value::Null);
        if reply["ok"] != json!(true) {
            let err = &reply["error"];
            let hint = err["hint"]
                .as_str()
                .unwrap_or("check the joint names and angles")
                .to_string();
            return Err(CliError::command(
                err["code"].as_str().unwrap_or("error"),
                format!("--pose on '{n}': {}", err["message"].as_str().unwrap_or("")),
            )
            .hint(hint));
        }
        for w in reply["result"]["warnings"].as_array().into_iter().flatten() {
            if let Some(w) = w.as_str().filter(|w| !w.contains("but not in this pose")) {
                warnings.push(w.to_string());
            }
        }
    }
    Ok(warnings)
}

fn shading_label(s: render::Shading) -> String {
    match s.angle_deg() {
        Some(a) => format!("{} {a} deg", s.name()),
        None => s.name().to_string(),
    }
}

/// Runs a subcommand: its reply and exit code.
fn dispatch(cmd: Cmd) -> CliResult<(Out, u8)> {
    let out = match cmd {
        Cmd::Check { schema: true, .. } => {
            let json: Value = serde_json::from_str(check::SCHEMA)
                .map_err(|e| CliError::command("internal", e.to_string()))?;
            Ok(Out {
                json,
                text: check::SCHEMA.into(),
            })
        }
        Cmd::Check {
            file,
            budget,
            max_triangles,
            max_bytes,
            max_texture,
            max_materials,
            schema: false,
        } => {
            let budget = check::Budget::named(&budget)
                .ok_or_else(|| CliError::usage(format!("unknown budget '{budget}'")))?
                .with([max_triangles, max_bytes, max_texture, max_materials]);
            return check::check(file.as_deref().unwrap_or_default(), &budget);
        }
        Cmd::Make {
            recipe,
            out,
            max_seconds,
            agent,
        } => return make::make(&recipe, &out, max_seconds, agent),
        Cmd::Apply {
            commands,
            exprs,
            session,
            no_session_backup,
            no_session_lock,
            dry_run,
            inputs,
            out,
            object,
            max_faces,
            max_total_faces,
            preview,
            wireframe,
            highlight_selection,
            no_materials,
            style,
            keep_base64,
            brief: _, // the default; kept for compatibility
            full,
        } => run::run(run::RunArgs {
            commands,
            exprs,
            session,
            session_backup: !no_session_backup,
            session_lock: !no_session_lock,
            dry_run,
            max_faces,
            max_total_faces,
            inputs,
            out,
            object,
            preview,
            preview_wireframe: wireframe,
            preview_highlight: highlight_selection,
            preview_materials: !no_materials,
            preview_style: style
                .as_deref()
                .map(render::Style::parse)
                .transpose()?
                .unwrap_or(render::Style::Debug),
            keep_base64,
            full,
        }),
        Cmd::Info { file } => inspect::info(&file),
        #[cfg(feature = "experimental")]
        Cmd::FaceCornerMetrics { file, prim, preset, landmarks_from } => {
            face::face_corner_metrics(&file, prim, &preset, landmarks_from.as_deref())
        }
        Cmd::Validate { file } => inspect::validate(&file),
        #[cfg(feature = "experimental")]
        Cmd::HairCards { guides, scalp, tier, head, out, render, atlas, strips, no_fill, skeleton_from, metrics } => hair::cards(
            &guides,
            &scalp,
            head.as_deref(),
            &hair::CardArgs { tier, atlas, strips, no_fill },
            out.as_deref(),
            render.as_deref(),
            skeleton_from.as_deref(),
            metrics,
        ),
        #[cfg(feature = "experimental")]
        Cmd::HairMetrics { cards, guides, scalp, head, object, res } => {
            hair::metrics(&cards, guides.as_deref(), &scalp, head.as_deref(), &object, res)
        }
        #[cfg(feature = "experimental")]
        Cmd::HairSynth { style, out_dir, strands, per_clump, head_segments } => {
            hair::synth(&style, &out_dir, strands, per_clump, head_segments)
        }
        #[cfg(feature = "experimental")]
        Cmd::HairOps { input, steps, out } => hair_ops::run(&input, &steps, &out),
        #[cfg(feature = "experimental")]
        Cmd::HairLook { out_dir, grooms, size, azimuths, strands_scale, model, ss, no_export, ms } => {
            let azimuths = azimuths
                .split(',')
                .filter(|x| !x.trim().is_empty())
                .map(|x| x.trim().parse::<f32>().map_err(|_| CliError::usage(format!("bad azimuth '{x}'"))))
                .collect::<CliResult<Vec<f32>>>()?;
            let model = match model.as_str() {
                "physical" => render::strands::HairModel::Physical,
                "kajiya-kay" | "kk" => render::strands::HairModel::KajiyaKay,
                o => return Err(CliError::usage(format!("unknown model '{o}'")).hint("physical or kajiya-kay")),
            };
            if !(16..=4096).contains(&size) || azimuths.is_empty() || !(strands_scale > 0.0 && strands_scale <= 8.0) {
                return Err(CliError::usage("size 16..4096, at least one azimuth, strands-scale in (0, 8]"));
            }
            hair_look::run(&hair_look::LookArgs {
                out_dir,
                grooms: grooms.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
                size,
                azimuths,
                strands_scale,
                model,
                ss,
                export: !no_export,
                ms: ms.clamp(0.0, 8.0),
            })
        }
        #[cfg(feature = "experimental")]
        Cmd::HairBench { out_dir, repeat, strands, res } => hair::bench(&out_dir, repeat, strands, res),
        #[cfg(feature = "experimental")]
        Cmd::HairCoverage { dir, tiers, cards, out, debug_dir } => hair_cov_cli::coverage(&hair_cov_cli::CovArgs {
            dir,
            tiers: tiers.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
            cards,
            out,
            debug_dir,
        }),
        Cmd::Weights {
            body,
            skeleton_from,
            skin,
            shoulder_style,
            out,
        } => weights::weights(
            &body,
            skeleton_from.as_deref(),
            skin,
            &shoulder_style,
            out.as_deref(),
        ),
        Cmd::Transfer {
            src,
            dst,
            out,
            exclude_joints,
        } => weights::transfer(&src, &dst, out.as_deref(), &exclude_joints),
        Cmd::Preview {
            file,
            out,
            size,
            views,
            wireframe,
            highlight_selection,
            shading,
            angle_deg,
            smooth,
            cage,
            per_object,
            no_labels,
            no_depth_cue,
            no_materials,
            style,
            uv,
            object,
            commands,
            pose,
            skeleton,
            weights,
        } => {
            let style = render::Style::parse(&style)?;
            let opts = render::RenderOptions {
                size,
                views: render::parse_views(&views)?,
                wireframe,
                highlight: highlight_selection,
                shading: render::Shading::parse(
                    if smooth {
                        Some("smooth")
                    } else {
                        shading.as_deref()
                    },
                    angle_deg,
                )?,
                cage,
                labels: !no_labels,
                per_object,
                depth_cue: !no_depth_cue && style == render::Style::Debug,
                materials: !no_materials,
                style,
                skeleton,
                weights,
            };
            let shading_given = smooth || shading.is_some() || angle_deg.is_some();
            render_preview(&file, &out, opts, shading_given, object, commands, uv, pose)
        }
        Cmd::Ops {
            op,
            sig,
            long,
            all,
            format,
        } => match format.as_str() {
            "json" => {
                let detail = if long {
                    commands::Detail::Long
                } else if sig {
                    commands::Detail::Sig
                } else {
                    commands::Detail::Short
                };
                commands::commands(&op, detail, all)
            }
            f => commands::export(f, &op),
        },
    };
    out.map(|o| (o, 0))
}

/// Prints the reply: there is no other from here on. (Stdout gets its buffer
/// before that, as this may fail too.)
fn print_reply(s: &str) {
    let o = std::io::stdout().lock();
    wall::answer(None);
    drop(o);
    print_stdout(s);
}

fn print_stdout(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(s.as_bytes());
    let _ = o.flush();
}

fn main() -> ExitCode {
    alloc::configure("MESHFORGE_MALLOC_RETAIN");
    let code = real_main();
    // Long-session memory check (scripts/session-rss.sh): resident and peak
    // memory just before exit.
    if std::env::var("MESHFORGE_REPORT_RSS").as_deref() == Ok("1") {
        if let Some((rss, hwm)) = alloc::rss_kib() {
            eprintln!("meshforge: rss_end_kib={rss} rss_peak_kib={hwm}");
        }
    }
    code
}

fn real_main() -> ExitCode {
    // Under WASI (the npm package runs this binary in Node's WASI) the
    // launcher mounts the host file system and passes the host's working
    // directory here, so relative, parent and absolute paths all behave as
    // they do natively.
    #[cfg(target_os = "wasi")]
    if let Ok(dir) = std::env::var("MESHFORGE_WASI_CWD") {
        if let Err(e) = std::env::set_current_dir(&dir) {
            eprintln!("meshforge: cannot enter the working directory {dir}: {e}");
        }
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let wants_json = !args.iter().any(|a| a == "--text")
        && args.iter().any(|a| {
            matches!(
                a.as_str(),
                "--json" | "apply" | "run" | "info" | "validate" | "check" | "make" | "ops" | "commands"
            )
        });
    // Reading the arguments takes memory too.
    wall::arm(wants_json, args.iter().any(|a| a.starts_with("--session")));
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            use clap::error::ErrorKind;
            if matches!(
                e.kind(),
                ErrorKind::DisplayHelp
                    | ErrorKind::DisplayVersion
                    | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            ) {
                let code = if e.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand {
                    2
                } else {
                    0
                };
                let _ = e.print();
                return ExitCode::from(code);
            }
            let msg = e.render().to_string();
            let first = msg
                .lines()
                .next()
                .unwrap_or("")
                .trim_start_matches("error: ")
                .to_string();
            let err = CliError::usage(first).hint(
                "see 'meshforge --help' or 'meshforge <subcommand> --help' for usage and examples",
            );
            if wants_json {
                print_reply(&format!("{}\n", err.to_json()));
            }
            eprint!("{msg}");
            return ExitCode::from(2);
        }
    };
    let json_mode = match cli.cmd {
        Cmd::Apply { .. } => true,
        // json-schema / gbnf print the document itself (no "ok" key).
        Cmd::Ops { ref format, .. } if format != "json" => false,
        // The schema document itself, no "ok" key.
        Cmd::Check { schema: true, .. } => false,
        Cmd::Info { .. }
        | Cmd::Validate { .. }
        | Cmd::Check { .. }
        | Cmd::Make { .. }
        | Cmd::Ops { .. } => !cli.text,
        _ => cli.json,
    };
    make::JSON.store(json_mode, std::sync::atomic::Ordering::SeqCst);
    // `make --agent`: the watch and the threads may still end the process, so
    // its one reply, and its end, is an `Answer` too.
    let watched = matches!(cli.cmd, Cmd::Make { agent: true, .. });
    let session = matches!(&cli.cmd, Cmd::Apply { session: Some(_), .. });
    let done = wall::guarded(json_mode, session, || dispatch(cli.cmd));
    if cfg!(unix) && watched {
        match done {
            Ok((out, code)) => wall::Answer::result(&out, code, json_mode),
            Err(e) => wall::Answer::error(&e, json_mode),
        }
        .give();
    }
    match done {
        Ok((out, code)) => {
            if json_mode {
                let mut j = out.json;
                if let Value::Object(m) = &mut j {
                    m.entry("ok").or_insert(json!(true));
                }
                print_reply(&format!("{j}\n"));
            } else {
                print_reply(&out.text);
            }
            ExitCode::from(code)
        }
        Err(e) => {
            if json_mode {
                print_reply(&format!("{}\n", e.to_json()));
            }
            wall::answer(None);
            eprintln!("{e}");
            ExitCode::from(e.exit.code())
        }
    }
}
