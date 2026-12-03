//! `meshforge`: command-line front end of the meshforge modelling kernel.
//!
//! `apply`, `info`, `validate` and `ops` print one JSON object on stdout by
//! default (`--text` for humans; `apply` is always JSON); `preview`, `weights`
//! and `transfer` print text, or JSON with `--json`. Diagnostics go to
//! stderr. Exit codes:
//! 0 ok, 1 command error, 2 usage error. See docs/cli.md.
#![forbid(unsafe_code)]

mod apidoc;
mod b64;
mod commands;
mod error;
mod face;
mod hair;
mod hair_h2;
mod hair_render;
mod hints;
mod inspect;
mod limits;
mod load;
mod objwrite;
mod render;
mod run;
mod session_file;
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
  meshforge ops                                       list every JSON command with its fields
  meshforge apply crate.json -o out/crate.glb         run a batch, write the GLB
  meshforge apply crate.json --dry-run                validate + counts/bbox, write nothing
  cat steps.json | meshforge apply - --session crate.mfs
  meshforge apply --session crate.mfs -e '{\"op\":\"extrude\",\"object\":\"crate\",\"distance\":0.1}'
  meshforge preview crate.mfs -o out/crate.png --wireframe
  meshforge info crate.mfs                            per-object counts and bbox (JSON; --text for humans)
  meshforge validate chair.glb --text
  meshforge weights body.glb --skeleton-from rig.glb --out skinned.glb
  meshforge transfer skinned.glb jacket.glb --out jacket_skinned.glb

Exit codes: 0 ok, 1 command error (incl. unreadable files; JSON error on stdout), 2 usage error.
'apply', 'info', 'validate' and 'ops' print one JSON object on stdout (--text for humans);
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
omits it gets --object, or the session's only object. --session FILE.mfs keeps quads, names,
ids, selections and undo history between calls (a GLB round trip triangulates).
'meshforge ops' lists every command."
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
        /// Apply in memory and report counts/bbox, but write nothing (no -o, no export paths, no session save).
        #[arg(long)]
        dry_run: bool,
        /// Input .glb/.gltf/.obj to load first (repeatable). NAME=path names the object.
        #[arg(long = "in", short = 'i', value_name = "[NAME=]PATH")]
        inputs: Vec<String>,
        /// After the commands, write every object here (.glb; or .obj to keep quads).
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
        /// Keep export_glb's base64 in the reply when it has no path (elided by default).
        #[arg(long)]
        keep_base64: bool,
    },
    /// Open-mouth corner roundness of a head GLB (docs/face-corner-target.md).
    #[command(after_help = "\
Examples:
  meshforge face-corner-metrics hero.glb
  meshforge face-corner-metrics game.glb --landmarks-from hero.glb --text

Poses: jawOpen at 0.5 and 0.8, the --preset expression and smile (from
/meshes/0/extras/hlab_expressions, when present). Per pose: corner opening angle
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
    /// Hair cards from guide strands: one card per clump, tier budget, shell clamp,
    /// head push-out, coverage fill, head + hair_{k}_{i} chain weights (JSON report).
    #[command(after_help = "\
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
    /// Hair card metrics of any card GLB (ours or another tool's bake).
    #[command(after_help = "\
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
    /// Write a synthetic groom (guides, scalp, head GLB) for tests.
    #[command(after_help = "Examples:\n  meshforge hair-synth bob --out-dir testdata/hair --strands 150 --head-segments 24\n\nStyles: short, bob, centre-part, long.")]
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
    /// Hair cards on a real groom export (guides, scalp, template and cast GLBs) against its bake.
    #[command(after_help = "Examples:\n  meshforge hair-h2 styles/woman-long-straight --out res --tiers hero,game,phone --render\n\nThe folder holds guides.json, scalp.json, forge_asset.json, forge.log, cast.spec.json,\ntemplate_head.glb, template_bake.glb, hero.glb and game.glb. Writes <out>/<style>.h2.json;\n--render adds blind A/B council sheets in <out>/sheets and their key in <out>/key.")]
    /// Render-based bare scalp (as on the council sheets) of hlab's bake or a cards file.
    HairCoverage {
        /// hlab style folder.
        dir: String,
        /// Tiers (hero, game).
        #[arg(long, default_value = "hero,game")]
        tiers: String,
        /// Cards JSON instead of hlab's bake (positions mm, triangles, uvs, optional weights).
        #[arg(long)]
        cards: Option<String>,
        /// Write the JSON here.
        #[arg(long)]
        out: Option<String>,
    },
    HairH2 {
        /// Style folder.
        dir: String,
        /// Output directory.
        #[arg(long, default_value = ".")]
        out: String,
        /// Tiers (comma separated).
        #[arg(long, default_value = "hero,game,phone")]
        tiers: String,
        /// Timed runs per tier (median reported).
        #[arg(long, default_value_t = 3)]
        repeat: usize,
        /// Coverage raster resolution.
        #[arg(long, default_value_t = 768)]
        res: usize,
        /// Write council sheets.
        #[arg(long)]
        render: bool,
        /// `h2` (bands, parting guard, blended chain weights) or `h1`.
        #[arg(long, default_value = "h2")]
        variant: String,
        /// Also compare hero in the template frame.
        #[arg(long)]
        template: bool,
        /// Seed for the left/right draws (default: the clock).
        #[arg(long)]
        seed: Option<u64>,
        /// Hero triangle budget: `hlab` (the bake's own triangle count, like
        /// for like), `plan` (the tier's 25k) or a number.
        #[arg(long, default_value = "hlab")]
        hero_budget: String,
        /// Cross-card weight smoothing: `<radius mm>,<passes>,<all|guide>`
        /// (default: the variant's own).
        #[arg(long, default_value = "")]
        rig_smooth: String,
        /// Point tolerance for game and phone cards, mm (default: the variant's own).
        #[arg(long)]
        lod_tolerance: Option<f32>,
        /// Arc length from the card root over which the head hands over to
        /// the chains, mm (default: the variant's own).
        #[arg(long)]
        root_pin: Option<f32>,
        /// Fill reserve for game and phone (share of the segments).
        #[arg(long)]
        lod_fill: Option<f32>,
        /// Hairline/parting band for game and phone: `<spacing mm>,<length mm>[,<rows>]`.
        #[arg(long, default_value = "")]
        lod_band: String,
        /// Write each tier's cards as json (diagnostics).
        #[arg(long)]
        dump_cards: bool,
        /// Band cards start this share of the tile's length down it (all tiers).
        #[arg(long)]
        band_uv: Option<f32>,
        /// Cards no longer than this stay rigid to the head, mm (default: the variant's own).
        #[arg(long)]
        rigid_length: Option<f32>,
        /// Cross-card weight smoothing for game and phone (default: as --rig-smooth).
        #[arg(long, default_value = "")]
        rig_smooth_lod: String,
        /// Chain blend: `<k nearest>,<softening mm>` (default: the variant's own).
        #[arg(long, default_value = "")]
        chain_blend: String,
        /// Guide/fill cards skip this share of their tile's sparse root end (game, phone).
        #[arg(long)]
        lod_uv_skip: Option<f32>,
        /// The same for hero.
        #[arg(long)]
        hero_uv_skip: Option<f32>,
        /// Hair on the head holds to it: `<d0 mm>,<d1 mm>,<strength>` (default: the variant's own).
        #[arg(long, default_value = "")]
        skull_hold: String,
        /// Fill reserve for hero (share of the segments).
        #[arg(long)]
        hero_fill: Option<f32>,
        /// Head share below chain roots moved this many segments up (default: the variant's own).
        #[arg(long)]
        head_shift: Option<f32>,
        /// Fill gaps seen along the view axes too.
        #[arg(long)]
        fill_views: bool,
        /// Near the root, cards take their chains from their root: `<a0 mm>,<a1 mm>`.
        #[arg(long, default_value = "")]
        root_bind: String,
        /// Crown hold `<full mm>,<free mm>[,<strength>]` below the top root: held above full, free below free.
        #[arg(long, default_value = "")]
        crown_hold: String,
        /// Chain field width, mm: mix the 8 nearest chains by a Gaussian in distance.
        #[arg(long)]
        chain_sigma: Option<f32>,
    },
    /// Benchmark hair cards on every synthetic style and tier: time, metrics, renders.
    #[command(after_help = "Examples:\n  meshforge hair-bench --out-dir bench-results/hair --repeat 5")]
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
        /// Shoulder weighting: heat (default) or hlab (hlab's falloff, for
        /// bodies that ship hlab's shoulder correctives).
        #[arg(long, value_name = "STYLE", default_value = "heat", value_parser = ["heat", "hlab"])]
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

Input: a session (.mfs) or a model (.glb/.gltf/.obj). Views: front (camera on +Z), back,
side/right (+X), left, iso/three-quarter, top (+Y), bottom; tiled 2 per row (2x2 for 4).
Shading uses the normals the GLB export writes (default: export_glb's default, auto with
hard edges above 30 degrees), so the sheet looks like the asset in the game; --shading flat
shows the facets. The reply reports \"shading\" (and \"angle_deg\").
Faces are coloured by their material (set_material, or the file's glTF materials; others grey).
A depth cue darkens surfaces farther along the view axis and outlines depth jumps, so stacked
parts read apart from above (--no-depth-cue turns it off).
Visible back faces are drawn as a magenta/black diagonal hatch, on any material (no material
colour looks like it): flipped normals, an inside-out extrusion, or open geometry seen from
inside. The reply counts them: \"back_faces_visible\" (triangles with real visible area,
summed over views; specks along silhouettes are left out), \"back_face_pixels\" (their
visible pixels) and \"back_faces_by_view\"; a clean closed prop has 0. --no-materials draws every face grey.
Selected faces are orange (selected vertices: yellow dots). Objects with a modifier stack are
drawn evaluated, as exported; --cage draws their own meshes (and their selection) instead. The gizmo shows X red, Y green, Z blue."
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
        /// Normals to shade with, as export_glb's "normals": auto, flat, smooth or keep
        /// (default: what a plain export writes, i.e. auto at 30 degrees).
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
    },
    /// List every command of the JSON command API, with fields and an example. Alias: commands.
    #[command(
        visible_alias = "commands",
        after_help = "Examples:\n  meshforge ops                 JSON: every op with typed fields, the selector keys, error codes\n  meshforge ops extrude         one op\n  meshforge ops --text          human-readable list"
    )]
    Ops {
        /// Show one op in detail.
        op: Option<String>,
    },
}

fn render_preview(
    file: &str,
    out: &str,
    opts: render::RenderOptions,
    objects: Vec<String>,
    commands: Option<String>,
    uv: Option<String>,
) -> CliResult<Out> {
    render::check_png_path(out)?;
    let mut session = if file.to_ascii_lowercase().ends_with(".mfs") {
        if !std::path::Path::new(file).exists() {
            return Err(CliError::io(format!("session '{file}' does not exist"))
                .hint("create it with 'meshforge apply ... --session FILE.mfs'"));
        }
        session_file::SessionFile::open(file)?.1
    } else {
        let f = load::read_model(file)?;
        let mut s = meshforge::command::Session::new();
        load::load_into(&mut s, &f, &load::stem(file))?;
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
    let names = if objects.is_empty() {
        session.objects().iter().map(|o| o.name.clone()).collect()
    } else {
        objects
    };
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
    let views: Vec<&str> = opts.views.iter().map(|v| v.name()).collect();
    let back_note = if png.back_faces_visible > 0 {
        format!(
            "; {} visible back faces ({} px, hatched): flipped normals or open geometry seen from inside",
            png.back_faces_visible, png.back_face_pixels
        )
    } else {
        String::new()
    };
    let mut j = json!({"file": file, "out": out, "width": png.width, "height": png.height, "bytes": png.bytes.len(),
            "triangles": png.triangles, "views": views, "objects": names,
            "shading": opts.shading.name(), "angle_deg": opts.shading.angle_deg(),
            "highlight": opts.highlight, "wireframe": opts.wireframe, "depth_cue": opts.depth_cue,
            "materials": opts.materials,
            "modifiers": if opts.cage { "cage" } else { "evaluated" },
            "ms": (ms * 10.0).round() / 10.0});
    if let Some(o) = j.as_object_mut() {
        o.extend(png.back_faces_json());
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

fn shading_label(s: render::Shading) -> String {
    match s.angle_deg() {
        Some(a) => format!("{} {a} deg", s.name()),
        None => s.name().to_string(),
    }
}

fn dispatch(cmd: Cmd) -> CliResult<Out> {
    match cmd {
        Cmd::Apply {
            commands,
            exprs,
            session,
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
            keep_base64,
        } => run::run(run::RunArgs {
            commands,
            exprs,
            session,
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
            keep_base64,
        }),
        Cmd::Info { file } => inspect::info(&file),
        Cmd::FaceCornerMetrics { file, prim, preset, landmarks_from } => {
            face::face_corner_metrics(&file, prim, &preset, landmarks_from.as_deref())
        }
        Cmd::Validate { file } => inspect::validate(&file),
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
        Cmd::HairMetrics { cards, guides, scalp, head, object, res } => {
            hair::metrics(&cards, guides.as_deref(), &scalp, head.as_deref(), &object, res)
        }
        Cmd::HairSynth { style, out_dir, strands, per_clump, head_segments } => {
            hair::synth(&style, &out_dir, strands, per_clump, head_segments)
        }
        Cmd::HairBench { out_dir, repeat, strands, res } => hair::bench(&out_dir, repeat, strands, res),
        Cmd::HairCoverage { dir, tiers, cards, out } => hair_h2::coverage(&hair_h2::CovArgs {
            dir,
            tiers: tiers.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
            cards,
            out,
        }),
        Cmd::HairH2 { dir, out, tiers, repeat, res, render, variant, template, seed, hero_budget, rig_smooth, lod_tolerance, root_pin, lod_fill, lod_band, dump_cards, band_uv, rigid_length, rig_smooth_lod, chain_blend, lod_uv_skip, hero_uv_skip, skull_hold, hero_fill, head_shift, fill_views, root_bind, crown_hold, chain_sigma } => hair_h2::run(&hair_h2::H2Args {
            dir,
            out,
            tiers: tiers.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
            repeat,
            res,
            render,
            variant,
            template,
            seed,
            hero_budget,
            rig_smooth,
            lod_tolerance,
            root_pin,
            lod_fill,
            lod_band,
            dump_cards,
            band_uv,
            rigid_length,
            rig_smooth_lod,
            chain_blend,
            lod_uv_skip,
            hero_uv_skip,
            skull_hold,
            hero_fill,
            head_shift,
            fill_views,
            root_bind,
            crown_hold,
            chain_sigma,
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
            uv,
            object,
            commands,
        } => {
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
                depth_cue: !no_depth_cue,
                materials: !no_materials,
            };
            render_preview(&file, &out, opts, object, commands, uv)
        }
        Cmd::Ops { op } => commands::commands(op.as_deref()),
    }
}

fn print_stdout(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(s.as_bytes());
    let _ = o.flush();
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let wants_json = !args.iter().any(|a| a == "--text")
        && args.iter().any(|a| {
            matches!(
                a.as_str(),
                "--json" | "apply" | "run" | "info" | "validate" | "ops" | "commands"
            )
        });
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
                print_stdout(&format!("{}\n", err.to_json()));
            }
            eprint!("{msg}");
            return ExitCode::from(2);
        }
    };
    let json_mode = match cli.cmd {
        Cmd::Apply { .. } => true,
        Cmd::Info { .. } | Cmd::Validate { .. } | Cmd::Ops { .. } => !cli.text,
        _ => cli.json,
    };
    match dispatch(cli.cmd) {
        Ok(out) => {
            if json_mode {
                let mut j = out.json;
                if let Value::Object(m) = &mut j {
                    m.entry("ok").or_insert(json!(true));
                }
                print_stdout(&format!("{j}\n"));
            } else {
                print_stdout(&out.text);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if json_mode {
                print_stdout(&format!("{}\n", e.to_json()));
            }
            eprintln!("{e}");
            ExitCode::from(e.exit.code())
        }
    }
}
