//! Bodies, loaded once per session with everything that does not depend on
//! the params: weld, skin/base-layer split, clip frames, hlab's corrective
//! sources per frame, the hand context, regions, edge pairs, rest BVHs, the
//! rest-side masks of the show-through metrics and the garment file.
//!
//! hlab bodies: `<baseline>/<hero>/<tier>/body.glb` (`full` =
//! `<hero>/body_full.glb`), all rights reserved, read in place, never
//! copied. CC0 body: `testdata/cc0/makehuman/body_<tier>.obj` with
//! `top.obj` and `shorts.obj` merged in as its base layer (as hlab fuses
//! its base layer), so it is never rendered without clothes.

use crate::correctives::Correctives;
use crate::gltf_anim::Glb;
use crate::humanoid::{arm_raise_pose, fist_pose, forearm_twist_pose, posed};
use crate::metrics::{self, HandCtx, Regions};
use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::{Mat4, MAT4_IDENTITY};
use meshforge::weights::bvh::Bvh;
use meshforge::weights::weld::{weld, Shells};
use meshforge::weights::{Influences4, TriMeshRef};
use meshforge::{Point3, Skeleton};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Garment {
    pub pos: Vec<Point3>,
    pub idx: Vec<u32>,
    /// hlab's weights, remapped onto the body skeleton.
    pub wa: Vec<Influences4>,
}

pub struct Body {
    pub pos: Vec<Point3>,
    pub tris: Vec<[u32; 3]>,
    pub idx: Vec<u32>,
    /// hlab's weights (column A); `None` on the CC0 body.
    pub wa: Option<Vec<Influences4>>,
    pub skel: Skeleton,
    /// One input vertex per welded vertex.
    pub rep: Vec<usize>,
    /// Welded rest positions (`pos[rep[v]]`).
    pub wpos: Vec<Point3>,
    /// Skin triangles (welded indices) and their flat index list.
    pub skin: Vec<[u32; 3]>,
    pub sidx: Vec<u32>,
    pub base_verts: Vec<usize>,
    /// Base-layer triangles (input indices).
    pub base_tris: Vec<[u32; 3]>,
    /// Per input triangle: 0 = skin, 1 = base layer (renders).
    pub part: Vec<u8>,
    /// 9 frames per pose (1 for `sfist`), and whether they are synthetic.
    pub frames: HashMap<String, Vec<Vec<Mat4>>>,
    pub synthetic: bool,
    /// hlab's shipped correctives: the skinning source per pose and frame.
    pub corr_src: Option<HashMap<String, Vec<Vec<Point3>>>>,
    /// hlab's shipped corrective rules and the clips they read (for the
    /// `rebuilt` mode, which rebuilds them from other weights).
    pub corr: Option<Correctives>,
    pub clips: Option<Glb>,
    pub hand: HandCtx,
    pub owner: Vec<usize>,
    pub reg: Regions,
    pub skin_pairs: Vec<(usize, usize)>,
    pub base_pairs: Vec<(usize, usize)>,
    pub ring: Vec<Vec<u32>>,
    pub base_wrist: Vec<bool>,
    pub forearm: Vec<bool>,
    pub rest_bvh: Bvh,
    /// Rest-only halves of the show-through metrics.
    pub arm_under: metrics::Under,
    pub shoulder_under: metrics::Under,
    pub forearm_under: metrics::Under,
    pub garment: Option<Garment>,
}

/// Every skinned object merged: positions, triangles, weights, skeleton.
type Loaded = (Vec<Point3>, Vec<[u32; 3]>, Vec<Influences4>, Skeleton);

fn load_glb(bytes: &[u8]) -> Result<Loaded, String> {
    let (scene, _) =
        import_with(bytes, &ImportOptions::default(), None).map_err(|e| format!("import: {e}"))?;
    let o = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())
        .ok_or("no skinned object")?;
    let skel = scene.skeletons[o.skeleton.ok_or("no skeleton")?].clone();
    let m = &o.mesh;
    let (j, w) = m.skin_weights().unwrap().to_fixed4();
    let mut tris = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        for t in 1..vs.len().saturating_sub(1) {
            tris.push([vs[0], vs[t], vs[t + 1]]);
        }
    }
    Ok((
        m.positions().to_vec(),
        tris,
        j.into_iter().zip(w).collect(),
        skel,
    ))
}

fn load_obj(text: &str) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let mut p = Vec::new();
    let mut t = Vec::new();
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it.take(3).filter_map(|x| x.parse().ok()).collect();
                if v.len() == 3 {
                    p.push([v[0], v[1], v[2]]);
                }
            }
            Some("f") => {
                let f: Vec<u32> = it
                    .filter_map(|x| x.split('/').next()?.parse::<u32>().ok())
                    .map(|i| i - 1)
                    .collect();
                for k in 1..f.len().saturating_sub(1) {
                    t.push([f[0], f[k], f[k + 1]]);
                }
            }
            _ => {}
        }
    }
    (p, t)
}

fn load_cc0_skeleton(text: &str) -> Result<Skeleton, String> {
    let mut s = Skeleton::new();
    for l in text.lines() {
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        let num = |i: usize| {
            f.get(i)
                .and_then(|x| x.parse::<f32>().ok())
                .ok_or("skeleton.txt")
        };
        let parent: i32 = f
            .get(1)
            .and_then(|x| x.parse().ok())
            .ok_or("skeleton.txt")?;
        let p = [num(2)?, num(3)?, num(4)?];
        s.add_bone(f[0], (parent >= 0).then_some(parent as u16), {
            let mut m = MAT4_IDENTITY;
            m[12..15].copy_from_slice(&p);
            m
        })
        .map_err(|e| format!("skeleton.txt: {e:?}"))?;
    }
    Ok(s)
}

fn clip_frames(g: &Glb, name: &str, s: &Skeleton) -> Vec<Vec<Mat4>> {
    let names = g.animation_names();
    let Some(ai) = names.iter().position(|n| n == name) else {
        return Vec::new();
    };
    let dur = g.duration(ai).unwrap_or(0.0);
    let nodes = g.node_names();
    (0..9)
        .filter_map(|k| {
            let world = g.world_at(Some(ai), dur * k as f32 / 8.0)?;
            Some(
                s.bones
                    .iter()
                    .map(|b| {
                        nodes
                            .iter()
                            .position(|n| *n == b.name)
                            .map(|i| world[i])
                            .unwrap_or(b.bind)
                    })
                    .collect(),
            )
        })
        .collect()
}

fn both(
    s: &Skeleton,
    f: impl Fn(&Skeleton, &str, f32) -> Vec<Option<Mat4>>,
    deg: f32,
) -> Vec<Mat4> {
    let mut local = f(s, "Left", deg);
    for (j, l) in f(s, "Right", deg).into_iter().enumerate() {
        if l.is_some() {
            local[j] = l;
        }
    }
    posed(s, &local)
}

/// Synthetic stand-ins for the clips (bodies without clips): 9 frames from
/// rest to the full pose.
type LocalPose = fn(&Skeleton, &str, f32) -> Vec<Option<Mat4>>;

fn synthetic(s: &Skeleton, pose: &str) -> Vec<Vec<Mat4>> {
    let (f, deg): (LocalPose, f32) = match pose {
        "test_arms_overhead" => (arm_raise_pose, 150.0),
        "test_forearm_twist" => (forearm_twist_pose, 90.0),
        _ => (fist_pose, 90.0),
    };
    (0..9).map(|k| both(s, f, deg * k as f32 / 8.0)).collect()
}

/// A clip GLB: the body itself, else a sibling tier's `body.glb`.
fn clips_for(bytes: &[u8], file: &Path) -> Option<Glb> {
    let has = |g: &Glb| g.animation_names().iter().any(|a| a == "grip_fist");
    if let Some(g) = Glb::parse(bytes).filter(has) {
        return Some(g);
    }
    let dir = file.parent()?;
    for t in ["game", "phone"] {
        if let Some(g) = std::fs::read(dir.join(t).join("body.glb"))
            .ok()
            .and_then(|b| Glb::parse(&b))
            .filter(has)
        {
            return Some(g);
        }
    }
    None
}

/// The skinning source per pose and frame with correctives `c` on.
fn corr_frames(
    c: &Correctives,
    g: &Glb,
    frames: &HashMap<String, Vec<Vec<Mat4>>>,
    skel: &Skeleton,
    pos: &[Point3],
) -> HashMap<String, Vec<Vec<Point3>>> {
    let mut m = HashMap::new();
    for (p, fr) in frames {
        let v: Vec<Vec<Point3>> = fr
            .iter()
            .enumerate()
            .map(|(k, pose)| {
                if p == "sfist" {
                    c.rules_only(skel, pose, pos)
                } else {
                    c.morphed_at(g, p, k, skel, pose, pos)
                }
            })
            .collect();
        m.insert(p.clone(), v);
    }
    m
}

pub struct Roots {
    pub baseline: PathBuf,
    pub cc0: PathBuf,
}

/// Loads `key` (`hero-woman/game`, `hero-man/full`, `cc0/game`).
pub fn load(key: &str, roots: &Roots) -> Result<Body, String> {
    let (hero, tier) = key
        .split_once('/')
        .ok_or_else(|| format!("{key}: want <hero>/<tier>"))?;
    let mut clips = None;
    let mut corr = None;
    let mut garment = None;
    let (pos, tris, wa, skel) = if hero == "cc0" {
        let d = &roots.cc0;
        let rd = |f: &str| {
            std::fs::read_to_string(d.join(f)).map_err(|e| format!("{}: {e}", d.join(f).display()))
        };
        let (mut p, mut t) = load_obj(&rd(&format!("body_{tier}.obj"))?);
        for g in ["shorts.obj", "top.obj"] {
            let (gp, gt) = load_obj(&rd(g)?);
            let o = p.len() as u32;
            p.extend_from_slice(&gp);
            t.extend(gt.iter().map(|x| x.map(|i| i + o)));
        }
        (p, t, None, load_cc0_skeleton(&rd("skeleton.txt")?)?)
    } else {
        let file = if tier == "full" {
            roots.baseline.join(hero).join("body_full.glb")
        } else {
            roots.baseline.join(hero).join(tier).join("body.glb")
        };
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let (p, t, w, s) = load_glb(&bytes).map_err(|e| format!("{key}: {e}"))?;
        clips = clips_for(&bytes, &file);
        corr = Glb::parse(&bytes).and_then(|g| Correctives::load(&g, &p));
        let gfile = file
            .parent()
            .unwrap()
            .join("garment_mh_sweatshirt-crew-crowd.glb");
        if let Ok(gb) = std::fs::read(&gfile) {
            let (gp, gt, gw, gskel) =
                load_glb(&gb).map_err(|e| format!("{}: {e}", gfile.display()))?;
            let jmap: Vec<u16> = gskel
                .bones
                .iter()
                .map(|x| s.find(&x.name).unwrap_or(0))
                .collect();
            garment = Some(Garment {
                pos: gp,
                idx: gt.iter().flatten().copied().collect(),
                wa: gw
                    .iter()
                    .map(|(j, w)| (j.map(|x| jmap[x as usize]), *w))
                    .collect(),
            });
        }
        (p, t, Some(w), s)
    };
    let idx: Vec<u32> = tris.iter().flatten().copied().collect();
    let wd = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
    let sh = Shells::new(&wd.positions, &wd.tris);
    let s = sh.largest().ok_or(format!("{key}: empty mesh"))? as u32;
    let mut rep = vec![usize::MAX; wd.positions.len()];
    for (i, &m) in wd.vert_map.iter().enumerate() {
        if (m as usize) < rep.len() && rep[m as usize] == usize::MAX {
            rep[m as usize] = i;
        }
    }
    let skin: Vec<[u32; 3]> = (0..wd.tris.len())
        .filter(|&t| sh.tri_shell[t] == s)
        .map(|t| wd.tris[t])
        .collect();
    let mut on_base = vec![false; pos.len()];
    let mut part = vec![1u8; tris.len()];
    let mut base_tris = Vec::new();
    for (t, &src) in wd.tri_src.iter().enumerate() {
        if sh.tri_shell[t] != s {
            for &v in &tris[src as usize] {
                on_base[v as usize] = true;
            }
            base_tris.push(tris[src as usize]);
        } else {
            part[src as usize] = 0;
        }
    }
    let base_verts: Vec<usize> = (0..pos.len()).filter(|&v| on_base[v]).collect();
    let wpos: Vec<Point3> = rep.iter().map(|&i| pos[i]).collect();
    let sidx: Vec<u32> = skin.iter().flatten().copied().collect();

    let mut frames = HashMap::new();
    let synthetic_frames = clips.is_none();
    for p in crate::params::POSES {
        let f = if p == "sfist" {
            vec![both(&skel, fist_pose, 90.0)]
        } else if let Some(g) = &clips {
            clip_frames(g, p, &skel)
        } else {
            synthetic(&skel, p)
        };
        frames.insert(p.to_string(), f);
    }
    let corr_src = match (&corr, &clips) {
        (Some(c), Some(g)) => Some(corr_frames(c, g, &frames, &skel, &pos)),
        _ => None,
    };
    let owner = metrics::nearest_owner(&wpos, &metrics::segments(&skel));
    let mut b = Body {
        hand: HandCtx::default(),
        reg: Regions::default(),
        skin_pairs: metrics::edge_pairs(&skin),
        base_pairs: metrics::edge_pairs(&base_tris),
        ring: metrics::rings(wpos.len(), &skin),
        base_wrist: Vec::new(),
        forearm: Vec::new(),
        rest_bvh: Bvh::from_indices(&wpos, &sidx),
        arm_under: Default::default(),
        shoulder_under: Default::default(),
        forearm_under: Default::default(),
        pos,
        tris,
        idx,
        wa,
        skel,
        rep,
        wpos,
        skin,
        sidx,
        base_verts,
        base_tris,
        part,
        frames,
        synthetic: synthetic_frames,
        corr_src,
        corr,
        clips,
        owner,
        garment,
    };
    b.hand = metrics::hand_ctx(&b);
    b.reg = metrics::regions(&b.skel, &b.wpos);
    b.base_wrist = b
        .pos
        .iter()
        .map(|&p| metrics::wrist_band(&b.skel, p))
        .collect();
    b.forearm = (0..b.wpos.len())
        .map(|v| {
            b.owner[v] != usize::MAX && metrics::base_name(&b.skel, b.owner[v]).contains("ForeArm")
        })
        .collect();
    b.arm_under = metrics::arm_under(&b);
    b.shoulder_under = metrics::region_under(&b, &b.reg.shoulder);
    b.forearm_under = metrics::region_under(&b, &b.forearm);
    Ok(b)
}

impl Body {
    /// The skinning source of `pose` frame `k`: the rest, or the rest with
    /// hlab's shipped correctives.
    pub fn src(&self, pose: &str, k: usize, shipped: bool) -> &[Point3] {
        match (&self.corr_src, shipped) {
            (Some(m), true) => &m[pose][k],
            _ => &self.pos,
        }
    }

    /// The skinning source per pose and frame with hlab's shoulder and
    /// elbow correctives rebuilt from weights `w` by hlab's rule (DQS − LBS,
    /// `tests/support/rebuild.rs`); other targets keep hlab's deltas.
    pub fn rebuilt_src(&self, w: &[Influences4]) -> Option<HashMap<String, Vec<Vec<Point3>>>> {
        let (c, g) = (self.corr.as_ref()?, self.clips.as_ref()?);
        let all: Vec<usize> = (0..self.pos.len()).collect();
        let r = crate::rebuild::rebuild(c, &self.skel, &self.pos, w, &all).corr;
        Some(corr_frames(&r, g, &self.frames, &self.skel, &self.pos))
    }

    pub fn has_correctives(&self) -> bool {
        self.corr_src.is_some()
    }

    /// Rough resident size (bytes) of what this body keeps.
    pub fn approx_bytes(&self) -> usize {
        let p = std::mem::size_of::<Point3>();
        let mut n =
            self.pos.len() * (p + 32) + self.tris.len() * 13 + self.wpos.len() * (p + 8 + 64);
        if let Some(m) = &self.corr_src {
            n += m
                .values()
                .map(|f| f.len() * self.pos.len() * p)
                .sum::<usize>();
        }
        n += self
            .frames
            .values()
            .map(|f| f.len() * self.skel.len() * 64)
            .sum::<usize>();
        n
    }
}
