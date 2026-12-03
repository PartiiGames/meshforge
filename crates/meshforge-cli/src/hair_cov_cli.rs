//! `meshforge hair-coverage`: render-based bare scalp of a hair-card bake
//! (or any cards file) on hlab's cast person, per view and per run frame.
//! See `hair_cov.rs` for the measure and `docs/hair-coverage.md` for usage.
//!
//! The style folder (hlab's export) holds `scalp.json` and
//! `template_head.glb` (the template frame the scalp was made in),
//! `hero.glb` (the cast person with the hero bake and skeleton),
//! `game.glb` (the game tier, for `--tiers game`), and optionally
//! `forge.log` (the template eye point) and `cast.spec.json` (skin and
//! clothing colours). The scalp is carried onto the cast head by an affine
//! head fit, the cards run through a short run clip on the skeleton's
//! `hair_{k}_{i}` chains, and every view is rendered as on the council
//! sheets.

use crate::error::{read_file, write_file, CliError, CliResult};
use crate::hair_cov::{self as cov, DebugOut};
use crate::hair_render::{self as hr, Texture};
use crate::Out;
use meshforge::hair::fit::{self, Affine};
use meshforge::hair::motion::{self, ChainRig};
use meshforge::hair::physics::{Collider, Colliders, HeadClip, PhysicsOptions};
use meshforge::hair::{self, Scalp, TriSurface};
use meshforge::io::gltf::{self, RawPrimitive};
use meshforge::math::{add, dot, length, normalize, scale, sub, Point3};
use meshforge::Skeleton;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Instant;

type W4 = ([u16; 4], [f32; 4]);

fn cerr(m: impl Into<String>) -> CliError {
    CliError::command("hair-coverage", m)
}

// ---------------------------------------------------------------- GLB --

pub(crate) struct Glb {
    pub(crate) json: Value,
    pub(crate) bytes: Vec<u8>,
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
        if 20 + jl > bytes.len() {
            return Err(cerr(format!("{path}: truncated .glb")));
        }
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

    pub(crate) fn prim(&self, material: &str, nth: usize) -> Option<(usize, usize)> {
        self.prims().into_iter().filter(|p| p.2 == material).nth(nth).map(|p| (p.0, p.1))
    }

    pub(crate) fn parts(&self, mp: (usize, usize)) -> BTreeMap<String, (usize, usize)> {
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
    pub(crate) fn joint_names(&self) -> Vec<String> {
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
pub(crate) struct CardSet {
    pub pos: Vec<Point3>,
    pub tris: Vec<[u32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub w: Vec<W4>,
    /// Root (0) to tip (1) along the card (hlab's vertex colour B); empty
    /// when the source has no vertex colours.
    pub along: Vec<f32>,
    /// Card kind per vertex from hlab's vertex colour A (dense 1, clump 2,
    /// fly 3, baby 4); empty without vertex colours.
    pub kind: Vec<u8>,
    /// Each vertex's index in the source primitive.
    pub src: Vec<u32>,
}

/// Vertices of `raw` passing `keep_v` and triangles (wholly of those)
/// passing `keep_t` (on their UVs); joints remapped through `jmap`.
fn extract(raw: &RawPrimitive, keep_v: &dyn Fn(usize) -> bool, keep_t: &dyn Fn([[f32; 2]; 3]) -> bool, jmap: &[u16]) -> CardSet {
    let p = positions(raw);
    let uv: Vec<[f32; 2]> = attr(raw, "TEXCOORD_0").chunks_exact(2).map(|c| [c[0], c[1]]).collect();
    let j = attr(raw, "JOINTS_0");
    let w = attr(raw, "WEIGHTS_0");
    let col = attr(raw, "COLOR_0");
    let ncol = if p.is_empty() { 0 } else { col.len() / p.len() };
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
                out.src.push(v as u32);
                if ncol >= 3 {
                    out.along.push(col[v * ncol + 2]);
                }
                if ncol >= 4 {
                    out.kind.push((col[v * ncol + 3] * 4.0).round().clamp(0.0, 255.0) as u8);
                }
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

pub(crate) fn bbox(p: &[Point3]) -> (Point3, Point3) {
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

/// Game hair triangles in the groom tile (the top-left quarter of the map);
/// the rest of the game hair map holds brows and lashes.
fn in_groom_tile(t: [[f32; 2]; 3]) -> bool {
    let c = [(t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][1] + t[1][1] + t[2][1]) / 3.0];
    c[0] < 0.5 && c[1] < 0.5
}

// ------------------------------------------------------------- inputs --

/// The game tier's file and hair.
pub(crate) struct GameTier {
    glb: Glb,
    jmap: Vec<u16>,
    hair: CardSet,
    tex: Option<Texture>,
    tint: [f32; 3],
}

pub(crate) struct Inputs {
    pub style: String,
    pub(crate) scalp: Scalp,
    pub(crate) spec: Value,
    pub(crate) eyes: Option<Point3>,
    pub(crate) t_head: TriSurface,
    // Cast person.
    pub(crate) sk: Skeleton,
    pub(crate) head_bone: String,
    pub head: TriSurface,
    pub(crate) body: TriSurface,
    pub(crate) hero: Glb,
    pub(crate) jmap_hero: Vec<u16>,
    pub(crate) hero_hair: CardSet,
    pub(crate) hero_tex: Option<Texture>,
    pub(crate) hero_tint: [f32; 3],
    pub(crate) game: Option<GameTier>,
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

/// The template eye point from `forge.log` ("eyes [x y z]").
fn forge_eyes(log: &str) -> Option<Point3> {
    let l = log.lines().find(|l| l.contains("eyes ["))?;
    let a = l.find("eyes [")? + 6;
    let b = l[a..].find(']')? + a;
    let v: Vec<f32> = l[a..b].split_whitespace().filter_map(|x| x.trim_end_matches('.').parse().ok()).collect();
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

pub(crate) fn load_inputs(dir: &str, with_game: bool) -> CliResult<Inputs> {
    let f = |n: &str| format!("{dir}/{n}");
    let scalp = hair::json::read_scalp(&read_file(&f("scalp.json"))?).map_err(|e| cerr(e.to_string()))?;
    let spec: Value = std::fs::read(f("cast.spec.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let eyes = std::fs::read(f("forge.log")).ok().and_then(|b| forge_eyes(&String::from_utf8_lossy(&b)));
    let style = std::path::Path::new(dir).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();

    let th = Glb::load(&f("template_head.glb"))?;
    let t_head = surface(&th.raw(th.prim("skin", 0).ok_or_else(|| cerr("template_head.glb: no `skin` primitive"))?)?);

    let hero = Glb::load(&f("hero.glb"))?;
    let scene = gltf::import(&hero.bytes).map_err(|e| cerr(format!("hero.glb: {e}")))?;
    let sk = scene.skeletons.first().cloned().ok_or_else(|| cerr("hero.glb has no skeleton"))?;
    let head_bone = if sk.find("mixamorig:Head").is_some() { "mixamorig:Head".to_string() } else { "Head".to_string() };
    let jmap_hero = jmap(&hero.joint_names(), &sk);
    // The head skin is the second `skin` primitive; the body the first.
    let head = surface(&hero.raw(hero.prim("skin", 1).ok_or_else(|| cerr("hero.glb: no head skin (second `skin` primitive)"))?)?);
    let mut body = surface(&hero.raw(hero.prim("skin", 0).ok_or_else(|| cerr("hero.glb: no body skin"))?)?);
    if let Some(g) = hero.prim("garments", 0) {
        body = merge(&body, &surface(&hero.raw(g)?));
    }
    let gp = hero.prim("groom", 0).ok_or_else(|| cerr("hero.glb: no `groom` primitive"))?;
    let parts = hero.parts(gp);
    let (gs, gc) = parts.get("groom").copied().unwrap_or((0, usize::MAX));
    let hero_hair = extract(&hero.raw(gp)?, &|v| v >= gs && v < gs.saturating_add(gc), &|_| true, &jmap_hero);
    let hero_tex = hero.base_texture("groom");
    let hero_tint = tint_of(hero.material("groom"));

    let game = if with_game {
        let glb = Glb::load(&f("game.glb"))?;
        let jm = jmap(&glb.joint_names(), &sk);
        let hp = glb.prim("hair", 0).ok_or_else(|| cerr("game.glb: no `hair` primitive"))?;
        let hair = extract(&glb.raw(hp)?, &|_| true, &in_groom_tile, &jm);
        let tex = glb.base_texture("hair");
        // The game map is drawn tinted already (no tint in its material).
        let tint = tint_of(glb.material("hair"));
        Some(GameTier { glb, jmap: jm, hair, tex, tint })
    } else {
        None
    };
    Ok(Inputs {
        style,
        scalp,
        spec,
        eyes,
        t_head,
        sk,
        head_bone,
        head,
        body,
        hero,
        jmap_hero,
        hero_hair,
        hero_tex,
        hero_tint,
        game,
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

/// The run: the skeleton's chains, colliders and the run clip.
pub(crate) struct RunCtx {
    pub rig: ChainRig,
    pub nbones: usize,
    pub cols: Colliders,
    pub clip: HeadClip,
    pub popts: PhysicsOptions,
}

/// hlab's scalp carried onto the cast head (affine head fit, then snapped
/// to the skin) and the run context.
pub(crate) fn cast_setup(inp: &Inputs) -> (Scalp, RunCtx) {
    let height_t = bbox(&inp.t_head.positions).1[1];
    let (blo, bhi) = bbox(&inp.body.positions);
    let height_c = bbox(&inp.head.positions).1[1].max(bhi[1]) - blo[1].min(0.0);
    let hf = fit::fit_heads(&head_region(&inp.t_head, height_t), &head_region(&inp.head, height_c), 30);
    let am: Affine = hf.map;
    let scalp_c = fit::map_scalp(&inp.scalp, &am, Some(&inp.head));
    let eye_t = inp.eyes.unwrap_or([0.0, 1.639, 0.12]);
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

// ------------------------------------------------------------ drawing --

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

/// A drawable body piece: positions, triangles, colours, plus the
/// head-follow weight of every vertex (for the run frames).
pub(crate) struct Piece {
    pub pos: Vec<Point3>,
    pub tris: Vec<[u32; 3]>,
    pub col: Vec<[f32; 3]>,
    pub head_w: Vec<f32>,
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

pub(crate) fn body_pieces(inp: &Inputs, game: Option<&GameTier>, rig: &ChainRig) -> CliResult<Vec<Piece>> {
    let skin = inp.spec["skin"]["color"].as_str().and_then(hr::hex_lin).unwrap_or([0.6, 0.45, 0.35]);
    let mut out = Vec::new();
    match game {
        None => {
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
        }
        Some(gt) => {
            let g = &gt.glb;
            // Garment colours carried over from the hero garments (nearest).
            let hero_g = match inp.hero.prim("garments", 0) {
                Some(mp) => {
                    let r = inp.hero.raw(mp)?;
                    Some((positions(&r), garment_colors(inp, r.vertex_count(), &inp.hero.parts(mp))))
                }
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
                out.push(Piece { pos: p, tris: tris_of(&raw), col, head_w: head_weights(&raw, &gt.jmap, rig) });
            }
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

/// The non-scalp hair parts drawn too: hero brows (their own map) or the
/// game file's brows and lashes (outside the groom tile).
pub(crate) struct Extra {
    pub set: CardSet,
    pub tex: Option<Texture>,
    pub tint: [f32; 3],
}

pub(crate) fn extras(inp: &Inputs, game: Option<&GameTier>) -> CliResult<Option<Extra>> {
    if let Some(gt) = game {
        let hp = gt.glb.prim("hair", 0).ok_or_else(|| cerr("game.glb: no `hair` primitive"))?;
        let set = extract(&gt.glb.raw(hp)?, &|_| true, &|t| !in_groom_tile(t), &gt.jmap);
        return Ok(Some(Extra { set, tex: gt.tex.clone(), tint: gt.tint }));
    }
    let gp = inp.hero.prim("groom", 0).ok_or_else(|| cerr("hero.glb: no `groom` primitive"))?;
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

pub(crate) fn apply_pose(p: Point3, x: &motion::BoneXf) -> Point3 {
    x.apply(p)
}

pub(crate) fn bone_xf(p: &hair::physics::Pose) -> motion::BoneXf {
    let r = hair::physics::rotate(p.rot, p.pivot);
    motion::BoneXf { rot: p.rot, t: add(sub(p.pivot, r), p.translation) }
}

// ------------------------------------------------------------ command --

/// Arguments of `hair-coverage`.
pub struct CovArgs {
    /// An hlab style folder (scalp, template head, cast hero and game files).
    pub dir: String,
    /// Tiers to measure (`hero`, `game`).
    pub tiers: Vec<String>,
    /// Optional cards file instead of the bake in the tier's file: JSON with
    /// `positions` (mm), `triangles`, `uvs` and optional `weights`
    /// ([[bone, w], ...] on the style's skeleton). Drawn with the tier's atlas.
    pub cards: Option<String>,
    /// Output JSON path (default: print only).
    pub out: Option<String>,
    /// Debug renders of the stills go here.
    pub debug_dir: Option<String>,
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
    Ok((CardSet { pos, tris, uvs, w, ..Default::default() }, runnable))
}

fn r2(x: f32) -> Value {
    if x.is_finite() {
        json!((x as f64 * 100.0).round() / 100.0)
    } else {
        Value::Null
    }
}

/// `meshforge hair-coverage`: render-based bare scalp of the tier's bake
/// (or a given cards file) per view and per run frame.
pub fn coverage(a: &CovArgs) -> CliResult<Out> {
    for tn in &a.tiers {
        if tn != "hero" && tn != "game" {
            return Err(cerr(format!("unknown tier `{tn}` (hero, game)")));
        }
    }
    let inp = load_inputs(&a.dir, a.tiers.iter().any(|t| t == "game"))?;
    let (scalp_c, rc) = cast_setup(&inp);
    let layer = cov::ScalpLayer::new(&scalp_c);
    let (hc, top) = cov::anchors(&inp);
    let debug = match &a.debug_dir {
        Some(d) => Some(DebugOut::new(d).map_err(|e| cerr(format!("{d}: {e}")))?),
        None => None,
    };
    let mut res = serde_json::Map::new();
    let mut text = String::new();
    for tn in &a.tiers {
        let game = if tn == "game" { inp.game.as_ref() } else { None };
        let (tex, tint, hl) = match game {
            Some(g) => (g.tex.as_ref(), g.tint, &g.hair),
            None => (inp.hero_tex.as_ref(), inp.hero_tint, &inp.hero_hair),
        };
        let Some(tex) = tex else { return Err(cerr(format!("{tn}: no hair atlas (a WebP base colour texture)"))) };
        let (set, runnable, source) = match &a.cards {
            Some(p) => {
                let (s, r) = read_cards(p, rc.nbones)?;
                (s, r, p.clone())
            }
            None => (hl.clone(), true, format!("{tn} bake")),
        };
        let t0 = Instant::now();
        let body = body_pieces(&inp, game, &rc.rig)?;
        let extra = extras(&inp, game)?;
        let flags = layer.flags(&body);
        let sc = cov::Scene { body: &body, extra: extra.as_ref(), scalp: &flags, tex, tint, debug: debug.as_ref() };
        let (kept, exc) = if runnable { cov::run_frames(&rc, &set) } else { (Vec::new(), Default::default()) };
        let mut v = cov::measure_sets(&sc, &rc, hc, top, &[&set], &[kept.as_slice()]).remove(0);
        text.push_str(&format!("{} {tn} ({source}): stills mean bare {}% spots {} hole {}%", inp.style, v["stills_mean_bare_pct"], v["stills_spots"], v["stills_sheet_hole_pct"]));
        for (name, _) in cov::VIEWS {
            let s = &v["stills"][name];
            text.push_str(&format!("; {name} {}% {} spots {} holes", s["bare_pct"], s["spots"], s["holes"]));
        }
        if runnable {
            text.push_str(&format!("; run strip mean bare {}% spots {}", v["run_strip_mean_bare_pct"], v["run_strip_spots"]));
            for f in v["run_strip"].as_array().into_iter().flatten() {
                text.push_str(&format!(" [f{} {}% {}]", f["frame"], f["bare_pct"], f["spots"]));
            }
            v["run_excursion"] = json!({"frames": exc.frames, "over": exc.over, "max_over_mm": r2(exc.max_over_mm), "unbound": exc.unbound});
            if exc.over > 0 || exc.unbound > 0 {
                text.push_str(&format!("; excursion: {} vertex-frames past reach (max {:.1} mm over), {} unbound", exc.over, exc.max_over_mm, exc.unbound));
            }
        } else {
            text.push_str("; run frames skipped (no weights on this skeleton)");
        }
        text.push('\n');
        eprintln!("[{}] coverage {tn}: {:.1} s", inp.style, t0.elapsed().as_secs_f32());
        v["source"] = json!(source);
        res.insert(tn.clone(), v);
    }
    let j = json!({"style": inp.style, "measure": "render coverage v3 (head skin under the scalp recoloured; holes ringed by hair)", "tiers": res});
    if let Some(o) = &a.out {
        write_file(o, serde_json::to_string_pretty(&j).unwrap_or_default().as_bytes())?;
    }
    Ok(Out { json: j, text })
}

#[cfg(test)]
mod tests {
    //! A synthetic style folder in hlab's format (no hlab data): a sphere
    //! head on a sphere body, a scalp cap on top of the head (y > 1.62 m),
    //! and hair as an opaque shell over it, written as GLBs.

    use super::*;
    use meshforge::Mesh;

    const HEAD_C: Point3 = [0.0, 1.6, 0.0];

    type Tris = (Vec<Point3>, Vec<[u32; 3]>);

    fn sphere(r: f32, c: Point3) -> Tris {
        let t = Mesh::uv_sphere(r, 48, 24).to_tri_mesh();
        (t.positions.iter().map(|&p| add(p, c)).collect(), t.indices.chunks_exact(3).map(|x| [x[0], x[1], x[2]]).collect())
    }

    /// The triangles of `m` whose centroid passes `keep`, reindexed.
    fn part(m: &Tris, keep: impl Fn(Point3) -> bool) -> Tris {
        let mut map = vec![u32::MAX; m.0.len()];
        let mut out: Tris = (Vec::new(), Vec::new());
        for t in &m.1 {
            let c = scale(add(add(m.0[t[0] as usize], m.0[t[1] as usize]), m.0[t[2] as usize]), 1.0 / 3.0);
            if !keep(c) {
                continue;
            }
            out.1.push(t.map(|v| {
                if map[v as usize] == u32::MAX {
                    map[v as usize] = out.0.len() as u32;
                    out.0.push(m.0[v as usize]);
                }
                map[v as usize]
            }));
        }
        out
    }

    /// A hair shell (radius 104 mm) over the head above `y0`, minus a cap
    /// around the top pole of angular radius `hole_deg` (0: none).
    fn shell(y0: f32, hole_deg: f32) -> Tris {
        let s = sphere(0.104, HEAD_C);
        let cut = HEAD_C[1] + 0.104 * hole_deg.to_radians().cos();
        part(&s, |c| c[1] > y0 && (hole_deg <= 0.0 || c[1] < cut))
    }

    /// A minimal GLB writer: float attributes, u32 indices, u16 joints.
    #[derive(Default)]
    struct GlbW {
        bin: Vec<u8>,
        views: Vec<Value>,
        accs: Vec<Value>,
    }

    impl GlbW {
        fn view(&mut self, bytes: &[u8]) -> usize {
            while self.bin.len() % 4 != 0 {
                self.bin.push(0);
            }
            self.views.push(json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len()}));
            self.bin.extend_from_slice(bytes);
            self.views.len() - 1
        }
        fn acc(&mut self, bytes: &[u8], ctype: u32, count: usize, ty: &str) -> usize {
            let v = self.view(bytes);
            self.accs.push(json!({"bufferView": v, "componentType": ctype, "count": count, "type": ty}));
            self.accs.len() - 1
        }
        fn floats(&mut self, v: &[f32], n: usize, ty: &str) -> usize {
            let b: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            self.acc(&b, 5126, v.len() / n, ty)
        }
        /// A primitive: positions, triangles, optional UVs, all weight on `joint`.
        fn prim(&mut self, m: &Tris, material: usize, uv: Option<[f32; 2]>, joint: Option<u16>) -> Value {
            let p: Vec<f32> = m.0.iter().flatten().copied().collect();
            let pa = self.floats(&p, 3, "VEC3");
            let ib: Vec<u8> = m.1.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
            let ia = self.acc(&ib, 5125, m.1.len() * 3, "SCALAR");
            let mut attrs = json!({"POSITION": pa});
            if let Some(uv) = uv {
                let u: Vec<f32> = m.0.iter().flat_map(|_| uv).collect();
                attrs["TEXCOORD_0"] = json!(self.floats(&u, 2, "VEC2"));
            }
            if let Some(j) = joint {
                let jb: Vec<u8> = m.0.iter().flat_map(|_| [j, 0, 0, 0]).flat_map(|x| x.to_le_bytes()).collect();
                attrs["JOINTS_0"] = json!(self.acc(&jb, 5123, m.0.len(), "VEC4"));
                let w: Vec<f32> = m.0.iter().flat_map(|_| [1.0, 0.0, 0.0, 0.0]).collect();
                attrs["WEIGHTS_0"] = json!(self.floats(&w, 4, "VEC4"));
            }
            json!({"attributes": attrs, "indices": ia, "material": material})
        }
        fn finish(mut self, mut doc: Value) -> Vec<u8> {
            while self.bin.len() % 4 != 0 {
                self.bin.push(0);
            }
            doc["asset"] = json!({"version": "2.0"});
            doc["buffers"] = json!([{"byteLength": self.bin.len()}]);
            doc["bufferViews"] = Value::Array(self.views);
            doc["accessors"] = Value::Array(self.accs);
            let mut j = serde_json::to_vec(&doc).unwrap();
            while j.len() % 4 != 0 {
                j.push(b' ');
            }
            let total = 12 + 8 + j.len() + 8 + self.bin.len();
            let mut out = Vec::with_capacity(total);
            out.extend_from_slice(b"glTF");
            out.extend_from_slice(&2u32.to_le_bytes());
            out.extend_from_slice(&(total as u32).to_le_bytes());
            out.extend_from_slice(&(j.len() as u32).to_le_bytes());
            out.extend_from_slice(b"JSON");
            out.extend_from_slice(&j);
            out.extend_from_slice(&(self.bin.len() as u32).to_le_bytes());
            out.extend_from_slice(b"BIN\0");
            out.extend_from_slice(&self.bin);
            out
        }
    }

    fn tmp_dir(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("mf-hcov-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.to_string_lossy().into_owned()
    }

    /// Writes the style folder `<root>/synth-style` with `bake` as the
    /// hero groom; returns its path.
    fn style_dir(root: &str, bake: &Tris) -> String {
        let dir = format!("{root}/synth-style");
        std::fs::create_dir_all(&dir).unwrap();
        let head = sphere(0.1, HEAD_C);
        let body = sphere(0.14, [0.0, 1.32, 0.0]);
        // The scalp: the head's top cap, in the template frame (the template
        // head is the cast head here), all of it wanting hair.
        let scalp = part(&head, |c| c[1] > 1.62);
        let sj = json!({"positions": scalp.0, "triangles": scalp.1, "hairline_coverage": vec![1.0; scalp.0.len()]});
        std::fs::write(format!("{dir}/scalp.json"), serde_json::to_vec(&sj).unwrap()).unwrap();
        // Template head.
        let mut g = GlbW::default();
        let p = g.prim(&head, 0, None, None);
        let doc = json!({"meshes": [{"primitives": [p]}], "materials": [{"name": "skin"}], "nodes": [{"mesh": 0}], "scenes": [{"nodes": [0]}]});
        std::fs::write(format!("{dir}/template_head.glb"), g.finish(doc)).unwrap();
        // Hero: body skin, head skin, groom with an opaque WebP atlas, and a
        // Root > Head skeleton (Head is bone 1).
        let mut atlas = Vec::new();
        image_webp::WebPEncoder::new(&mut atlas).encode(&[90u8, 60, 40, 255].repeat(16), 4, 4, image_webp::ColorType::Rgba8).unwrap();
        let mut g = GlbW::default();
        let pb = g.prim(&body, 0, None, Some(0));
        let ph = g.prim(&head, 0, None, Some(1));
        let pg = g.prim(bake, 1, Some([0.25, 0.25]), Some(1));
        let img = g.view(&atlas);
        let doc = json!({
            "meshes": [{"primitives": [pb, ph, pg]}],
            "materials": [{"name": "skin"}, {"name": "groom", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
            "textures": [{"source": 0}],
            "images": [{"bufferView": img, "mimeType": "image/webp"}],
            "nodes": [{"name": "Root", "children": [1]}, {"name": "Head", "translation": [0.0, 1.55, 0.0]}, {"mesh": 0, "skin": 0}],
            "skins": [{"joints": [0, 1]}],
            "scenes": [{"nodes": [0, 2]}],
        });
        std::fs::write(format!("{dir}/hero.glb"), g.finish(doc)).unwrap();
        dir
    }

    /// A cards file (mm, all weight on the Head bone).
    fn cards_file(path: &str, m: &Tris) {
        let j = json!({
            "positions": m.0.iter().map(|p| p.map(|c| c * 1e3)).collect::<Vec<_>>(),
            "triangles": m.1,
            "uvs": vec![[0.25, 0.25]; m.0.len()],
            "weights": vec![json!([[1, 1.0]]); m.0.len()],
        });
        std::fs::write(path, serde_json::to_vec(&j).unwrap()).unwrap();
    }

    fn run(dir: &str, cards: Option<String>, debug_dir: Option<String>) -> Value {
        let a = CovArgs { dir: dir.to_string(), tiers: vec!["hero".into()], cards, out: None, debug_dir };
        let o = coverage(&a).unwrap();
        eprintln!("{}", o.text);
        o.json["tiers"]["hero"].clone()
    }

    fn num(v: &Value) -> f64 {
        v.as_f64().unwrap_or(f64::NAN)
    }

    #[test]
    fn hair_coverage_synthetic_bare_and_holes() {
        let root = tmp_dir("synth");
        // The bake: a shell over the whole scalp (down to y = 1.60).
        let dir = style_dir(&root, &shell(1.60, 0.0));

        // 1. Fully covered: about 0 % bare, no holes, in stills and run.
        let full = run(&dir, None, None);
        assert!(num(&full["stills_mean_bare_pct"]) < 0.5, "{full}");
        assert!(num(&full["run_strip_mean_bare_pct"]) < 0.5, "{full}");
        for (name, _) in cov::VIEWS {
            let s = &full["stills"][name];
            assert!(num(&s["scalp_px"]) > 500.0, "{name}: {s}");
            assert_eq!(s["holes"], 0, "{name}: {s}");
        }
        assert_eq!(full["run_strip"].as_array().map(|a| a.len()), Some(6));
        assert_eq!(full["run_excursion"]["over"], 0, "{full}");

        // 2. A patch missing inside the hair (around the crown): a hole,
        // seen from the top; debug renders written.
        let holed = format!("{root}/holed.json");
        cards_file(&holed, &shell(1.60, 15.0));
        let dbg = format!("{root}/dbg");
        let h = run(&dir, Some(holed), Some(dbg.clone()));
        let top = &h["stills"]["top"];
        assert!(num(&top["holes"]) >= 1.0, "{top}");
        assert!(num(&top["hole_pct"]) > 1.0, "{top}");
        assert!(num(&top["bare_pct"]) > 1.0, "{top}");
        for n in 0..cov::VIEWS.len() {
            assert!(std::path::Path::new(&format!("{dbg}/cov_{n:03}.png")).exists(), "cov_{n:03}.png");
            assert!(std::path::Path::new(&format!("{dbg}/holes_{n:03}.png")).exists(), "holes_{n:03}.png");
        }

        // 3. Bare skin outside the hair (the shell stops 60 mm above the
        // scalp's edge): bare, but not a hole.
        let short = format!("{root}/short.json");
        cards_file(&short, &shell(1.68, 0.0));
        let e = run(&dir, Some(short), None);
        assert!(num(&e["stills"]["front"]["bare_pct"]) > 5.0, "{e}");
        assert!(num(&e["stills_mean_bare_pct"]) > 5.0, "{e}");
        for (name, _) in cov::VIEWS {
            let s = &e["stills"][name];
            assert_eq!(s["holes"], 0, "{name}: {s}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// hlab's bakes against the numbers of the standalone runs (S6cov).
    /// Runs only when `HLAB_COVERAGE_DIR` names the folder holding hlab's
    /// style folders (`woman-bob-fringe`, `man-side-part`); passes otherwise.
    #[test]
    fn hair_coverage_hlab_bakes() {
        let Ok(root) = std::env::var("HLAB_COVERAGE_DIR") else {
            eprintln!("HLAB_COVERAGE_DIR not set: skipped");
            return;
        };
        // (style, tier, stills mean, [front, three-quarter, back, top], run strip mean), %.
        let want: [(&str, &str, f64, [f64; 4], f64); 3] = [
            ("woman-bob-fringe", "game", 4.39, [3.16, 1.82, 1.65, 10.91], 1.58),
            ("woman-bob-fringe", "hero", 2.40, [1.92, 1.48, 1.68, 4.52], 1.41),
            ("man-side-part", "game", 34.91, [45.39, 29.42, 49.87, 14.96], 43.09),
        ];
        let mut bad = Vec::new();
        for style in ["woman-bob-fringe", "man-side-part"] {
            let tiers: Vec<String> = want.iter().filter(|w| w.0 == style).map(|w| w.1.to_string()).collect();
            let a = CovArgs { dir: format!("{root}/{style}"), tiers, cards: None, out: None, debug_dir: None };
            let o = coverage(&a).unwrap();
            eprintln!("{}", o.text);
            for (_, tier, mean, views, strip) in want.iter().filter(|w| w.0 == style) {
                let t = &o.json["tiers"][*tier];
                let mut check = |what: String, got: &Value, w: f64| {
                    let g = num(got);
                    if (g - w).abs() > 0.05 + 1e-9 || g.is_nan() {
                        bad.push(format!("{style} {tier} {what}: got {g}, want {w}"));
                    }
                };
                check("stills mean".into(), &t["stills_mean_bare_pct"], *mean);
                for ((name, _), w) in cov::VIEWS.iter().zip(views) {
                    check(name.to_string(), &t["stills"][*name]["bare_pct"], *w);
                }
                check("run strip mean".into(), &t["run_strip_mean_bare_pct"], *strip);
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
