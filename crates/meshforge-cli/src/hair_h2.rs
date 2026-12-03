//! `meshforge hair-h2`: hair cards on a real groom export (hlab's format:
//! `guides.json`, `scalp.json`, `forge_asset.json`, `forge.log`,
//! `template_head.glb`, `template_bake.glb`, the cast `hero.glb` and
//! `game.glb`, `cast.spec.json`), measured against the groom's own bake.
//!
//! - **Fit**: the template head is fitted to the cast head with an affine
//!   map (least-squares ICP); guides and scalp move with it, the scalp is
//!   snapped onto the cast head, and our cards are built there with the
//!   cast's upper body as the push-out surface and the cast's skeleton
//!   (its head bone and `hair_{k}_{i}` chains) as the rig.
//! - **Measure**: ours and the bake through the same metrics: alpha-tested
//!   coverage (whole scalp, parting band, hairline band, speckles), stray
//!   cards against the guides (8 and 15 mm) and against the hair's mass,
//!   crossings, overdraw, chain stability and the mid-run flare under a
//!   verlet run clip (gravity and collision only). Hero also in the
//!   template frame against `template_bake.glb`.
//! - **Render** (`--render`): blind A/B council sheets on the clothed cast
//!   person, left/right randomised per sheet, the key in a separate file.

use crate::error::{read_file, write_file, CliError, CliResult};
use crate::hair_render::{self as hr, Camera, Item, Shade, Sheet};
use crate::render::png::encode_rgb;
use crate::Out;
use meshforge::hair::alpha::{self, Texture, TexturedCards};
use meshforge::hair::fit::{self, Affine};
use meshforge::hair::motion::{self, ChainRig};
use meshforge::hair::physics::{Collider, Colliders, HeadClip, PhysicsOptions};
use meshforge::hair::{
    self, cards_from_guides, AtlasTile, BandOptions, CardOptions, Guides, HairCards, RigOptions, Scalp, Tier, TileKind,
    TriSurface,
};
use meshforge::io::gltf::{self, RawPrimitive};
use meshforge::math::{add, dot, length, normalize, scale, sub, Point3};
use meshforge::Skeleton;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Instant;

#[path = "hair_cov.rs"]
mod cov;

/// Arguments of `hair-h2`.
pub struct H2Args {
    pub dir: String,
    pub out: String,
    pub tiers: Vec<String>,
    pub repeat: usize,
    pub res: usize,
    pub render: bool,
    pub variant: String,
    pub template: bool,
    pub seed: Option<u64>,
    pub hero_budget: String,
    /// Cross-card weight smoothing override: `<radius mm>,<passes>,<all|guide>`
    /// (empty: the variant's own).
    pub rig_smooth: String,
    /// Point tolerance override for game and phone, mm (None: the variant's own).
    pub lod_tolerance: Option<f32>,
    /// Root pin override, mm (None: the variant's own).
    pub root_pin: Option<f32>,
    /// Game/phone fill reserve override (share of the segments).
    pub lod_fill: Option<f32>,
    /// Game/phone hairline band override: `<spacing mm>,<length mm>[,<rows>]`.
    pub lod_band: String,
    /// Write each tier's cards (positions, triangles, card kinds) as json
    /// next to the report (diagnostics; derived from the inputs, keep off-repo).
    pub dump_cards: bool,
    /// Band card UV start on the tile (share of its length; None: the variant's own).
    pub band_uv: Option<f32>,
    /// Rigid card length override, mm (None: the variant's own).
    pub rigid_length: Option<f32>,
    /// Cross-card smoothing for game and phone (sparser cards), as
    /// `--rig-smooth` (empty: the same as hero).
    pub rig_smooth_lod: String,
    /// Chain blend override: `<k>,<soft mm>` (empty: the variant's own).
    pub chain_blend: String,
    /// Guide/fill UV root skip for game and phone (share of the tile; None: the variant's own).
    pub lod_uv_skip: Option<f32>,
    /// Guide/fill UV root skip for hero.
    pub hero_uv_skip: Option<f32>,
    /// Skull hold `<d0 mm>,<d1 mm>,<strength>` (empty: the variant's own).
    pub skull_hold: String,
    /// Hero fill reserve override (share of the segments).
    pub hero_fill: Option<f32>,
    /// Head share shift (segments; None: the variant's own).
    pub head_shift: Option<f32>,
    /// Fill gaps seen along the view axes too.
    pub fill_views: bool,
    /// Root binding `<a0 mm>,<a1 mm>` (empty: the variant's own).
    pub root_bind: String,
    /// Crown hold `<full mm>,<free mm>[,<strength>]` below the top root (empty: the variant's own).
    pub crown_hold: String,
    /// Chain field width, mm (None: the variant's own).
    pub chain_sigma: Option<f32>,
}

type W4 = ([u16; 4], [f32; 4]);

fn r2(x: f32) -> Value {
    if x.is_finite() {
        json!((x as f64 * 100.0).round() / 100.0)
    } else {
        Value::Null
    }
}

fn cerr(m: impl Into<String>) -> CliError {
    CliError::command("hair-h2", m)
}

// ---------------------------------------------------------------- GLB --

struct Glb {
    json: Value,
    bytes: Vec<u8>,
    bin: (usize, usize),
}

impl Glb {
    fn load(path: &str) -> CliResult<Glb> {
        let bytes = read_file(path)?;
        if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
            return Err(cerr(format!("{path}: not a .glb")));
        }
        let u = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]) as usize;
        let jl = u(12);
        let json: Value = serde_json::from_slice(&bytes[20..20 + jl]).map_err(|e| cerr(format!("{path}: {e}")))?;
        let bo = 20 + jl;
        let bin = if bo + 8 <= bytes.len() { (bo + 8, u(bo)) } else { (0, 0) };
        Ok(Glb { json, bytes, bin })
    }

    fn mat_name(&self, i: u64) -> String {
        self.json["materials"][i as usize]["name"].as_str().unwrap_or("").to_string()
    }

    /// (mesh, prim, material name) of every primitive.
    fn prims(&self) -> Vec<(usize, usize, String)> {
        let mut v = Vec::new();
        for (mi, m) in self.json["meshes"].as_array().into_iter().flatten().enumerate() {
            for (pi, p) in m["primitives"].as_array().into_iter().flatten().enumerate() {
                v.push((mi, pi, p["material"].as_u64().map(|i| self.mat_name(i)).unwrap_or_default()));
            }
        }
        v
    }

    fn prim(&self, material: &str, nth: usize) -> Option<(usize, usize)> {
        self.prims().into_iter().filter(|p| p.2 == material).nth(nth).map(|p| (p.0, p.1))
    }

    fn parts(&self, mp: (usize, usize)) -> BTreeMap<String, (usize, usize)> {
        let mut m = BTreeMap::new();
        if let Some(o) = self.json["meshes"][mp.0]["primitives"][mp.1]["extras"]["hlab_parts"].as_object() {
            for (k, v) in o {
                if let (Some(a), Some(b)) = (v[0].as_u64(), v[1].as_u64()) {
                    m.insert(k.clone(), (a as usize, b as usize));
                }
            }
        }
        m
    }

    fn raw(&self, mp: (usize, usize)) -> CliResult<RawPrimitive> {
        gltf::read_primitive(&self.bytes, mp.0, mp.1).map_err(|e| cerr(format!("primitive {mp:?}: {e}")))
    }

    fn material(&self, name: &str) -> Option<&Value> {
        self.json["materials"].as_array()?.iter().find(|m| m["name"].as_str() == Some(name))
    }

    fn texture_image(&self, tex: u64) -> Option<usize> {
        let t = &self.json["textures"][tex as usize];
        t["source"]
            .as_u64()
            .or_else(|| t["extensions"]["EXT_texture_webp"]["source"].as_u64())
            .map(|x| x as usize)
    }

    /// Decodes a WebP image to RGBA (other formats: `None`).
    fn image(&self, idx: usize) -> Option<Texture> {
        let im = &self.json["images"][idx];
        if im["mimeType"].as_str() != Some("image/webp") {
            return None;
        }
        let bv = &self.json["bufferViews"][im["bufferView"].as_u64()? as usize];
        let off = self.bin.0 + bv["byteOffset"].as_u64().unwrap_or(0) as usize;
        let len = bv["byteLength"].as_u64()? as usize;
        let data = self.bytes.get(off..off + len)?;
        let mut dec = image_webp::WebPDecoder::new(std::io::Cursor::new(data)).ok()?;
        let (w, h) = dec.dimensions();
        let has_a = dec.has_alpha();
        let mut buf = vec![0u8; dec.output_buffer_size()?];
        dec.read_image(&mut buf).ok()?;
        let rgba = if has_a {
            buf
        } else {
            buf.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect()
        };
        Some(Texture { width: w, height: h, rgba })
    }

    fn base_texture(&self, material: &str) -> Option<Texture> {
        let t = self.material(material)?["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64()?;
        self.image(self.texture_image(t)?)
    }

    /// Skin joint names in joint order (skin 0).
    fn joint_names(&self) -> Vec<String> {
        self.json["skins"][0]["joints"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|n| self.json["nodes"][n.as_u64().unwrap_or(0) as usize]["name"].as_str().unwrap_or("").to_string())
            .collect()
    }
}

fn attr<'a>(raw: &'a RawPrimitive, name: &str) -> &'a [f32] {
    raw.attribute(name).unwrap_or(&[])
}

fn positions(raw: &RawPrimitive) -> Vec<Point3> {
    attr(raw, "POSITION").chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
}

fn tris_of(raw: &RawPrimitive) -> Vec<[u32; 3]> {
    raw.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
}

/// Cards (or any mesh) with UVs and skin weights.
#[derive(Clone, Default)]
struct CardSet {
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    uvs: Vec<[f32; 2]>,
    w: Vec<W4>,
}

/// Vertices of `raw` passing `keep_v` and triangles (wholly of those)
/// passing `keep_t` (on their UVs); joints remapped through `jmap`.
fn extract(raw: &RawPrimitive, keep_v: &dyn Fn(usize) -> bool, keep_t: &dyn Fn([[f32; 2]; 3]) -> bool, jmap: &[u16]) -> CardSet {
    let p = positions(raw);
    let uv: Vec<[f32; 2]> = attr(raw, "TEXCOORD_0").chunks_exact(2).map(|c| [c[0], c[1]]).collect();
    let j = attr(raw, "JOINTS_0");
    let w = attr(raw, "WEIGHTS_0");
    let mut map = vec![u32::MAX; p.len()];
    let mut out = CardSet::default();
    for t in tris_of(raw) {
        let tuv = t.map(|v| uv.get(v as usize).copied().unwrap_or([0.0; 2]));
        if !t.iter().all(|&v| keep_v(v as usize)) || !keep_t(tuv) {
            continue;
        }
        let mut nt = [0u32; 3];
        for k in 0..3 {
            let v = t[k] as usize;
            if map[v] == u32::MAX {
                map[v] = out.pos.len() as u32;
                out.pos.push(p[v]);
                out.uvs.push(uv.get(v).copied().unwrap_or([0.0; 2]));
                let mut jj = [0u16; 4];
                let mut ww = [0.0f32; 4];
                for c in 0..4 {
                    if let (Some(&jf), Some(&wf)) = (j.get(v * 4 + c), w.get(v * 4 + c)) {
                        jj[c] = jmap.get(jf as usize).copied().unwrap_or(0);
                        ww[c] = wf;
                    }
                }
                if ww.iter().sum::<f32>() <= 0.0 {
                    ww[0] = 1.0;
                }
                out.w.push((jj, ww));
            }
            nt[k] = map[v];
        }
        out.tris.push(nt);
    }
    out
}

fn surface(raw: &RawPrimitive) -> TriSurface {
    TriSurface {
        positions: positions(raw),
        triangles: tris_of(raw),
    }
}

fn merge(a: &TriSurface, b: &TriSurface) -> TriSurface {
    let mut o = a.clone();
    let base = o.positions.len() as u32;
    o.positions.extend_from_slice(&b.positions);
    o.triangles.extend(b.triangles.iter().map(|t| t.map(|v| v + base)));
    o
}

fn bbox(p: &[Point3]) -> (Point3, Point3) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for q in p {
        for k in 0..3 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    (lo, hi)
}

// -------------------------------------------------------------- atlas --

/// hlab's forge layout at 2048 (12 full-height strips, then 8 hairline
/// tiles in the last column), with each tile's card width and length from
/// `forge_asset.json`. `game`: the layout scaled into the 512 groom tile at
/// (0, 0) of a 1024 map.
fn tiles(asset: &Value, game: bool) -> Vec<AtlasTile> {
    let t = asset["atlas"]["tiles"].as_array().cloned().unwrap_or_default();
    let mut rects: Vec<(TileKind, [f32; 4])> = Vec::new();
    let px = |x0: f32, y0: f32, x1: f32, y1: f32| -> [f32; 4] {
        if game {
            [x0 / 4096.0, y0 / 4096.0, x1 / 4096.0, y1 / 4096.0]
        } else {
            [x0 / 2048.0, y0 / 2048.0, x1 / 2048.0, y1 / 2048.0]
        }
    };
    let inset = 3.0;
    let mut x = 0.0f32;
    for (n, kind, w) in [(3, TileKind::Dense, 208.0), (4, TileKind::Clump, 136.0), (2, TileKind::Edge, 136.0), (3, TileKind::Fly, 96.0)] {
        for _ in 0..n {
            rects.push((kind, px(x + inset, 0.0, x + w - inset, 2048.0)));
            x += w;
        }
    }
    for i in 0..8 {
        rects.push((TileKind::Hairline, px(1728.0 + inset, 256.0 * i as f32 + inset, 2048.0 - inset, 256.0 * (i + 1) as f32 - inset)));
    }
    rects
        .iter()
        .enumerate()
        .map(|(i, &(kind, rect))| {
            let ti = t.get(i);
            AtlasTile {
                kind: ti.and_then(|v| v["kind"].as_str()).and_then(TileKind::parse).unwrap_or(kind),
                rect,
                width: ti.and_then(|v| v["card_width_mm"].as_f64()).unwrap_or(10.0) as f32 / 1000.0,
                length: ti.and_then(|v| v["card_length_mm"].as_f64()).unwrap_or(500.0) as f32 / 1000.0,
            }
        })
        .collect()
}

fn in_groom_tile(t: [[f32; 2]; 3]) -> bool {
    let c = [(t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][1] + t[1][1] + t[2][1]) / 3.0];
    c[0] < 0.5 && c[1] < 0.5
}

// ------------------------------------------------------------- inputs --

struct Inputs {
    style: String,
    guides: Guides,
    scalp: Scalp,
    asset: Value,
    spec: Value,
    forge_log: String,
    t_head: TriSurface,
    t_bake: CardSet,
    t_tex: Option<Texture>,
    // Cast person.
    sk: Skeleton,
    head_bone: String,
    head: TriSurface,
    body: TriSurface,
    hero: Glb,
    game: Glb,
    jmap_hero: Vec<u16>,
    jmap_game: Vec<u16>,
    hero_hair: CardSet,
    hero_tex: Option<Texture>,
    hero_tint: [f32; 3],
    game_hair: CardSet,
    game_tex: Option<Texture>,
    game_tint: [f32; 3],
}

fn jmap(names: &[String], sk: &Skeleton) -> Vec<u16> {
    names.iter().map(|n| sk.find(n).unwrap_or(0)).collect()
}

fn tint_of(mat: Option<&Value>) -> [f32; 3] {
    let g = mat.map(|m| &m["extras"]["hlab_groom"]);
    let col = g.and_then(|g| g["color"].as_array()).map(|a| a.iter().map(|x| x.as_f64().unwrap_or(1.0) as f32).collect::<Vec<_>>());
    let neu = g.and_then(|g| g["neutral_srgb"].as_array()).map(|a| a.iter().map(|x| hr::lin(x.as_f64().unwrap_or(1.0) as f32)).collect::<Vec<_>>());
    match (col, neu) {
        (Some(c), Some(n)) if c.len() >= 3 && n.len() >= 3 => [c[0] / n[0].max(1e-4), c[1] / n[1].max(1e-4), c[2] / n[2].max(1e-4)],
        _ => [1.0; 3],
    }
}

fn load_inputs(dir: &str) -> CliResult<Inputs> {
    let f = |n: &str| format!("{dir}/{n}");
    let guides = hair::json::read_guides(&read_file(&f("guides.json"))?).map_err(|e| cerr(e.to_string()))?;
    let scalp = hair::json::read_scalp(&read_file(&f("scalp.json"))?).map_err(|e| cerr(e.to_string()))?;
    let asset: Value = serde_json::from_slice(&read_file(&f("forge_asset.json"))?).map_err(|e| cerr(e.to_string()))?;
    let spec: Value = serde_json::from_slice(&read_file(&f("cast.spec.json"))?).unwrap_or(Value::Null);
    let forge_log = String::from_utf8_lossy(&read_file(&f("forge.log")).unwrap_or_default()).into_owned();
    let style = std::path::Path::new(dir).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();

    let th = Glb::load(&f("template_head.glb"))?;
    let t_head = surface(&th.raw(th.prim("skin", 0).ok_or_else(|| cerr("template skin"))?)?);
    let tb = Glb::load(&f("template_bake.glb"))?;
    let tbp = tb.prim("groom", 0).ok_or_else(|| cerr("template groom"))?;
    let t_bake = extract(&tb.raw(tbp)?, &|_| true, &|_| true, &[]);
    let t_tex = tb.base_texture("groom");

    let hero = Glb::load(&f("hero.glb"))?;
    let scene = gltf::import(&hero.bytes).map_err(|e| cerr(format!("hero.glb: {e}")))?;
    let sk = scene.skeletons.first().cloned().ok_or_else(|| cerr("hero.glb has no skeleton"))?;
    let head_bone = if sk.find("mixamorig:Head").is_some() { "mixamorig:Head".to_string() } else { "Head".to_string() };
    let jmap_hero = jmap(&hero.joint_names(), &sk);
    // The head skin is the second `skin` primitive; the body the first.
    let head = surface(&hero.raw(hero.prim("skin", 1).ok_or_else(|| cerr("hero head skin"))?)?);
    let mut body = surface(&hero.raw(hero.prim("skin", 0).ok_or_else(|| cerr("hero body skin"))?)?);
    if let Some(g) = hero.prim("garments", 0) {
        body = merge(&body, &surface(&hero.raw(g)?));
    }
    let gp = hero.prim("groom", 0).ok_or_else(|| cerr("hero groom"))?;
    let parts = hero.parts(gp);
    let (gs, gc) = parts.get("groom").copied().unwrap_or((0, usize::MAX));
    let hero_hair = extract(&hero.raw(gp)?, &|v| v >= gs && v < gs.saturating_add(gc), &|_| true, &jmap_hero);
    let hero_tex = hero.base_texture("groom");
    let hero_tint = tint_of(hero.material("groom"));

    let game = Glb::load(&f("game.glb"))?;
    let jmap_game = jmap(&game.joint_names(), &sk);
    let hp = game.prim("hair", 0).ok_or_else(|| cerr("game hair"))?;
    let game_hair = extract(&game.raw(hp)?, &|_| true, &in_groom_tile, &jmap_game);
    let game_tex = game.base_texture("hair");
    // The game map is drawn tinted already (no tint in its material).
    let game_tint = tint_of(game.material("hair"));
    Ok(Inputs {
        style,
        guides,
        scalp,
        asset,
        spec,
        forge_log,
        t_head,
        t_bake,
        t_tex,
        sk,
        head_bone,
        head,
        body,
        hero,
        game,
        jmap_hero,
        jmap_game,
        hero_hair,
        hero_tex,
        hero_tint,
        game_hair,
        game_tex,
        game_tint,
    })
}

/// Head region of a full-body surface: above `top - 0.15 m` scaled to a
/// 1.75 m body (about the mouth).
fn head_region(s: &TriSurface, height: f32) -> TriSurface {
    let (_, hi) = bbox(&s.positions);
    fit::above(s, hi[1] - 0.15 * height / 1.75)
}

// ---------------------------------------------------------- colliders --

/// Colliders from the cast body: a head sphere (moves with the head), a
/// neck capsule and spheres fitted just inside the skin and clothes where
/// the hair reaches (one per 5 cm cell, radius 4 cm), moving with the body.
fn colliders(head: &TriSurface, body: &TriSurface, eye_y: f32, low_y: f32, axis: Point3, neck: Point3, headb: Point3) -> Colliders {
    let up: Vec<Point3> = head.positions.iter().copied().filter(|p| p[1] > eye_y - 0.02).collect();
    let n = up.len().max(1) as f32;
    let c = scale(up.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / n);
    let mut d: Vec<f32> = up.iter().map(|&p| length(sub(p, c))).collect();
    d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let r = d.get(d.len() / 2).copied().unwrap_or(0.08) * 0.93;
    let mut cols = Colliders {
        head: vec![Collider::Sphere { center: c, radius: r }],
        body: vec![Collider::Capsule { a: neck, b: headb, radius: 0.045 }],
    };
    // Vertex normals of the body.
    let mut vn = vec![[0.0f32; 3]; body.positions.len()];
    for t in &body.triangles {
        let p = t.map(|v| body.positions[v as usize]);
        let f = meshforge::math::cross(sub(p[1], p[0]), sub(p[2], p[0]));
        for &v in t {
            vn[v as usize] = add(vn[v as usize], f);
        }
    }
    let cell = 0.05f32;
    let mut cells: BTreeMap<(i32, i32, i32), (Point3, Point3, u32)> = BTreeMap::new();
    for (i, &p) in body.positions.iter().enumerate() {
        if p[1] < low_y - 0.05 || p[1] > eye_y - 0.08 {
            continue;
        }
        let hd = ((p[0] - axis[0]).powi(2) + (p[2] - axis[2]).powi(2)).sqrt();
        if hd > 0.32 {
            continue;
        }
        let k = ((p[0] / cell).floor() as i32, (p[1] / cell).floor() as i32, (p[2] / cell).floor() as i32);
        let e = cells.entry(k).or_insert(([0.0; 3], [0.0; 3], 0));
        e.0 = add(e.0, p);
        e.1 = add(e.1, normalize(vn[i]));
        e.2 += 1;
    }
    for (_, (sp, sn, cnt)) in cells {
        if cnt < 6 {
            continue;
        }
        let m = scale(sp, 1.0 / cnt as f32);
        let nn = normalize(sn);
        if nn == [0.0; 3] {
            continue;
        }
        let rr = 0.04;
        cols.body.push(Collider::Sphere { center: sub(m, scale(nn, rr)), radius: rr });
    }
    cols
}

struct RunCtx {
    rig: ChainRig,
    nbones: usize,
    cols: Colliders,
    clip: HeadClip,
    popts: PhysicsOptions,
}

// ------------------------------------------------------------ metrics --

#[allow(clippy::too_many_arguments)]
fn measure(
    set: &CardSet,
    tex: Option<&Texture>,
    guides: &Guides,
    scalp: &Scalp,
    head: &TriSurface,
    run: Option<&RunCtx>,
    res: usize,
    band_w: f32,
    budget: Option<(u32, u32)>,
) -> (Value, Option<motion::RunResult>) {
    let t0 = Instant::now();
    let (_, cards) = hair::metrics::card_ids(set.pos.len(), &set.tris);
    let tc = TexturedCards { positions: &set.pos, triangles: &set.tris, uvs: &set.uvs, texture: tex, cutoff: 0.33 };
    let cov_a = alpha::alpha_coverage(scalp, Some(head), &tc, res, band_w);
    let cov_g = alpha::alpha_coverage(scalp, Some(head), &TexturedCards { texture: None, ..tc }, res, band_w);
    let band = |b: &alpha::BandCoverage| {
        json!({"wanted_px": b.wanted_px, "bare_px": b.bare_px, "bare_pct": r2(b.bare_pct), "see_through_pct": r2(b.see_through_pct), "speckles": b.speckles, "bare_mm2": r2(b.bare_mm2)})
    };
    let cov = |c: &alpha::AlphaCoverage| {
        json!({"res": c.res, "mm_per_px": r2(c.mm_per_px), "total": band(&c.total), "parting": band(&c.parting), "hairline": band(&c.hairline),
            "views": c.views.iter().map(|(n, b)| json!({"view": n, "c": band(b)})).collect::<Vec<_>>(),
            "hairline_views": c.hairline_views.iter().map(|(n, b)| json!({"view": n, "c": band(b)})).collect::<Vec<_>>(),
            "bare_points": c.bare.iter().map(|(n, q)| json!([n, r2(q[0]*1e3), r2(q[1]*1e3), r2(q[2]*1e3)])).collect::<Vec<_>>(),
            "hairline_bare": c.hairline_bare.iter().map(|(n, q)| json!([n, r2(q[0]*1e3), r2(q[1]*1e3), r2(q[2]*1e3)])).collect::<Vec<_>>()})
    };
    let st8 = hair::metrics::stray_cards(guides, scalp, Some(head), &set.pos, &set.tris, 0.008);
    let st15 = hair::metrics::stray_cards(guides, scalp, Some(head), &set.pos, &set.tris, 0.015);
    let m8 = alpha::mass_strays(&set.pos, &set.tris, 0.008);
    let m15 = alpha::mass_strays(&set.pos, &set.tris, 0.015);
    let ix = hair::metrics::intersections(&set.pos, &set.tris, Some(head));
    let od = hair::metrics::overdraw(&set.pos, &set.tris, 256);
    let mut j = json!({
        "triangles": set.tris.len(), "cards": cards,
        "budget": budget.map(|b| json!({"triangles": b.0, "cards": b.1})),
        "coverage_alpha": cov(&cov_a), "coverage_geom": cov(&cov_g),
        "stray_guides": {"8mm": {"stray_cards": st8.stray_cards, "max_off_mm": r2(st8.max_off_mm)}, "15mm": {"stray_cards": st15.stray_cards, "max_off_mm": r2(st15.max_off_mm)}},
        "stray_mass": {"8mm": m8.stray_cards, "15mm": m15.stray_cards, "max_off_mm": r2(m8.max_off_mm)},
        "intersections": {"card_card_pairs": ix.card_card_pairs, "cards_crossing": ix.cards_crossing, "card_card_tri_pairs": ix.card_card_tri_pairs,
            "card_head_tris": ix.card_head_tris, "card_head_cards": ix.card_head_cards,
            "card_head_tris_above": ix.card_head_tris_above, "card_head_cards_above": ix.card_head_cards_above},
        "overdraw": {"mean": r2(od.mean), "p95_max": od.views.iter().map(|v| v.p95).max().unwrap_or(0), "views": od.views.iter().map(|v| json!({"view": v.view, "mean": r2(v.mean), "p95": v.p95})).collect::<Vec<_>>()},
    });
    let mut rr = None;
    if let Some(r) = run {
        let keep: Vec<usize> = {
            let w = r.clip.run_window();
            (0..6).map(|i| w.start + i * (w.end - w.start) / 6).collect()
        };
        j["weights_by_y"] = weight_stats(set, r.rig.head);
        let res = motion::run_cards(&r.rig, r.nbones, &set.pos, &set.tris, &set.w, &r.cols, &r.clip, &r.popts, r.clip.run_window(), 2, &keep);
        let p = &res.physics;
        let fl = &res.flare;
        j["physics"] = json!({"rigid": p.rigid, "chains": p.chains, "max_stretch_pct": r2(p.max_stretch_pct), "mean_stretch_pct": r2(p.mean_stretch_pct),
            "jitter_mm": r2(p.jitter_mm), "end_speed_mm_s": r2(p.end_speed_mm_s), "max_penetration_mm": r2(p.max_penetration_mm), "stable": p.stable});
        j["flare"] = json!({"cards": fl.cards, "vertices": fl.vertices, "frames": fl.frames, "mean_mm": r2(fl.mean_mm), "p95_mm": r2(fl.p95_mm),
            "max_mm": r2(fl.max_mm), "flared_cards": fl.flared_cards, "bound_mm": r2(fl.bound_mm),
            "groups": fl.groups.iter().map(|(g, n, p)| json!([g, n, r2(*p)])).collect::<Vec<_>>(),
            "worst": fl.worst.iter().map(|o| json!({"v": o.vertex, "card": o.card, "frame": o.frame, "mm": r2(o.mm), "own_mm": r2(o.own_mm),
                "nb_mm": r2(o.nb_mm), "nb": o.neighbours, "nb_moving": o.moving_neighbours, "rest": [r2(o.rest[0]*1e3), r2(o.rest[1]*1e3), r2(o.rest[2]*1e3)],
                "w": set.w.get(o.vertex as usize).map(|x| (0..4).filter(|&k| x.1[k] > 0.0).map(|k| json!([x.0[k], r2(x.1[k])])).collect::<Vec<_>>())})).collect::<Vec<_>>()});
        let ex = &res.excursion;
        j["excursion"] = json!({"frames": ex.frames, "over": ex.over, "max_over_mm": r2(ex.max_over_mm), "vertex": ex.vertex, "frame": ex.frame,
            "disp_mm": r2(ex.disp_mm), "reach_mm": r2(ex.reach_mm), "unbound": ex.unbound,
            "w": set.w.get(ex.vertex as usize).map(|x| (0..4).filter(|&k| x.1[k] > 0.0).map(|k| json!([x.0[k], r2(x.1[k])])).collect::<Vec<_>>()),
            "pos_mm": set.pos.get(ex.vertex as usize).map(|p| [r2(p[0]*1e3), r2(p[1]*1e3), r2(p[2]*1e3)])});
        rr = Some(res);
    }
    j["metrics_ms"] = json!(t0.elapsed().as_millis() as u64);
    (j, rr)
}

/// Skin weight statistics per 40 mm height band (diagnostics): vertices,
/// mean head weight, mean influences over 0.02, and roughness (mean L1
/// distance of a vertex's weights to the mean of up to 12 vertices of other
/// cards within 15 mm).
fn weight_stats(set: &CardSet, head: u16) -> Value {
    let (ids, _) = hair::metrics::card_ids(set.pos.len(), &set.tris);
    let mut vcard = vec![u32::MAX; set.pos.len()];
    for (t, &id) in set.tris.iter().zip(&ids) {
        for &v in t {
            vcard[v as usize] = id;
        }
    }
    let r = 0.015f32;
    let key = |p: Point3| [(p[0] / r).floor() as i32, (p[1] / r).floor() as i32, (p[2] / r).floor() as i32];
    let mut grid: std::collections::HashMap<[i32; 3], Vec<u32>> = std::collections::HashMap::new();
    for (v, &p) in set.pos.iter().enumerate() {
        if vcard[v] != u32::MAX {
            grid.entry(key(p)).or_default().push(v as u32);
        }
    }
    let dense = |x: &W4| -> BTreeMap<u16, f32> {
        let mut m = BTreeMap::new();
        for k in 0..4 {
            if x.1[k] > 0.0 {
                *m.entry(x.0[k]).or_insert(0.0) += x.1[k];
            }
        }
        m
    };
    let mut bands: BTreeMap<i32, (u32, f64, f64, f64)> = BTreeMap::new();
    for (v, &p) in set.pos.iter().enumerate() {
        if vcard[v] == u32::MAX || v >= set.w.len() {
            continue;
        }
        let k = key(p);
        let mut nb: Vec<(f32, u32)> = Vec::new();
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(l) = grid.get(&[k[0] + dx, k[1] + dy, k[2] + dz]) {
                        for &u in l {
                            if vcard[u as usize] != vcard[v] {
                                let d = length(sub(set.pos[u as usize], p));
                                if d <= r {
                                    nb.push((d, u));
                                }
                            }
                        }
                    }
                }
            }
        }
        nb.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        nb.truncate(12);
        let own = dense(&set.w[v]);
        let rough = if nb.is_empty() {
            0.0
        } else {
            let mut m: BTreeMap<u16, f32> = BTreeMap::new();
            for &(_, u) in &nb {
                for (b, x) in dense(&set.w[u as usize]) {
                    *m.entry(b).or_insert(0.0) += x / nb.len() as f32;
                }
            }
            let mut keys: Vec<u16> = own.keys().chain(m.keys()).copied().collect();
            keys.sort_unstable();
            keys.dedup();
            keys.iter().map(|b| (own.get(b).copied().unwrap_or(0.0) - m.get(b).copied().unwrap_or(0.0)).abs()).sum::<f32>()
        };
        let hw = own.get(&head).copied().unwrap_or(0.0);
        let infl = own.values().filter(|&&x| x > 0.02).count();
        let e = bands.entry(((p[1] * 1e3 / 40.0).floor() as i32) * 40).or_default();
        e.0 += 1;
        e.1 += hw as f64;
        e.2 += infl as f64;
        e.3 += rough as f64;
    }
    json!(bands
        .iter()
        .map(|(y, e)| {
            let n = e.0.max(1) as f64;
            json!([y, e.0, (e.1 / n * 100.0).round() / 100.0, (e.2 / n * 100.0).round() / 100.0, (e.3 / n * 1000.0).round() / 1000.0])
        })
        .collect::<Vec<_>>())
}

fn of_cards(c: &HairCards) -> CardSet {
    CardSet {
        pos: c.positions.clone(),
        tris: c.triangles.clone(),
        uvs: c.uvs.clone(),
        w: c.weights.clone(),
    }
}

/// hlab's forge timings from `forge.log`: (cards + atlas for hero, s;
/// whole groom run, s).
fn forge_times(log: &str) -> (Option<f32>, Option<f32>) {
    let t = |l: &str| -> Option<f32> {
        let a = l.find("[groom")? + 6;
        let b = l[a..].find("s]")? + a;
        l[a..b].trim().parse().ok()
    };
    let mut export = None;
    let mut hero = None;
    let mut done = None;
    for l in log.lines() {
        if l.contains("] export:") {
            export = t(l);
        } else if l.contains("] hero:") {
            hero = t(l);
        } else if l.contains("] done") {
            done = t(l);
        }
    }
    (hero.zip(export).map(|(h, e)| h - e), done)
}

/// The template eye point from `forge.log` ("eyes [x y z]").
fn forge_eyes(log: &str) -> Option<Point3> {
    let l = log.lines().find(|l| l.contains("eyes ["))?;
    let a = l.find("eyes [")? + 6;
    let b = l[a..].find(']')? + a;
    let v: Vec<f32> = l[a..b].split_whitespace().filter_map(|x| x.trim_end_matches('.').parse().ok()).collect();
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

/// Gap sample spacing, mm (env MF_FILL_SAMPLE for experiments; default 7: 3 adds fill that crosses on man, L44).
fn fill_sample_mm() -> f32 {
    std::env::var("MF_FILL_SAMPLE").ok().and_then(|v| v.parse().ok()).unwrap_or(7.0)
}

/// Loop A switch (hairline): `MF_HAIRLINE=bands` brings back the L45
/// hairline and parting bands, no baby cards and roots on the scalp.
fn hairline_bands() -> bool {
    std::env::var("MF_HAIRLINE").is_ok_and(|v| v == "bands")
}

/// Loop A attribution: `MF_LA_OFF=sink,baby,bands` turns single loop A
/// changes off (`bands`: keep the L45 bands).
fn la_off(what: &str) -> bool {
    std::env::var("MF_LA_OFF").is_ok_and(|v| v.split(',').any(|x| x.trim() == what))
}

/// Loop B attribution: `MF_LB_OFF=width,merge,flow,short,back` turns
/// single loop B changes off.
/// Loop C game builder (MF_PLACE=1): wide cards placed in shingled rows.
/// Widths and card counts are the bake's game medians per style
/// (hairstruct on the rc7.1 bakes); `MF_PC_<NAME>` overrides.
fn place_opts(o: &mut CardOptions, style: &str) {
    let (cw, dw, cards) = match style {
        "man-side-part" => (0.023, 0.045, 327),
        "woman-bob-fringe" => (0.027, 0.043, 378),
        "woman-long-straight" => (0.056, 0.056, 270),
        "woman-wavy-shoulder" => (0.063, 0.058, 217),
        _ => (0.03, 0.045, 300),
    };
    let num = |n: &str, d: f32| std::env::var(format!("MF_PC_{n}")).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    o.place = true;
    o.place_width = [num("CW", cw), num("DW", dw)];
    o.place_jitter = num("JITTER", 0.15);
    o.place_cover = num("COVER", 0.4);
    o.place_lift = num("LIFT", 0.015);
    o.place_reach = num("REACH", 0.015);
    o.place_step = num("STEP", 0.004);
    o.place_radius = num("RAD", 0.35);
    o.place_comb = num("COMB", 0.03);
    o.place_inner_cards = num("INNER", 100.0) as u32;
    o.place_inner_off = num("INNEROFF", 0.004);
    o.place_inner_by_clump = num("INNERCLUMP", 1.0) > 0.0;
    o.place_part_zone = num("PARTZONE", 0.02);
    o.place_trim_front = num("TRIM", 1.0) > 0.0;
    o.place_part_gap = num("PARTGAP", 0.006);
    o.place_rest_on_inner = num("REST", 1.0) > 0.0;
    o.place_gap_front = num("GAPFRONT", 0.06);
    o.place_final_clear = num("FINALCLEAR", 0.0005);
    o.place_narrow_roots = num("NARROW", 1.0) > 0.0;
    o.place_inner_lying = num("INNERLYING", 0.0) > 0.0;
    o.cards = Some(num("CARDS", cards as f32) as u32);
    o.fill_gaps = num("FILL", 0.0) > 0.0;
    o.band.baby_cards = num("BABY", 0.0) as u32;
}

fn lb_off(what: &str) -> bool {
    std::env::var("MF_LB_OFF").is_ok_and(|v| v.split(',').any(|x| x.trim() == what))
}

/// A loop B number from the environment (`MF_LB_<NAME>`), else `default`.
fn lb_num(name: &str, default: f32) -> f32 {
    std::env::var(format!("MF_LB_{name}")).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn tier_opts(tier: Tier, h2: bool, head: TriSurface, sk: Option<Skeleton>, head_bone: &str, tiles: Vec<AtlasTile>) -> CardOptions {
    let game = tier == Tier::Game;
    let lod = tier != Tier::Hero;
    // Loop A: no bands; baby hair as flat clumped cards and main card roots
    // sunk into the head, as the bake has them (structure study S7).
    let la = h2 && !hairline_bands();
    let bands = h2 && (!la || la_off("bands"));
    // Loop B: hlab's structure, one card per guide strand at the bake's
    // widths (clump cards span ~3-4x the strand's bundle width, dense
    // cards their own), the dense inner layer kept apart in budget merges,
    // the sub-10 mm strands dropped (the bake drops them too), fill and
    // baby cards combed with the main flow (S7, LB).
    let lb = la;
    let width = lb && !lb_off("width");
    CardOptions {
        tier,
        head: Some(head),
        max_card_width: if width { lb_num("MAXW", 0.05) } else { 0.022 },
        dense_max_width: if width { lb_num("DENSEW", 0.06) } else { 0.03 },
        clump_width_scale: if width { lb_num("SCALE", 3.5) } else { 1.0 },
        clump_width_length: if width { lb_num("SCALELEN", 0.3) } else { 0.0 },
        merge_by_layer: lb && !lb_off("merge"),
        // B4: the bake keeps about half the dense strands; untwisted cards
        // lie parallel to their neighbours instead of crossing them.
        lod_subsample: lb && lb_num("SUB", 0.0) > 0.0,
        keep_units: if lb && !lod && !lb_off("keep") { lb_num("KEEP", 0.0) as u32 } else { 0 },
        dense_share: if lb && !lb_off("dense") { lb_num("DENSESHARE", 0.55) } else { 1.0 },
        twist_deg: if lb && !lb_off("twist") { lb_num("TWIST", 0.0) } else { 12.0 },
        // The bake's game cards have 3-4 segments: more, shorter-segmented
        // cards cover more (B2).
        seg_pref: if lb && lod && !lb_off("segs") { lb_num("SEGS", 0.0) as u32 } else { 0 },
        max_clear_segments: if lb && lod && !lb_off("segs") { lb_num("CLEARSEGS", 5.0) as u32 } else { 0 },
        merge_turn: if lb && !lb_off("turn") { lb_num("TURN", 2.0) } else { 0.0 },
        main_flow: lb && !lb_off("flow"),
        min_strand_length: if lb && !lb_off("short") { 0.010 } else { 0.0 },
        root_sink_back: if lb && !lb_off("back") { lb_num("BACK", 1.5) } else { 0.0 },
        root_sink: match (la && !la_off("sink"), tier) {
            (true, Tier::Hero) => [0.004, 0.008],
            (true, _) => [0.002, 0.006],
            _ => [0.0; 2],
        },
        tiles,
        fly_share: if tier == Tier::Hero { 0.06 } else { 0.0 },
        // The bands cover the hairline and parting, so fill needs little;
        // it plugs the holes the views still see (L33-L38).
        fill_budget: match (h2, tier) {
            (false, _) => 0.15,
            (true, Tier::Hero) => 0.08,
            (true, Tier::Game) => 0.10,
            _ => 0.04,
        },
        fill_views: h2,
        // Small holes between card roots need a finer gap search than 4
        // samples per scalp triangle (median edge 14 mm; L40).
        fill_sample: if h2 { fill_sample_mm() * 1e-3 } else { 0.0 },
        tuck: if h2 { 0.0075 } else { 0.0 },
        // Game and phone: looser point cuts leave segments for more,
        // shorter cards (coverage), as hlab's game LOD does.
        point_tolerance: if h2 && lod { 0.003 } else { 0.0008 },
        // A tile's root end is sparse: game cards start past it (L27).
        uv_root_skip: if h2 && game { 0.08 } else { 0.0 },
        band: BandOptions {
            hairline: bands,
            parting: bands,
            parting_guard: h2,
            // The bake: ~300-380 baby cards of 9-16 x 19-23 mm at hero,
            // 0-30 of ~23 x 31 mm at game.
            baby_cards: match (la && !la_off("baby"), tier) {
                (true, Tier::Hero) => 340,
                (true, _) => 24,
                _ => 0,
            },
            baby_size: if game { [0.023, 0.030] } else { [0.015, 0.020] },
            // Band cards draw the tile's dense middle (L23); game bands
            // are denser and wider (L33).
            uv_start: if h2 { 0.3 } else { 0.0 },
            spacing: if h2 && game { 0.007 } else { 0.0 },
            length: if h2 && game { 0.030 } else { 0.0 },
            width_factor: if h2 && game { 3.0 } else { 0.0 },
            ..Default::default()
        },
        rig: RigOptions {
            head_bone: head_bone.to_string(),
            skeleton: sk,
            blend_chains: h2,
            // Short cards lying among long ones follow the chains too, so
            // neighbours move as one (the smoothing blends the rest).
            rigid_length: if h2 { 0.02 } else { 0.12 },
            // Roots stay on the scalp (L16); the smoothing averages over
            // moving vertices only, so pinned roots don't hold the hair
            // lying over them (L22); sparser game cards smooth wider.
            // A sunk root starts ~10 mm further back and down (B3): the pin
            // covers that too, so the hair still holds still where it leaves
            // the scalp.
            follow_lying: lb && !lb_off("follow"),
            root_pin: if lb && !lb_off("pin") { lb_num("PIN", 0.025) } else if h2 { 0.015 } else { 0.0 },
            smooth_radius: if lod { 0.036 } else if lb { lb_num("SMOOTH", 0.02) } else { 0.02 },
            // Sparse game cards: more passes close the odd pair of
            // neighbouring cards that skin apart (wavy game, L41).
            smooth_passes: if h2 && lod { 8 } else { 3 },
            smooth_movers_only: h2,
            // The first 6 cm of a card follow its root's chains, easing to
            // the nearest chains by 16 cm: a card no longer hops from one
            // chain to the next halfway down (bob nape, L42).
            root_bind: if h2 { [0.06, 0.16] } else { [0.0; 2] },
            // hlab's cast skeleton is the one the cards ship into: where it
            // has no hair chains (man), its groom is rigid and ours must be
            // too (bones of our own would not exist in the game; L45c streak).
            add_chains: false,
            chain_k: if h2 { 3 } else { 0 },
            chain_soft: if h2 { 0.03 } else { 0.0 },
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Applies `--rig-smooth <radius mm>,<passes>,<all|guide>`.
fn rig_smooth(o: &mut CardOptions, arg: &str) -> CliResult<()> {
    if arg.is_empty() {
        return Ok(());
    }
    let bad = || CliError::usage(format!("--rig-smooth '{arg}': want <radius mm>,<passes>,<all|guide|movers|all-movers>"));
    let p: Vec<&str> = arg.split(',').map(str::trim).collect();
    if p.len() != 3 {
        return Err(bad());
    }
    o.rig.smooth_radius = p[0].parse::<f32>().map_err(|_| bad())? * 1e-3;
    o.rig.smooth_passes = p[1].parse().map_err(|_| bad())?;
    (o.rig.smooth_all_cards, o.rig.smooth_movers_only) = match p[2] {
        "all" => (true, false),
        "guide" => (false, false),
        "movers" => (false, true),
        "all-movers" => (true, true),
        _ => return Err(bad()),
    };
    Ok(())
}

fn no_parting_band(o: &mut CardOptions, fringe: bool) {
    if fringe {
        o.band.parting = false;
        o.band.parting_guard = false;
    }
}

/// Card cap for a hero triangle budget: the triangles are the budget, so
/// the cap only stops cards shorter than four segments on average.
fn hero_cards(triangles: u32) -> u32 {
    (triangles / 8).max(Tier::Hero.max_cards())
}

/// The hero triangle budget for `--hero-budget` (None: the tier's own).
fn hero_triangles(arg: &str, hlab_tris: usize) -> Option<u32> {
    match arg {
        "plan" => None,
        "hlab" => Some(hlab_tris as u32),
        n => n.parse().ok(),
    }
}

// -------------------------------------------------------------- main --

/// Render-based coverage, ours and hlab's per tier, from the sheets' views
/// and run frames (see `hair_cov.rs`).
fn render_coverage(
    inp: &Inputs,
    built: &BTreeMap<String, (HairCards, Value)>,
    our_runs: &BTreeMap<String, motion::RunResult>,
    hlab_runs: &BTreeMap<String, motion::RunResult>,
    rc: &RunCtx,
    scalp_c: &Scalp,
    closeups: Option<&str>,
) -> CliResult<Value> {
    let layer = cov::ScalpLayer::new(scalp_c);
    let (hc, top) = cov::anchors(inp);
    let mut out = serde_json::Map::new();
    for tn in ["hero", "game"] {
        let Some((ours_c, _)) = built.get(tn) else { continue };
        let game = tn == "game";
        let (tex, tint, hl) = if game { (inp.game_tex.as_ref(), inp.game_tint, &inp.game_hair) } else { (inp.hero_tex.as_ref(), inp.hero_tint, &inp.hero_hair) };
        let Some(tex) = tex else { continue };
        let body = body_pieces(inp, game, &rc.rig)?;
        let extra = extras(inp, game)?;
        let flags = layer.flags(&body);
        let sc = cov::Scene { body: &body, extra: extra.as_ref(), scalp: &flags, tex, tint };
        let ours = of_cards(ours_c);
        let none: Vec<(usize, Vec<Point3>)> = Vec::new();
        let ok = our_runs.get(tn).map_or(&none, |r| &r.kept);
        let hk = hlab_runs.get(tn).map_or(&none, |r| &r.kept);
        if let Some(dir) = closeups {
            // Close-ups (not for judges: named by source): the front
            // hairline and the crown from above.
            let (hlo, hhi) = bbox(&inp.head.positions);
            let front = [hc[0], top - 0.045, hhi[2] - 0.035];
            let crown = [hc[0], top - 0.01, hc[2] - 0.01];
            let _ = hlo;
            let cams = [
                ("hairline", Camera { eye: add(front, [0.0, 0.06, 0.42]), target: front, up: [0.0, 1.0, 0.0], fov_deg: 18.0, width: 800, height: 800 }),
                ("crown", Camera { eye: add(crown, [0.0, 0.45, -0.04]), target: crown, up: [0.0, 0.0, -1.0], fov_deg: 22.0, width: 800, height: 800 }),
            ];
            std::fs::create_dir_all(dir).map_err(|e| cerr(e.to_string()))?;
            for (vn, cam) in &cams {
                for (who, set) in [("ours", &ours), ("bake", hl)] {
                    let img = shot(cam, &body, set, tex, tint, extra.as_ref(), None, None);
                    write_file(&format!("{dir}/{}_{tn}_{vn}_{who}.png", inp.style), &encode_rgb(cam.width as u32, cam.height as u32, &img))?;
                }
            }
        }
        let t0 = Instant::now();
        let v = cov::measure_sets(&sc, rc, hc, top, &[&ours, hl], &[ok.as_slice(), hk.as_slice()]);
        eprintln!("[{}] render coverage {tn}: {:.1} s", inp.style, t0.elapsed().as_secs_f32());
        out.insert(tn.to_string(), json!({"ours": v[0], "hlab": v[1]}));
    }
    Ok(Value::Object(out))
}

/// Cast-frame setup shared with `hair-h2` (same formulas): hlab's scalp
/// carried onto the cast head and the run context. Used by `hair-coverage`.
fn cast_setup(inp: &Inputs) -> (Scalp, RunCtx) {
    let height_t = bbox(&inp.t_head.positions).1[1];
    let (blo, bhi) = bbox(&inp.body.positions);
    let height_c = bbox(&inp.head.positions).1[1].max(bhi[1]) - blo[1].min(0.0);
    let hf = fit::fit_heads(&head_region(&inp.t_head, height_t), &head_region(&inp.head, height_c), 30);
    let am: Affine = hf.map;
    let scalp_c = fit::map_scalp(&inp.scalp, &am, Some(&inp.head));
    let eye_t = forge_eyes(&inp.forge_log).unwrap_or([0.0, 1.639, 0.12]);
    let eye_y = am.apply(eye_t)[1];
    let headb = inp.sk.find(&inp.head_bone).map(|b| {
        let m = inp.sk.bones[b as usize].bind;
        [m[12], m[13], m[14]]
    });
    let neckb = inp.sk.find("mixamorig:Neck").or_else(|| inp.sk.find("Neck")).map(|b| {
        let m = inp.sk.bones[b as usize].bind;
        [m[12], m[13], m[14]]
    });
    let pivot = headb.unwrap_or([0.0, eye_y - 0.08, 0.0]);
    let low_y = bbox(&inp.hero_hair.pos).0[1].min(eye_y - 0.3);
    let cols = colliders(&inp.head, &inp.body, eye_y, low_y, pivot, neckb.unwrap_or(sub(pivot, [0.0, 0.08, 0.0])), pivot);
    let rc = RunCtx {
        rig: ChainRig::from_skeleton(&inp.sk, &inp.head_bone),
        nbones: inp.sk.bones.len(),
        cols,
        clip: HeadClip::run(pivot, 60.0),
        popts: PhysicsOptions { root_frame_damping: true, ..Default::default() },
    };
    (scalp_c, rc)
}

/// Arguments of `hair-coverage`.
pub struct CovArgs {
    /// An hlab style folder (body, head, skeleton, atlas, scalp, bake).
    pub dir: String,
    /// Tiers to measure.
    pub tiers: Vec<String>,
    /// Optional cards file instead of hlab's bake: JSON with `positions`
    /// (mm), `triangles`, `uvs` and optional `weights` ([[bone, w], ...] on
    /// the style's skeleton). Drawn with the tier's atlas.
    pub cards: Option<String>,
    /// Output JSON path (default: print only).
    pub out: Option<String>,
}

fn read_cards(path: &str, nbones: usize) -> CliResult<(CardSet, bool)> {
    let v: Value = serde_json::from_slice(&read_file(path)?).map_err(|e| cerr(format!("{path}: {e}")))?;
    let f = |x: &Value| x.as_f64().unwrap_or(0.0) as f32;
    let pos: Vec<Point3> = v["positions"].as_array().into_iter().flatten().map(|p| [f(&p[0]) * 1e-3, f(&p[1]) * 1e-3, f(&p[2]) * 1e-3]).collect();
    let tris: Vec<[u32; 3]> = v["triangles"].as_array().into_iter().flatten().map(|t| [0, 1, 2].map(|k| t[k].as_u64().unwrap_or(0) as u32)).collect();
    let uvs: Vec<[f32; 2]> = v["uvs"].as_array().into_iter().flatten().map(|u| [f(&u[0]), f(&u[1])]).collect();
    if pos.is_empty() || uvs.len() != pos.len() || tris.iter().flatten().any(|&i| i as usize >= pos.len()) {
        return Err(cerr(format!("{path}: want positions, uvs (one per position) and triangles")));
    }
    let mut runnable = v["weights"].is_array();
    let w: Vec<W4> = match v["weights"].as_array() {
        Some(ws) if ws.len() == pos.len() => ws
            .iter()
            .map(|x| {
                let mut j = [0u16; 4];
                let mut wt = [0.0f32; 4];
                for (k, e) in x.as_array().into_iter().flatten().take(4).enumerate() {
                    j[k] = e[0].as_u64().unwrap_or(0) as u16;
                    wt[k] = f(&e[1]);
                    if j[k] as usize >= nbones && wt[k] > 0.0 {
                        runnable = false;
                    }
                }
                (j, wt)
            })
            .collect(),
        _ => {
            runnable = false;
            vec![([0u16; 4], [1.0, 0.0, 0.0, 0.0]); pos.len()]
        }
    };
    Ok((CardSet { pos, tris, uvs, w }, runnable))
}

/// `meshforge hair-coverage`: render-based bare scalp of hlab's bake (or a
/// given cards file) per view and per run frame.
pub fn coverage(a: &CovArgs) -> CliResult<Out> {
    let inp = load_inputs(&a.dir)?;
    let (scalp_c, rc) = cast_setup(&inp);
    let layer = cov::ScalpLayer::new(&scalp_c);
    let (hc, top) = cov::anchors(&inp);
    let mut res = serde_json::Map::new();
    let mut text = String::new();
    for tn in &a.tiers {
        let game = tn == "game";
        let (tex, tint, hl) = if game { (inp.game_tex.as_ref(), inp.game_tint, &inp.game_hair) } else { (inp.hero_tex.as_ref(), inp.hero_tint, &inp.hero_hair) };
        let Some(tex) = tex else { return Err(cerr(format!("{tn}: no hair atlas"))) };
        let (set, runnable, source) = match &a.cards {
            Some(p) => {
                let (s, r) = read_cards(p, rc.nbones)?;
                (s, r, p.clone())
            }
            None => (hl.clone(), true, format!("hlab {tn} bake")),
        };
        let body = body_pieces(&inp, game, &rc.rig)?;
        let extra = extras(&inp, game)?;
        let flags = layer.flags(&body);
        let sc = cov::Scene { body: &body, extra: extra.as_ref(), scalp: &flags, tex, tint };
        let kept = if runnable { cov::run_frames(&rc, &set) } else { Vec::new() };
        let v = cov::measure_sets(&sc, &rc, hc, top, &[&set], &[kept.as_slice()]).remove(0);
        text.push_str(&format!("{} {tn} ({source}): stills mean bare {}% spots {}", inp.style, v["stills_mean_bare_pct"], v["stills_spots"]));
        for (name, _) in cov::VIEWS {
            let s = &v["stills"][name];
            text.push_str(&format!("; {name} {}% {} spots", s["bare_pct"], s["spots"]));
        }
        if runnable {
            text.push_str(&format!("; run strip mean bare {}% spots {}", v["run_strip_mean_bare_pct"], v["run_strip_spots"]));
            for f in v["run_strip"].as_array().into_iter().flatten() {
                text.push_str(&format!(" [f{} {}% {}]", f["frame"], f["bare_pct"], f["spots"]));
            }
        } else {
            text.push_str("; run frames skipped (no weights on this skeleton)");
        }
        text.push('\n');
        let mut v = v;
        v["source"] = json!(source);
        res.insert(tn.clone(), v);
    }
    let j = json!({"style": inp.style, "measure": "render coverage v3 (head skin under the scalp recoloured; holes ringed by hair)", "tiers": res});
    if let Some(o) = &a.out {
        write_file(o, serde_json::to_string_pretty(&j).unwrap_or_default().as_bytes())?;
    }
    Ok(Out { json: j, text })
}

/// `meshforge hair-h2`.
pub fn run(a: &H2Args) -> CliResult<Out> {
    let t_all = Instant::now();
    let inp = load_inputs(&a.dir)?;
    let load_ms = t_all.elapsed().as_millis() as u64;
    let h2 = a.variant != "h1";
    let height_t = bbox(&inp.t_head.positions).1[1];
    let (blo, bhi) = bbox(&inp.body.positions);
    let height_c = bbox(&inp.head.positions).1[1].max(bhi[1]) - blo[1].min(0.0);
    let t_region = head_region(&inp.t_head, height_t);
    let c_region = head_region(&inp.head, height_c);
    let tf = Instant::now();
    let hf = fit::fit_heads(&t_region, &c_region, 30);
    let fit_ms = tf.elapsed().as_secs_f64() * 1e3;
    let am: Affine = hf.map;
    let tm = Instant::now();
    let mut guides_c = fit::map_guides(&inp.guides, &am);
    let scalp_c = fit::map_scalp(&inp.scalp, &am, Some(&inp.head));
    // Re-hang on the cast body (skin and clothes; the head is left alone so
    // roots and the scalp layer keep their fit).
    let rh = if h2 { fit::rehang(&mut guides_c, &inp.body, 0.003 * am.mean_scale()) } else { fit::Rehang::default() };
    let map_ms = tm.elapsed().as_secs_f64() * 1e3;
    eprintln!(
        "[{}] rehang: {} strands, {} points moved (deepest step {:.1} mm, max move {:.1} mm)",
        inp.style, rh.strands, rh.points, rh.max_step_mm, rh.max_move_mm
    );
    // How closely the fit matches hlab's own: the template bake moved by
    // our map against the cast bake.
    let tb_mapped: Vec<Point3> = inp.t_bake.pos.iter().map(|&p| am.apply(p)).collect();
    let (d_ab, d_ab95) = fit::point_distance_mm(&tb_mapped, &inp.hero_hair.pos);
    let (d_ba, d_ba95) = fit::point_distance_mm(&inp.hero_hair.pos, &tb_mapped);
    eprintln!(
        "[{}] fit rms {:.2} mm ({} it, {:.0} ms, scale {:.3}); template bake -> cast bake mean {:.1} mm p95 {:.1}; back mean {:.1} p95 {:.1}",
        inp.style, hf.rms_mm, hf.iterations, fit_ms, am.mean_scale(), d_ab, d_ab95, d_ba, d_ba95
    );

    // Push-out surface: the cast head plus the upper body (skin, clothes).
    let s = am.mean_scale();
    let cast_top = bbox(&inp.head.positions).1[1];
    let upper = fit::above(&inp.body, cast_top - 0.70 * s);
    let pushout = merge(&inp.head, &upper);
    let eye_t = forge_eyes(&inp.forge_log).unwrap_or([0.0, 1.639, 0.12]);
    let eye_y = am.apply(eye_t)[1];
    let headb = inp.sk.find(&inp.head_bone).map(|b| {
        let m = inp.sk.bones[b as usize].bind;
        [m[12], m[13], m[14]]
    });
    let neckb = inp.sk.find("mixamorig:Neck").or_else(|| inp.sk.find("Neck")).map(|b| {
        let m = inp.sk.bones[b as usize].bind;
        [m[12], m[13], m[14]]
    });
    let pivot = headb.unwrap_or([0.0, eye_y - 0.08, 0.0]);
    let low_y = bbox(&inp.hero_hair.pos).0[1].min(eye_y - 0.3);
    let cols = colliders(&inp.head, &inp.body, eye_y, low_y, pivot, neckb.unwrap_or(sub(pivot, [0.0, 0.08, 0.0])), pivot);
    let run_ctx = RunCtx {
        rig: ChainRig::from_skeleton(&inp.sk, &inp.head_bone),
        nbones: inp.sk.bones.len(),
        cols,
        clip: HeadClip::run(pivot, 60.0),
        popts: PhysicsOptions {
            root_frame_damping: true,
            ..Default::default()
        },
    };
    eprintln!("[{}] chains {} colliders head {} body {}", inp.style, run_ctx.rig.bones.len(), run_ctx.cols.head.len(), run_ctx.cols.body.len());
    let band_w = 0.012 * s;
    // A fringe combs forward over the front of the parting: no parting band
    // or guard there (they would open a line through the fringe).
    let fringe = inp.asset["parameters"]["fringe"].as_bool().unwrap_or(false);
    let (hlab_cards_s, hlab_total_s) = forge_times(&inp.forge_log);

    let mut rows = Vec::new();
    let mut built: BTreeMap<String, (HairCards, Value)> = BTreeMap::new();
    let mut hlab_runs: BTreeMap<String, motion::RunResult> = BTreeMap::new();
    let mut our_runs: BTreeMap<String, motion::RunResult> = BTreeMap::new();
    for tn in &a.tiers {
        let tier = Tier::parse(tn).ok_or_else(|| CliError::usage(format!("tier '{tn}'")))?;
        let game_like = tier != Tier::Hero;
        let tl = tiles(&inp.asset, game_like);
        let mut o = tier_opts(tier, h2, pushout.clone(), Some(inp.sk.clone()), &inp.head_bone, tl);
        no_parting_band(&mut o, fringe);
        if game_like && h2 && std::env::var("MF_PLACE").is_ok_and(|v| v == "1") {
            place_opts(&mut o, &inp.style);
        }
        // Default per style: bob game gets the hybrid inner layer (loop D:
        // still-image holes 2.28 -> 1.47 vs the bake's 1.57).
        let hybrid_default = if inp.style == "woman-bob-fringe" { 40 } else { 0 };
        let hybrid = std::env::var("MF_HYBRID").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(hybrid_default);
        if let Some(n) = Some(hybrid).filter(|&n| game_like && h2 && n > 0 && !o.place) {
            // Merging builder plus a flat inner layer (placement's first pass).
            let keep = o.clone();
            place_opts(&mut o, &inp.style);
            let mut h = keep;
            h.place_width = o.place_width;
            h.place_jitter = o.place_jitter;
            h.place_lift = o.place_lift;
            h.place_reach = o.place_reach;
            h.place_step = o.place_step;
            h.place_radius = o.place_radius;
            h.place_comb = o.place_comb;
            h.place_inner_off = o.place_inner_off;
            h.place_inner_by_clump = o.place_inner_by_clump;
            h.place_part_gap = o.place_part_gap;
            h.place_gap_front = o.place_gap_front;
            h.place_inner_cards = n;
            h.place_hybrid_inner = n;
            o = h;
        }
        rig_smooth(&mut o, &a.rig_smooth)?;
        if game_like {
            rig_smooth(&mut o, &a.rig_smooth_lod)?;
        }
        if let Some(u) = if game_like { a.lod_uv_skip } else { a.hero_uv_skip } {
            o.uv_root_skip = u;
        }
        if a.fill_views {
            o.fill_views = true;
        }
        if let Some(sg) = a.chain_sigma {
            o.rig.chain_sigma = sg * 1e-3;
        }
        if !a.crown_hold.is_empty() {
            let v: Vec<f32> = a.crown_hold.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if v.len() != 2 && v.len() != 3 {
                return Err(CliError::usage(format!("--crown-hold '{}': want <full mm>,<free mm>[,<strength>]", a.crown_hold)));
            }
            o.rig.crown_hold = [v[0] * 1e-3, v[1] * 1e-3, v.get(2).copied().unwrap_or(1.0)];
        }
        if !a.root_bind.is_empty() {
            let v: Vec<f32> = a.root_bind.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if v.len() != 2 {
                return Err(CliError::usage(format!("--root-bind '{}': want <a0 mm>,<a1 mm>", a.root_bind)));
            }
            o.rig.root_bind = [v[0] * 1e-3, v[1] * 1e-3];
        }
        if let Some(h) = a.head_shift {
            o.rig.head_shift = h;
        }
        if !a.skull_hold.is_empty() {
            let v: Vec<f32> = a.skull_hold.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if v.len() != 3 {
                return Err(CliError::usage(format!("--skull-hold '{}': want <d0 mm>,<d1 mm>,<strength>", a.skull_hold)));
            }
            o.rig.skull_hold = [v[0] * 1e-3, v[1] * 1e-3, v[2]];
        }
        if !a.chain_blend.is_empty() {
            let v: Vec<f32> = a.chain_blend.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if v.len() != 2 {
                return Err(CliError::usage(format!("--chain-blend '{}': want <k>,<soft mm>", a.chain_blend)));
            }
            o.rig.chain_k = v[0] as u32;
            o.rig.chain_soft = v[1] * 1e-3;
        }
        if let Some(r) = a.rigid_length {
            o.rig.rigid_length = r * 1e-3;
        }
        if let (Some(f), true) = (a.lod_fill, game_like) {
            o.fill_budget = f;
        }
        if let (Some(f), false) = (a.hero_fill, game_like) {
            o.fill_budget = f;
        }
        if game_like && !a.lod_band.is_empty() {
            let v: Vec<f32> = a.lod_band.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if !(2..=4).contains(&v.len()) {
                return Err(CliError::usage(format!("--lod-band '{}': want <spacing mm>,<length mm>[,<rows>[,<width factor>]]", a.lod_band)));
            }
            o.band.width_factor = v.get(3).copied().unwrap_or(0.0);
            o.band.spacing = v[0] * 1e-3;
            o.band.length = v[1] * 1e-3;
            o.band.rows = v.get(2).map_or(0, |&r| r as u32);
        }
        if let Some(u) = a.band_uv {
            o.band.uv_start = u;
        }
        if let Some(p) = a.root_pin {
            o.rig.root_pin = p * 1e-3;
        }
        if let (Some(t), true) = (a.lod_tolerance, game_like) {
            o.point_tolerance = t * 1e-3;
        }
        if tier == Tier::Hero {
            o.triangles = hero_triangles(&a.hero_budget, inp.hero_hair.tris.len());
            o.cards = o.triangles.map(hero_cards);
        }
        let mut times = Vec::new();
        let mut c = HairCards::default();
        for _ in 0..a.repeat.max(1) {
            let t = Instant::now();
            c = cards_from_guides(&guides_c, &scalp_c, &o);
            times.push(t.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let gen_ms = times[times.len() / 2];
        if a.dump_cards {
            let cj = json!({
                "positions": c.positions.iter().map(|p| [r2(p[0] * 1e3), r2(p[1] * 1e3), r2(p[2] * 1e3)]).collect::<Vec<_>>(),
                "triangles": c.triangles,
                "uvs": c.uvs.iter().map(|u| [(u[0] as f64 * 1e5).round() / 1e5, (u[1] as f64 * 1e5).round() / 1e5]).collect::<Vec<_>>(),
                "cards": c.cards.iter().map(|k| json!([format!("{:?}", k.kind), k.first_vertex, k.rows])).collect::<Vec<_>>(),
                "weights": c.weights.iter().map(|x| (0..4).filter(|&k| x.1[k] > 0.0).map(|k| json!([x.0[k], r2(x.1[k])])).collect::<Vec<_>>()).collect::<Vec<_>>(),
            });
            write_file(&format!("{}/{}.{}.cards.json", a.out, inp.style, tn), cj.to_string().as_bytes())?;
            // For structure studies: hlab's bake of this tier (cast frame,
            // the same units), the tier's atlas tiles, and once the cast head
            // and hlab's scalp carried onto it. hlab data: never commit.
            let mm = |v: &[Point3]| v.iter().map(|p| [r2(p[0] * 1e3), r2(p[1] * 1e3), r2(p[2] * 1e3)]).collect::<Vec<_>>();
            if let Some(h) = match tier {
                Tier::Hero => Some(&inp.hero_hair),
                Tier::Game => Some(&inp.game_hair),
                _ => None,
            } {
                let hj = json!({
                    "positions": mm(&h.pos), "triangles": h.tris,
                    "uvs": h.uvs.iter().map(|u| [(u[0] as f64 * 1e5).round() / 1e5, (u[1] as f64 * 1e5).round() / 1e5]).collect::<Vec<_>>(),
                    "tiles": o.tiles.iter().map(|t| json!({"kind": format!("{:?}", t.kind), "rect": t.rect, "width_mm": r2(t.width * 1e3), "length_mm": r2(t.length * 1e3)})).collect::<Vec<_>>(),
                });
                write_file(&format!("{}/{}.{}.hlab.cards.json", a.out, inp.style, tn), hj.to_string().as_bytes())?;
            }
            let head_path = format!("{}/{}.head.json", a.out, inp.style);
            if !std::path::Path::new(&head_path).exists() {
                let hj = json!({
                    "head": {"positions": mm(&inp.head.positions), "triangles": inp.head.triangles},
                    "scalp": {"positions": mm(&scalp_c.positions), "triangles": scalp_c.triangles, "coverage": scalp_c.coverage},
                });
                write_file(&head_path, hj.to_string().as_bytes())?;
            }
        }
        let tex = if game_like { inp.game_tex.as_ref() } else { inp.hero_tex.as_ref() };
        let budget = Some((o.triangles.unwrap_or(tier.triangle_budget()), o.cards.unwrap_or(tier.max_cards())));
        // Our cards run on our own skeleton: where hlab's groom has no
        // chains (man), ours adds bones hlab's rig lacks, and those
        // vertices would stay behind at their bind position (L45c streak).
        let our_ctx = RunCtx {
            rig: ChainRig::from_skeleton(&c.skeleton, &inp.head_bone),
            nbones: c.skeleton.bones.len(),
            cols: run_ctx.cols.clone(),
            clip: run_ctx.clip.clone(),
            popts: run_ctx.popts,
        };
        let (mo, ro) = measure(&of_cards(&c), tex, &guides_c, &scalp_c, &inp.head, Some(&our_ctx), a.res, band_w, budget);
        let report = crate::hair::report_json(&c);
        eprintln!("[{}] ours {} {} tris {} cards ({} band, {} baby, {} fill, placed {:?}) in {:.0} ms", inp.style, tn, c.report.triangles, c.report.cards, c.report.band_cards, c.report.baby_cards, c.report.fill_cards, c.report.placed, gen_ms);
        if let Some(r) = ro {
            our_runs.insert(tn.clone(), r);
        }
        let hl: Option<&CardSet> = match tier {
            Tier::Hero => Some(&inp.hero_hair),
            Tier::Game => Some(&inp.game_hair),
            _ => None,
        };
        let hm = hl.map(|h| {
            let (m, r) = measure(h, tex, &guides_c, &scalp_c, &inp.head, Some(&run_ctx), a.res, band_w, None);
            if let Some(r) = r {
                hlab_runs.insert(tn.clone(), r);
            }
            m
        });
        rows.push(json!({
            "tier": tn, "frame": "cast",
            "ours": {"gen_ms_median": r2(gen_ms as f32), "gen_ms_all": times.iter().map(|&x| r2(x as f32)).collect::<Vec<_>>(), "report": report, "metrics": mo},
            "hlab": hm,
        }));
        built.insert(tn.clone(), (c, Value::Null));
    }

    // Template frame, hero: ours on the template head against the
    // template bake (same guides, same skin).
    if a.template {
        let mut o = tier_opts(Tier::Hero, h2, t_region.clone(), None, "Head", tiles(&inp.asset, false));
        no_parting_band(&mut o, fringe);
        o.triangles = hero_triangles(&a.hero_budget, inp.t_bake.tris.len());
        o.cards = o.triangles.map(hero_cards);
        let t = Instant::now();
        let c = cards_from_guides(&inp.guides, &inp.scalp, &o);
        let gen_ms = t.elapsed().as_secs_f64() * 1e3;
        let bw = 0.012;
        let (mo, _) = measure(&of_cards(&c), inp.t_tex.as_ref(), &inp.guides, &inp.scalp, &t_region, None, a.res, bw, Some((o.triangles.unwrap_or(25_000), o.cards.unwrap_or(2_000))));
        let (mh, _) = measure(&inp.t_bake, inp.t_tex.as_ref(), &inp.guides, &inp.scalp, &t_region, None, a.res, bw, None);
        rows.push(json!({"tier": "hero", "frame": "template", "ours": {"gen_ms_median": r2(gen_ms as f32), "metrics": mo}, "hlab": mh}));
    }

    let mut j = json!({
        "format": "meshforge-hair-h2/1",
        "style": inp.style, "variant": a.variant,
        "strands": inp.guides.strands.len(),
        "fit": {"rms_mm": r2(hf.rms_mm), "iterations": hf.iterations, "mean_scale": r2(am.mean_scale()), "fit_ms": r2(fit_ms as f32), "map_ms": r2(map_ms as f32), "rehang": {"strands": rh.strands, "points": rh.points, "max_step_mm": r2(rh.max_step_mm), "max_move_mm": r2(rh.max_move_mm)},
            "template_bake_to_cast_bake_mm": {"mean": r2(d_ab), "p95": r2(d_ab95)}, "cast_bake_to_template_bake_mm": {"mean": r2(d_ba), "p95": r2(d_ba95)}},
        "hlab_forge_s": {"hero_cards_and_atlas": hlab_cards_s, "groom_total": hlab_total_s},
        "load_ms": load_ms,
        "rows": rows,
    });
    if a.render {
        let key = render_sheets(a, &inp, &built, &our_runs, &hlab_runs, &run_ctx)?;
        j["sheets"] = key;
        j["render_coverage"] = render_coverage(&inp, &built, &our_runs, &hlab_runs, &run_ctx, &scalp_c, a.dump_cards.then(|| format!("{}/closeups", a.out)).as_deref())?;
    }
    j["total_ms"] = json!(t_all.elapsed().as_millis() as u64);
    let path = format!("{}/{}.h2.json", a.out, inp.style);
    write_file(&path, serde_json::to_string_pretty(&j).unwrap_or_default().as_bytes())?;
    let text = format!("wrote {path}\n");
    Ok(Out { json: j, text })
}

// ------------------------------------------------------------ renders --

/// Per-vertex colours of the hero garments from the cast spec (part ranges
/// `mh_<asset>` in the primitive's extras).
fn garment_colors(inp: &Inputs, n: usize, parts: &BTreeMap<String, (usize, usize)>) -> Vec<[f32; 3]> {
    let mut c = vec![[0.3f32, 0.32, 0.36]; n];
    for cl in inp.spec["clothing"].as_array().into_iter().flatten() {
        let asset = cl["asset"].as_str().unwrap_or("");
        let col = cl["parts"][0].as_str().and_then(hr::hex_lin).unwrap_or([0.3, 0.3, 0.3]);
        if let Some(&(s, k)) = parts.get(&format!("mh_{asset}")) {
            for v in c.iter_mut().skip(s).take(k) {
                *v = col;
            }
        }
    }
    c
}

/// A drawable body: (positions, triangles, colours) per piece, plus the
/// head-follow weight of every vertex (for the run strip).
struct Piece {
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    col: Vec<[f32; 3]>,
    head_w: Vec<f32>,
}

fn head_weights(raw: &RawPrimitive, jm: &[u16], rig: &ChainRig) -> Vec<f32> {
    let j = attr(raw, "JOINTS_0");
    let w = attr(raw, "WEIGHTS_0");
    (0..raw.vertex_count())
        .map(|v| {
            let mut s = 0.0;
            for c in 0..4 {
                let b = jm.get(j.get(v * 4 + c).copied().unwrap_or(0.0) as usize).copied().unwrap_or(0) as usize;
                if rig.follows_head.get(b).copied().unwrap_or(false) {
                    s += w.get(v * 4 + c).copied().unwrap_or(0.0);
                }
            }
            s
        })
        .collect()
}

fn body_pieces(inp: &Inputs, game: bool, rig: &ChainRig) -> CliResult<Vec<Piece>> {
    let skin = inp.spec["skin"]["color"].as_str().and_then(hr::hex_lin).unwrap_or([0.6, 0.45, 0.35]);
    let mut out = Vec::new();
    if !game {
        let g = &inp.hero;
        for (mat, nth) in [("skin", 0usize), ("skin", 1), ("garments", 0)] {
            let Some(mp) = g.prim(mat, nth) else { continue };
            let raw = g.raw(mp)?;
            let n = raw.vertex_count();
            let col = if mat == "garments" { garment_colors(inp, n, &g.parts(mp)) } else { vec![skin; n] };
            out.push(Piece { pos: positions(&raw), tris: tris_of(&raw), col, head_w: head_weights(&raw, &inp.jmap_hero, rig) });
        }
        // Eyes: sclera and iris only (no lashes, cornea or wet layers).
        if let Some(mp) = g.prim("eyes", 0) {
            let raw = g.raw(mp)?;
            let parts = g.parts(mp);
            let p = positions(&raw);
            if let Some(&(s, k)) = parts.get("eyes") {
                let iris = inp.spec["eyes"]["iris_color"].as_str().and_then(hr::hex_lin).unwrap_or([0.05, 0.03, 0.02]);
                let left: Vec<usize> = (s..s + k).filter(|&v| p[v][0] > 0.0).collect();
                let right: Vec<usize> = (s..s + k).filter(|&v| p[v][0] <= 0.0).collect();
                let cen = |vs: &[usize]| scale(vs.iter().fold([0.0; 3], |a, &v| add(a, p[v])), 1.0 / vs.len().max(1) as f32);
                let (cl, cr) = (cen(&left), cen(&right));
                let col: Vec<[f32; 3]> = (0..p.len())
                    .map(|v| {
                        let c = if p[v][0] > 0.0 { cl } else { cr };
                        let d = dot(normalize(sub(p[v], c)), [0.0, 0.0, 1.0]);
                        if d > 0.97 {
                            [0.01, 0.01, 0.01]
                        } else if d > 0.86 {
                            iris
                        } else {
                            [0.75, 0.72, 0.68]
                        }
                    })
                    .collect();
                let tris: Vec<[u32; 3]> = tris_of(&raw).into_iter().filter(|t| t.iter().all(|&v| (v as usize) >= s && (v as usize) < s + k)).collect();
                out.push(Piece { pos: p, tris, col, head_w: head_weights(&raw, &inp.jmap_hero, rig) });
            }
        }
    } else {
        let g = &inp.game;
        // Garment colours carried over from the hero garments (nearest).
        let hero_g = inp.hero.prim("garments", 0).map(|mp| inp.hero.raw(mp).map(|r| (positions(&r), garment_colors(inp, r.vertex_count(), &inp.hero.parts(mp)))));
        let hero_g = match hero_g {
            Some(r) => Some(r?),
            None => None,
        };
        for (mat, nth) in [("skin", 0usize), ("clothes", 0)] {
            let Some(mp) = g.prim(mat, nth) else { continue };
            let raw = g.raw(mp)?;
            let p = positions(&raw);
            let col = if mat == "clothes" {
                match &hero_g {
                    Some((hp, hc)) => p.iter().map(|q| hc[nearest(hp, *q)]).collect(),
                    None => vec![[0.3, 0.3, 0.35]; p.len()],
                }
            } else {
                vec![skin; p.len()]
            };
            out.push(Piece { pos: p, tris: tris_of(&raw), col, head_w: head_weights(&raw, &inp.jmap_game, rig) });
        }
    }
    Ok(out)
}

fn nearest(pts: &[Point3], q: Point3) -> usize {
    let mut best = (f32::INFINITY, 0usize);
    for (i, p) in pts.iter().enumerate() {
        let d = length(sub(*p, q));
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1
}

/// The non-scalp hair parts drawn on both sides: hero brows (their own
/// map) or the game file's brows and lashes (outside the groom tile).
struct Extra {
    set: CardSet,
    tex: Option<Texture>,
    tint: [f32; 3],
}

fn extras(inp: &Inputs, game: bool) -> CliResult<Option<Extra>> {
    if game {
        let hp = inp.game.prim("hair", 0).ok_or_else(|| cerr("game hair"))?;
        let set = extract(&inp.game.raw(hp)?, &|_| true, &|t| !in_groom_tile(t), &inp.jmap_game);
        return Ok(Some(Extra { set, tex: inp.game_tex.clone(), tint: inp.game_tint }));
    }
    let gp = inp.hero.prim("groom", 0).ok_or_else(|| cerr("hero groom"))?;
    let parts = inp.hero.parts(gp);
    let Some(&(s, k)) = parts.get("groom_brows") else { return Ok(None) };
    let set = extract(&inp.hero.raw(gp)?, &|v| v >= s && v < s + k, &|_| true, &inp.jmap_hero);
    let m = inp.hero.material("groom");
    let bp = m.map(|m| &m["extras"]["hlab_groom"]["parts"][0]);
    let tex = bp.and_then(|p| p["colour"].as_u64()).and_then(|t| inp.hero.texture_image(t)).and_then(|i| inp.hero.image(i));
    let tint = match bp {
        Some(p) => {
            let c: Vec<f32> = p["color"].as_array().into_iter().flatten().map(|x| x.as_f64().unwrap_or(1.0) as f32).collect();
            let n: Vec<f32> = p["neutral_srgb"].as_array().into_iter().flatten().map(|x| hr::lin(x.as_f64().unwrap_or(1.0) as f32)).collect();
            if c.len() >= 3 && n.len() >= 3 {
                [c[0] / n[0], c[1] / n[1], c[2] / n[2]]
            } else {
                inp.hero_tint
            }
        }
        None => inp.hero_tint,
    };
    Ok(Some(Extra { set, tex, tint }))
}

fn apply_pose(p: Point3, x: &motion::BoneXf) -> Point3 {
    x.apply(p)
}

#[allow(clippy::too_many_arguments)]
fn shot(
    cam: &Camera,
    body: &[Piece],
    hair: &CardSet,
    tex: &Texture,
    tint: [f32; 3],
    extra: Option<&Extra>,
    head_xf: Option<(&motion::BoneXf, &motion::BoneXf)>,
    hair_pos: Option<&[Point3]>,
) -> Vec<u8> {
    // Body pieces posed by blending the head and body transforms.
    let posed: Vec<Vec<Point3>> = body
        .iter()
        .map(|pc| match head_xf {
            Some((hx, bx)) => pc
                .pos
                .iter()
                .zip(&pc.head_w)
                .map(|(&p, &w)| add(scale(apply_pose(p, hx), w), scale(apply_pose(p, bx), 1.0 - w)))
                .collect(),
            None => pc.pos.clone(),
        })
        .collect();
    let extra_pos: Option<Vec<Point3>> = extra.map(|e| match head_xf {
        Some((hx, _)) => e.set.pos.iter().map(|&p| apply_pose(p, hx)).collect(),
        None => e.set.pos.clone(),
    });
    let mut items: Vec<Item> = body
        .iter()
        .zip(&posed)
        .map(|(pc, pp)| Item { pos: pp, tris: &pc.tris, uvs: None, colors: Some(&pc.col), color: [0.5; 3], shade: Shade::Diffuse })
        .collect();
    if let (Some(e), Some(ep)) = (extra, extra_pos.as_ref()) {
        if let Some(t) = &e.tex {
            items.push(Item { pos: ep, tris: &e.set.tris, uvs: Some(&e.set.uvs), colors: None, color: [0.1; 3], shade: Shade::Hair { tex: t, tint: e.tint, cutoff: 0.33 } });
        }
    }
    let hp = hair_pos.unwrap_or(&hair.pos);
    items.push(Item { pos: hp, tris: &hair.tris, uvs: Some(&hair.uvs), colors: None, color: [0.1; 3], shade: Shade::Hair { tex, tint, cutoff: 0.33 } });
    hr::render(cam, &items, [0.86, 0.87, 0.89], [0.62, 0.64, 0.68])
}

/// Splitmix64 for the left/right draws.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn render_sheets(
    a: &H2Args,
    inp: &Inputs,
    built: &BTreeMap<String, (HairCards, Value)>,
    our_runs: &BTreeMap<String, motion::RunResult>,
    hlab_runs: &BTreeMap<String, motion::RunResult>,
    rc: &RunCtx,
) -> CliResult<Value> {
    let seed = a.seed.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7));
    let mut rng = mix(seed ^ inp.style.bytes().fold(0u64, |h, b| h.wrapping_mul(131).wrapping_add(b as u64)));
    let mut next = || {
        rng = mix(rng);
        rng
    };
    let dir = format!("{}/sheets", a.out);
    let (hlo, hhi) = bbox(&inp.head.positions);
    let hc = scale(add(hlo, hhi), 0.5);
    let top = hhi[1];
    let mut key = Vec::new();
    let (pw, ph) = (560usize, 640usize);
    for tn in ["hero", "game"] {
        let Some((ours_c, _)) = built.get(tn) else { continue };
        let game = tn == "game";
        let body = body_pieces(inp, game, &rc.rig)?;
        let extra = extras(inp, game)?;
        let (tex, tint, hl) = if game {
            (inp.game_tex.as_ref(), inp.game_tint, &inp.game_hair)
        } else {
            (inp.hero_tex.as_ref(), inp.hero_tint, &inp.hero_hair)
        };
        let Some(tex) = tex else { continue };
        let ours = of_cards(ours_c);
        // Stills: front, 3/4 (from the character's right front), back.
        let target = [hc[0], top - 0.13, hc[2]];
        let views: [(&str, Point3); 3] = [("front", [0.0, 0.02, 1.0]), ("three-quarter", [-0.75, 0.05, 0.66]), ("back", [0.0, 0.08, -1.0])];
        let swap = next() & 1 == 1;
        let mut sheet = Sheet::new(2 * pw + 30, 3 * ph + 70, 245);
        sheet.text(10, 10, 3, &format!("{} {}", inp.style.replace('-', " "), tn), [40, 40, 40]);
        sheet.text(10 + pw / 2, 40, 3, "A", [20, 20, 20]);
        sheet.text(20 + pw + pw / 2, 40, 3, "B", [20, 20, 20]);
        let mut panels: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        for (vi, (_, d)) in views.iter().enumerate() {
            let dn = normalize(*d);
            let cam = Camera { eye: add(target, scale(dn, 1.25)), target, up: [0.0, 1.0, 0.0], fov_deg: 16.0, width: pw, height: ph };
            let o = shot(&cam, &body, &ours, tex, tint, extra.as_ref(), None, None);
            let h = shot(&cam, &body, hl, tex, tint, extra.as_ref(), None, None);
            let (l, r) = if swap { (&h, &o) } else { (&o, &h) };
            sheet.paste(l, pw, ph, 10, 65 + vi * ph);
            sheet.paste(r, pw, ph, 20 + pw, 65 + vi * ph);
            panels.push((o, h));
        }
        let name = format!("{}_{}_stills.png", inp.style, tn);
        write_file(&format!("{dir}/{name}"), &encode_rgb(sheet.w as u32, sheet.h as u32, &sheet.rgb))?;
        key.push(json!({"sheet": name, "A": if swap { "hlab" } else { "ours" }, "B": if swap { "ours" } else { "hlab" }}));
        // Twin noise control (hero): the same panels on both sides.
        if !game {
            let pick_ours = next() & 1 == 1;
            let mut tw = Sheet::new(2 * pw + 30, 3 * ph + 70, 245);
            tw.text(10, 10, 3, &format!("{} {}", inp.style.replace('-', " "), "hero"), [40, 40, 40]);
            tw.text(10 + pw / 2, 40, 3, "A", [20, 20, 20]);
            tw.text(20 + pw + pw / 2, 40, 3, "B", [20, 20, 20]);
            for (vi, (o, h)) in panels.iter().enumerate() {
                let img = if pick_ours { o } else { h };
                tw.paste(img, pw, ph, 10, 65 + vi * ph);
                tw.paste(img, pw, ph, 20 + pw, 65 + vi * ph);
            }
            let name = format!("{}_hero_stills_2.png", inp.style);
            write_file(&format!("{dir}/{name}"), &encode_rgb(tw.w as u32, tw.h as u32, &tw.rgb))?;
            let who = if pick_ours { "ours" } else { "hlab" };
            key.push(json!({"sheet": name, "A": who, "B": who, "twin": true}));
        }
        // Run strip: 6 frames of steady running, from behind at 3/4.
        let (Some(orun), Some(hrun)) = (our_runs.get(tn), hlab_runs.get(tn)) else { continue };
        let (fw, fh) = (380usize, 560usize);
        let swap = next() & 1 == 1;
        let n = orun.kept.len().min(hrun.kept.len());
        let mut strip = Sheet::new(n * fw + 20, 2 * fh + 90, 245);
        strip.text(10, 10, 3, &format!("{} {} run", inp.style.replace('-', " "), tn), [40, 40, 40]);
        strip.text(10, 45, 3, "A", [20, 20, 20]);
        strip.text(10, 65 + fh, 3, "B", [20, 20, 20]);
        for i in 0..n {
            let (f, op) = &orun.kept[i];
            let (_, hp) = &hrun.kept[i];
            let pose = &rc.clip.frames[*f];
            let bodyp = rc.clip.body.get(*f).copied().unwrap_or(*pose);
            let hx = bone_xf(pose);
            let bx = bone_xf(&bodyp);
            let tgt = add(bx.apply([hc[0], top - 0.33, hc[2]]), [0.0, 0.0, 0.0]);
            let eye = add(tgt, scale(normalize([0.7, 0.15, -0.7]), 2.2));
            let cam = Camera { eye, target: tgt, up: [0.0, 1.0, 0.0], fov_deg: 20.0, width: fw, height: fh };
            let o = shot(&cam, &body, &ours, tex, tint, extra.as_ref(), Some((&hx, &bx)), Some(op));
            let h = shot(&cam, &body, hl, tex, tint, extra.as_ref(), Some((&hx, &bx)), Some(hp));
            let (t_img, b_img) = if swap { (&h, &o) } else { (&o, &h) };
            strip.paste(t_img, fw, fh, 10 + i * fw, 40);
            strip.paste(b_img, fw, fh, 10 + i * fw, 60 + fh);
        }
        let name = format!("{}_{}_run.png", inp.style, tn);
        write_file(&format!("{dir}/{name}"), &encode_rgb(strip.w as u32, strip.h as u32, &strip.rgb))?;
        key.push(json!({"sheet": name, "A": if swap { "hlab" } else { "ours" }, "B": if swap { "ours" } else { "hlab" }}));
    }
    // The key goes in its own file, apart from the sheets.
    let kj = json!({"style": inp.style, "seed": seed, "sheets": key});
    let kp = format!("{}/key/{}.key.json", a.out, inp.style);
    write_file(&kp, serde_json::to_string_pretty(&kj).unwrap_or_default().as_bytes())?;
    Ok(json!({"dir": dir, "key": kp, "count": kj["sheets"].as_array().map_or(0, |v| v.len())}))
}

fn bone_xf(p: &hair::physics::Pose) -> motion::BoneXf {
    let r = hair::physics::rotate(p.rot, p.pivot);
    motion::BoneXf { rot: p.rot, t: add(sub(p.pivot, r), p.translation) }
}
