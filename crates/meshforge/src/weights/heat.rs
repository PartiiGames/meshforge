//! `auto_weights`: bone heat diffusion with visibility, then the character passes
//! (design §4, milestone W2).
//!
//! Method: I. Baran, J. Popović, *Automatic Rigging and Animation of 3D
//! Characters*, SIGGRAPH 2007 [BP07], written from the paper (no code read).
//! Each weight column `w_j` solves `(K + M·H) w_j = M·H·p_j`, where `K` and
//! `M` are the robust Laplacian of Sharp & Crane 2020 (see [`super::laplacian`]),
//! `H_vv = c / d_v²` with `d_v` the distance from vertex `v` to the nearest
//! bone segment it can *see*, and `p_j(v) = 1` when that bone is `j`.
//!
//! Pipeline (`auto_weights_with`):
//! 1. Validate, weld (split seam vertices get identical weights), find shells,
//!    pick the body shells (design §3.1).
//! 2. Robust Laplacian on the body shells.
//! 3. Attachment: per vertex, the `visibility_candidates` nearest bone
//!    segments are tried in order with a BVH segment test; the first visible
//!    one (and any within 1% of its distance) is the vertex's bone. Vertices
//!    that see none get `H = 0` and are filled by the diffusion itself: the
//!    heat system is then a harmonic (Laplacian-energy) inpainting of them
//!    from their attached neighbours. A body shell with no visible bone at
//!    all is attached to its nearest bones without the visibility test, so
//!    the system stays SPD.
//! 4. Factor once, solve the bones in batches of [`RHS_BATCH`] right-hand
//!    sides folded into a per-vertex top-8 (memory `O(n·16)`, never
//!    `O(n·joints)`).
//! 5. Passes: twist ramp (§4.3), finger chains (§4.2), then the non-body
//!    shells: eyes rigid, teeth rigid to `Head`/`Jaw`, tongue and hair by
//!    chain projection (§4.4), everything else (garments, lashes,
//!    accessories) by `transfer_weights` from the weighted body, hair, eye
//!    and tongue joints excluded (closest point if the transfer fails).
//! 6. Optional smoothing, top-k, min-weight cut, normalisation, scatter to
//!    the input vertices. Every row is non-empty.

use super::api::{
    AutoWeightsOptions, JointRole, Method, ShellMethod, ShellReport, ShellRole, ShellSelector,
    ShoulderStyle, WeightsOutput, WeightsReport,
};
use super::bvh::Bvh;
use super::laplacian::{robust_laplacian, LaplacianOptions};
use super::post::{finalize4, finalize8, smooth, FinalizeOptions, Influences4, TopK};
use super::skeleton_roles::{default_roles, Chain, Rig};
use super::solver::{Solver, SolverOptions, SpdSolver, RHS_BATCH};
use super::weld::{extract, weld, Shells, SubMesh, Weld, UNMAPPED};
use super::{TriMeshRef, WeightsError};
use crate::math::{add, cross, dot, length, scale, sub, Aabb, Point3};
use crate::skin::{Influence, Skeleton, SkinWeights, MAX_INFLUENCES};

/// Ray parameter below which a hit counts as the ray's own start vertex.
const T_MIN: f32 = 1e-4;
/// Hits this close to the bone end of a visibility ray are ignored.
const T_END: f32 = 1e-3;

/// Leaf bones end at this fraction of the way from their joint to the
/// surface ([`Rig::fit_leaf_bones`]).
const LEAF_FIT: f32 = 0.75;

/// A large body shell holds a joint that a small shell also encloses only
/// if the joint lies deeper than this fraction of its depth in the small
/// shell below the large shell's surface ([`classify_shells`]).
const SURFACE_JOINT_FRAC: f32 = 0.25;

/// The reach cap's radius is at least this fraction of the bone's length
/// ([`reach_cap`]).
const LOCALITY_MIN_RADIUS: f32 = 0.2;

/// Smoothing steps over the rows the visibility rule changed (and their
/// one-ring), so the cut is not a hard edge.
const LOCALITY_SMOOTH: usize = 2;

/// Locality cut (a meshforge addition to [BP07]): heat decays only
/// exponentially, so a bone that owns a large region leaves ~1% weight far
/// away (an arm on the hip; see the T-shape test). Influences below [`LOCAL_SMALL`] whose bone is
/// more than [`LOCAL_FAR`] times farther than the vertex's nearest bone are
/// dropped before the passes.
const LOCAL_SMALL: f32 = 0.10;
const LOCAL_FAR: f32 = 2.0;

/// Automatic skin weights for `mesh` bound to `skel`, with default options.
///
/// Never panics and always returns one row per input vertex (4 influences,
/// descending, summing to 1). On invalid input it falls back to the nearest
/// deforming bone per vertex (or joint 0). Use [`auto_weights_with`] for the
/// report and errors.
pub fn auto_weights(mesh: &TriMeshRef, skel: &Skeleton) -> Vec<Influences4> {
    match auto_weights_with(mesh, skel, &AutoWeightsOptions::default()) {
        Ok(o) => o.weights,
        Err(_) => nearest_bone_fallback(mesh.positions, skel),
    }
}

/// Automatic skin weights with options, a [`WeightsReport`] and errors for
/// invalid input (bad indices, non-finite positions, bad skeleton, wrong
/// `joint_roles` length, no deforming joint).
pub fn auto_weights_with(
    mesh: &TriMeshRef,
    skel: &Skeleton,
    opts: &AutoWeightsOptions,
) -> Result<WeightsOutput, WeightsError> {
    let mut clock = Clock::start();
    let mut report = WeightsReport::default();
    mesh.validate()?;
    skel.validate()?;
    let roles = match &opts.joint_roles {
        Some(r) if r.len() != skel.len() => {
            return Err(WeightsError::JointRoleCount {
                roles: r.len(),
                joints: skel.len(),
            })
        }
        Some(r) => r.clone(),
        None => default_roles(skel),
    };
    let rig = Rig::new(skel, &roles);
    if rig.bones.is_empty() {
        return Err(WeightsError::NoDeformingJoints);
    }
    // Far out, squared distances overflow `f32` and no vertex can be bound
    // (every row would be left empty).
    let too_large = |p: &Point3| p.iter().any(|c| c.abs() > super::MAX_COORDINATE);
    if let Some(v) = mesh.positions.iter().position(too_large) {
        return Err(WeightsError::PositionTooLarge(v));
    }
    if let Some(j) = rig.pos.iter().position(too_large) {
        return Err(WeightsError::JointTooLarge(j));
    }
    let k_out = if opts.max_influences > 4 { 8 } else { 4 };
    let n_in = mesh.positions.len();
    if mesh.indices.is_empty() || n_in == 0 {
        let w = nearest_bone_rows(mesh.positions, &rig);
        report
            .warnings
            .push("no triangles: nearest bone per vertex".into());
        report.fallback_used = true;
        return Ok(WeightsOutput {
            weights8: (k_out == 8).then(|| w.iter().map(widen).collect()),
            weights: w,
            report,
        });
    }

    // 1. Weld, shells, roles.
    let wd = weld(mesh, opts.weld_epsilon_rel);
    let shells = Shells::new(&wd.positions, &wd.tris);
    clock.lap(&mut report, "weld");
    let shell_roles = classify_shells(&wd, &shells, &rig, opts);
    let body_tris: Vec<u32> = (0..shells.count())
        .filter(|&s| shell_roles[s] == ShellRole::Body)
        .flat_map(|s| shells.shell_tris(s).iter().copied())
        .collect();
    let body = extract(&wd.positions, &wd.tris, &body_tris);
    drop(body_tris);
    clock.lap(&mut report, "shells");

    // 2-4. Heat on the body.
    let heat = heat_solve(&body, &rig, opts, &mut report, &mut clock)?;
    let mut body_w = heat.weights;

    // 5. Passes on the body.
    let shoulder_mask = (opts.shoulder_style == ShoulderStyle::Correctives)
        .then(|| shoulder_hlab_pass(&mut body_w, &body.positions, &rig));
    let arm_ramp = shoulder_mask.is_some().then_some(HLAB_ARM_TWIST_RAMP);
    twist_pass(
        &mut body_w,
        &body.positions,
        &rig,
        opts.twist_ramp,
        arm_ramp,
    );
    if opts.hip_crease {
        hip::hip_crease_pass(&mut body_w, &body.positions, &rig, skel);
    }
    if opts.clavicle_sternum {
        clavicle::clavicle_sternum_pass(
            &mut body_w,
            &body.positions,
            &body.tris,
            &rig,
            skel,
            &heat.stiffness,
            k_out,
        );
    }
    if opts.face_jaw {
        face::face_jaw_pass(
            &mut body_w,
            &body.positions,
            &body.tris,
            &rig,
            skel,
            &heat.stiffness,
            k_out,
        );
    }
    // The Hlab shoulder's piecewise falloff leaves steps between the rows it
    // set and their neighbours: smooth the region it touched plus one ring.
    if let Some(mut mask) = shoulder_mask {
        let iters = HLAB_SHOULDER_SMOOTH;
        if iters > 0 && heat.stiffness.n() == mask.len() {
            let seed = mask.clone();
            for t in &body.tris {
                if t.iter().any(|&v| seed[v as usize]) {
                    for &v in t {
                        mask[v as usize] = true;
                    }
                }
            }
            smooth(&mut body_w, &heat.stiffness, iters, 0.5, Some(&mask));
        }
    }
    if opts.shoulder_smoothing > 0 && heat.stiffness.n() == body_w.len() {
        // Tapered: step i of n smooths a region shrunk by (1 − i/n), so the
        // centre gets every step and the edge one, with no hard mask edge
        // for a ledge to form at.
        let n_it = opts.shoulder_smoothing as usize;
        for it in 0..n_it {
            let f = 1.0 - it as f32 / n_it as f32;
            let mask = shoulder_region(&body.positions, &rig, f);
            if !mask.contains(&true) {
                break;
            }
            smooth(&mut body_w, &heat.stiffness, 1, 0.5, Some(&mask));
        }
    }
    if opts.finger_blend > 0.0 {
        finger_pass(
            &mut body_w,
            &body,
            &rig,
            opts.finger_blend,
            opts.finger_dorsal_shift,
            &heat.stiffness,
            opts.finger_smoothing,
            opts.finger_tip_lag,
            &GripOpts {
                palm_shift: opts.finger_palm_shift,
                root_smooth: opts.finger_root_smoothing,
                root_cos: opts.finger_root_cos,
                palm_widen: opts.finger_palm_widen,
                axial_widen: opts.finger_axial_widen,
                axial_widen_distal: opts.finger_axial_widen_distal,
                sparse_tip_lag: opts.finger_sparse_tip_lag,
                sparse_base_shift: opts.finger_sparse_base_shift,
                sparse_root_smooth: opts.finger_sparse_root_smoothing,
                thumb_base: opts.finger_thumb_base,
            },
        );
    }
    if opts.smoothing.iterations > 0 {
        smooth(
            &mut body_w,
            &heat.stiffness,
            opts.smoothing.iterations as usize,
            opts.smoothing.lambda,
            None,
        );
    }
    drop(heat.stiffness);
    clock.lap(&mut report, "passes");

    // Welded weights: body rows, then the other shells.
    let nw = wd.num_vertices();
    let mut welded = SkinWeights::new(nw);
    for (lv, &wv) in body.vert_of.iter().enumerate() {
        set_row(&mut welded, wv as usize, body_w.get(lv));
    }
    let others: Vec<usize> = (0..shells.count())
        .filter(|&s| shell_roles[s] != ShellRole::Body)
        .collect();
    let mut methods = vec![ShellMethod::Heat; shells.count()];
    if !others.is_empty() {
        // Only the closest-point fallback reads it; most inputs never do.
        let bvh = std::cell::OnceCell::new();
        let teeth_shells: Vec<usize> = others
            .iter()
            .copied()
            .filter(|&s| shell_roles[s] == ShellRole::Teeth)
            .collect();
        let mut tc = [0f32; 3];
        for &s in &teeth_shells {
            tc = add(tc, shell_centroid(s, &wd, &shells));
        }
        let teeth = (
            scale(tc, 1.0 / teeth_shells.len().max(1) as f32),
            teeth_shells.len(),
        );
        let transfer_shells: Vec<usize> = others
            .iter()
            .copied()
            .filter(|&s| shell_roles[s] == ShellRole::Other)
            .collect();
        if !transfer_shells.is_empty() {
            match transfer_from_body(&transfer_shells, &wd, &shells, &rig, opts, &body, &body_w) {
                Ok(mut rows) => {
                    cuff_cap(&mut rows, &wd.positions, &rig, skel, opts.sleeve_hand_cap);
                    for (wv, row) in rows {
                        set_row(&mut welded, wv as usize, &row);
                    }
                    for &s in &transfer_shells {
                        methods[s] = ShellMethod::Transfer;
                    }
                }
                Err(e) => report.warnings.push(format!(
                    "transfer to non-body shells failed ({e}); closest point used"
                )),
            }
        }
        for &s in &others {
            if methods[s] == ShellMethod::Transfer {
                continue;
            }
            methods[s] = weight_other_shell(
                s,
                shell_roles[s],
                &wd,
                &shells,
                &rig,
                opts,
                &body,
                &body_w,
                &bvh,
                teeth,
                &mut welded,
            );
        }
    }
    drop(body_w);
    // Rigid shells on request.
    for s in resolve_selectors(&opts.rigid_shells, &wd, &shells) {
        make_rigid(s, &wd, &shells, &mut welded);
        methods[s] = ShellMethod::Rigid;
    }
    for s in 0..shells.count() {
        report.shells.push(ShellReport {
            role: shell_roles[s],
            method: methods[s],
            vertices: shells.vertex_count[s] as usize,
            triangles: shells.shell_tris(s).len(),
        });
    }
    clock.lap(&mut report, "shell passes");

    // 6. Finalise and scatter.
    let fopts = FinalizeOptions {
        max_influences: k_out,
        min_weight: opts.min_weight,
    };
    let (mut rows4, _) = finalize4(&welded, &fopts);
    fill_empty(&mut rows4, &wd.positions, &rig);
    let rows8 = (k_out == 8).then(|| {
        let (mut r8, _) = finalize8(&welded, &fopts);
        for (r, r4) in r8.iter_mut().zip(&rows4) {
            if r.1[0] == 0.0 {
                *r = widen(r4);
            }
        }
        r8
    });
    drop(welded);
    let unmapped_fill = |rows: &[Influences4]| -> Vec<Influences4> {
        let mut out = wd.scatter(rows, ([0; 4], [0.0; 4]));
        let any = wd.vert_map.contains(&UNMAPPED);
        let all_bvh = any.then(|| Bvh::new(&wd.positions, &wd.tris));
        for (i, r) in out.iter_mut().enumerate() {
            if wd.vert_map[i] == UNMAPPED {
                *r = nearest_welded_row(mesh.positions[i], &wd, all_bvh.as_ref(), rows, &rig);
            }
        }
        out
    };
    let weights = unmapped_fill(&rows4);
    let weights8 = rows8.map(|r8| {
        let mut out = wd.scatter(&r8, ([0; 8], [0.0; 8]));
        for (i, r) in out.iter_mut().enumerate() {
            if wd.vert_map[i] == UNMAPPED {
                *r = widen(&weights[i]);
            }
        }
        out
    });
    clock.lap(&mut report, "finalize");
    Ok(WeightsOutput {
        weights,
        weights8,
        report,
    })
}

fn widen(r: &Influences4) -> ([u16; 8], [f32; 8]) {
    let mut j = [0u16; 8];
    let mut w = [0f32; 8];
    j[..4].copy_from_slice(&r.0);
    w[..4].copy_from_slice(&r.1);
    (j, w)
}

// ---------------------------------------------------------------- clock

/// Stage timer. `std::time::Instant` panics on `wasm32-unknown-unknown`, so
/// there the report simply has no timings.
struct Clock {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    t: std::time::Instant,
}

impl Clock {
    fn start() -> Clock {
        Clock {
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            t: std::time::Instant::now(),
        }
    }

    #[allow(unused_variables)]
    fn lap(&mut self, report: &mut WeightsReport, name: &'static str) {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            let now = std::time::Instant::now();
            report
                .timings_ms
                .push((name, (now - self.t).as_secs_f64() as f32 * 1e3));
            self.t = now;
        }
    }
}

// ---------------------------------------------------------------- parallel helpers

/// `(0..n).map(f).collect()`, in parallel with `rayon` (same result).
fn par_map<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync + Send) -> Vec<T> {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        (0..n).into_par_iter().map(f).collect()
    }
    #[cfg(not(feature = "rayon"))]
    {
        (0..n).map(f).collect()
    }
}

// ---------------------------------------------------------------- shells

/// Generalised winding number of `p` with respect to the triangles `tri_ids`
/// (A. Jacobson, L. Kavan, O. Sorkine-Hornung, *Robust Inside-Outside
/// Segmentation using Generalized Winding Numbers*, SIGGRAPH 2013): the sum
/// of signed solid angles over 4π, using the formula of Van Oosterom and
/// Strackee (1983). About 1 inside a closed shell, 0 outside, in between
/// for open shells. Orientation-dependent, so the caller takes `|w|`.
fn winding_number(p: Point3, pos: &[Point3], tris: &[[u32; 3]], tri_ids: &[u32]) -> f64 {
    let mut sum = 0f64;
    for &t in tri_ids {
        let [a, b, c] = tris[t as usize].map(|v| {
            let q = sub(pos[v as usize], p);
            [q[0] as f64, q[1] as f64, q[2] as f64]
        });
        let la = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        let lb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
        let lc = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        let d3 = |x: [f64; 3], y: [f64; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
        let det = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
        let den = la * lb * lc + d3(a, b) * lc + d3(b, c) * la + d3(c, a) * lb;
        // libm: the same bits on every target (std uses the platform libm).
        sum += 2.0 * libm::atan2(det, den);
    }
    sum / (4.0 * std::f64::consts::PI)
}

/// Distance from `p` to the surface of shell `s` (brute force).
fn shell_distance(p: Point3, wd: &Weld, shells: &Shells, s: usize) -> f32 {
    shells
        .shell_tris(s)
        .iter()
        .map(|&t| {
            let v = wd.tris[t as usize].map(|i| wd.positions[i as usize]);
            length(sub(super::bvh::closest_on_tri(p, &v).0, p))
        })
        .fold(f32::INFINITY, f32::min)
}

fn shell_aabb(s: usize, wd: &Weld, shells: &Shells) -> Aabb {
    Aabb::from_points(
        shells
            .shell_tris(s)
            .iter()
            .flat_map(|&t| wd.tris[t as usize].map(|v| wd.positions[v as usize])),
    )
    .unwrap_or(Aabb {
        min: [0.0; 3],
        max: [0.0; 3],
    })
}

fn in_box(b: &Aabb, p: Point3, pad: f32) -> bool {
    (0..3).all(|k| p[k] >= b.min[k] - pad && p[k] <= b.max[k] + pad)
}

fn shell_centroid(s: usize, wd: &Weld, shells: &Shells) -> Point3 {
    let mut c = [0f64; 3];
    let mut a = 0f64;
    for &t in shells.shell_tris(s) {
        let p = wd.tris[t as usize].map(|v| wd.positions[v as usize]);
        let ar = 0.5 * length(cross(sub(p[1], p[0]), sub(p[2], p[0]))) as f64 + 1e-30;
        for k in 0..3 {
            c[k] += ar * (p[0][k] + p[1][k] + p[2][k]) as f64 / 3.0;
        }
        a += ar;
    }
    c.map(|x| (x / a.max(1e-30)) as f32)
}

/// Shells picked by `sel` (sorted, unique).
fn resolve_selectors(sel: &[ShellSelector], wd: &Weld, shells: &Shells) -> Vec<usize> {
    let mut out = Vec::new();
    for s in sel {
        match s {
            ShellSelector::Index(i) => {
                if (*i as usize) < shells.count() {
                    out.push(*i as usize);
                }
            }
            ShellSelector::TriangleRange(r) => {
                for (t, &src) in wd.tri_src.iter().enumerate() {
                    if r.contains(&src) {
                        out.push(shells.tri_shell[t] as usize);
                    }
                }
            }
            ShellSelector::ContainsVertex(v) => {
                if let Some(&w) = wd.vert_map.get(*v as usize) {
                    if w != UNMAPPED {
                        let s = shells.vert_shell[w as usize];
                        if s != u32::MAX {
                            out.push(s as usize);
                        }
                    }
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// True if `p` is enclosed by the body: at least 12 of 14 rays (axes and
/// diagonals) hit a body triangle within `reach`. Teeth sit in the mouth (only the lips
/// opening lets a ray out); a beard or brows next to the mouth are outside.
/// (Parity does not work: the mouth cavity is topologically outside.)
fn inside_body(
    p: Point3,
    reach: f32,
    bvh: &mut Option<Bvh>,
    wd: &Weld,
    shells: &Shells,
    roles: &[ShellRole],
) -> bool {
    let bvh = bvh.get_or_insert_with(|| {
        let tris: Vec<[u32; 3]> = (0..shells.count())
            .filter(|&s| roles[s] == ShellRole::Body)
            .flat_map(|s| shells.shell_tris(s).iter().map(|&t| wd.tris[t as usize]))
            .collect();
        Bvh::new(&wd.positions, &tris)
    });
    let mut dirs: Vec<[f32; 3]> = vec![
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let k = 1.0 / 3f32.sqrt();
    for sx in [-k, k] {
        for sy in [-k, k] {
            for sz in [-k, k] {
                dirs.push([sx, sy, sz]);
            }
        }
    }
    dirs.iter()
        .filter(|&&d| bvh.intersect_any(p, scale(d, reach), 0.0, 1.0))
        .count()
        >= 12
}

/// Start of the bone that ends at `Head` (the neck), if any.
fn neck_of_head(rig: &Rig) -> Option<Point3> {
    let hp = rig.pos[rig.head? as usize];
    rig.bones
        .iter()
        .find(|b| b.b == hp && b.a != hp)
        .map(|b| b.a)
}

/// Role of every shell (design §3.1, §4.4).
fn classify_shells(
    wd: &Weld,
    shells: &Shells,
    rig: &Rig,
    opts: &AutoWeightsOptions,
) -> Vec<ShellRole> {
    let ns = shells.count();
    let mut roles = vec![ShellRole::Other; ns];
    if ns == 0 {
        return roles;
    }
    let boxes: Vec<Aabb> = (0..ns).map(|s| shell_aabb(s, wd, shells)).collect();
    if let Some(sel) = &opts.body_shells {
        for s in resolve_selectors(sel, wd, shells) {
            roles[s] = ShellRole::Body;
        }
    } else {
        let total: f64 = shells.area.iter().sum();
        let body_joints: Vec<Point3> = rig.bones.iter().map(|b| b.a).collect();
        let big: Vec<usize> = (0..ns).filter(|&s| shells.area[s] >= 0.2 * total).collect();
        if big.len() > 1 {
            // Body and garments merged (hlab fuses the base layer into the
            // skin): several large shells. The body encloses the most
            // deforming joints; keep shells enclosing at least half as many.
            let inside: Vec<usize> = big
                .iter()
                .map(|&s| {
                    let tri_ids = shells.shell_tris(s);
                    body_joints
                        .iter()
                        .filter(|&&p| {
                            in_box(&boxes[s], p, 0.0)
                                && winding_number(p, &wd.positions, &wd.tris, tri_ids).abs() > 0.5
                        })
                        .count()
                })
                .collect();
            let best = inside.iter().copied().max().unwrap_or(0);
            for (k, &s) in big.iter().enumerate() {
                if 2 * inside[k] >= best {
                    roles[s] = ShellRole::Body;
                }
            }
        } else {
            for &s in &big {
                roles[s] = ShellRole::Body;
            }
        }
        for s in 0..ns {
            if big.contains(&s) {
                continue;
            }
            // A small shell is body if it encloses a deforming joint that no
            // large body shell encloses: the hands and head of a body cut
            // under its clothes, but not jeans fused over an uncut leg.
            // Eyes, teeth and tongue enclose no deforming joint.
            //
            // A joint on a large shell's surface (a wrist joint at the end
            // cap of a sleeve, with the hand a separate part) is not held
            // by that shell: the winding number there is near the 0.5
            // threshold and unstable, so a mirrored copy could classify the
            // other way. The large shell holds the joint only when it lies
            // at least `SURFACE_JOINT_FRAC` of its depth in the small shell
            // below the large shell's surface. A joint on BOTH surfaces
            // (depth 0 in each) is not covered: 0 > 0.25 * 0 is false, so
            // the small shell claims it whenever its own winding number
            // passes 0.5, which is as unstable as before.
            let tri_ids = shells.shell_tris(s);
            let diag = length(boxes[s].size());
            if tri_ids.len() < 8 || diag <= 0.0 {
                continue;
            }
            let inside = body_joints.iter().any(|&p| {
                if !(in_box(&boxes[s], p, 0.0)
                    && winding_number(p, &wd.positions, &wd.tris, tri_ids).abs() > 0.5)
                {
                    return false;
                }
                let depth = std::cell::OnceCell::new();
                !big.iter().any(|&b| {
                    roles[b] == ShellRole::Body
                        && in_box(&boxes[b], p, 0.0)
                        && winding_number(p, &wd.positions, &wd.tris, shells.shell_tris(b)).abs()
                            > 0.5
                        && shell_distance(p, wd, shells, b)
                            > SURFACE_JOINT_FRAC
                                * *depth.get_or_init(|| shell_distance(p, wd, shells, s))
                })
            });
            if inside {
                roles[s] = ShellRole::Body;
            }
        }
    }
    if !roles.contains(&ShellRole::Body) {
        if let Some(s) = shells.largest() {
            roles[s] = ShellRole::Body;
        }
    }
    // Non-body shells: eyes, tongue, teeth, hair, other. The body BVH for
    // the teeth inside test is built on first use.
    let mut body_bvh: Option<Bvh> = None;
    // Head region radius: 1.5 × the neck–head distance (or 2 × head–jaw).
    let head_size = rig.head.map(|h| {
        let hp = rig.pos[h as usize];
        let d = neck_of_head(rig)
            .map(|n| length(sub(hp, n)))
            .or(rig.jaw.map(|j| 2.0 * length(sub(hp, rig.pos[j as usize]))))
            .unwrap_or(0.0);
        1.5 * d
    });
    for s in 0..ns {
        if roles[s] == ShellRole::Body {
            continue;
        }
        let b = &boxes[s];
        let pad = 0.05 * length(b.size());
        // An eyeball encloses its joint (a hemisphere still gives ~0.5);
        // lashes and lids around it do not.
        let tri_ids = shells.shell_tris(s);
        if rig.eyes.iter().any(|&e| {
            let p = rig.pos[e as usize];
            in_box(b, p, 0.0) && winding_number(p, &wd.positions, &wd.tris, tri_ids).abs() > 0.3
        }) {
            roles[s] = ShellRole::Eye;
            continue;
        }
        // The tongue encloses its chain; teeth arcs next to it do not.
        let is_tongue = rig.tongues.iter().any(|t| {
            let inside = t
                .joints
                .iter()
                .filter(|&&j| {
                    let p = rig.pos[j as usize];
                    in_box(b, p, pad)
                        && winding_number(p, &wd.positions, &wd.tris, tri_ids).abs() > 0.5
                })
                .count();
            2 * inside >= t.joints.len()
        });
        if is_tongue {
            roles[s] = ShellRole::Tongue;
            continue;
        }
        let c = shell_centroid(s, wd, shells);
        if let (Some(head), Some(jaw), Some(size)) = (rig.head, rig.jaw, head_size) {
            let (hp, jp) = (rig.pos[head as usize], rig.pos[jaw as usize]);
            let in_head = length(sub(c, hp)) < size;
            let nearest = (0..rig.pos.len())
                .filter(|&j| rig.roles[j] != JointRole::NonDeform)
                .min_by(|&a, &b| {
                    length(sub(c, rig.pos[a]))
                        .total_cmp(&length(sub(c, rig.pos[b])))
                        .then(a.cmp(&b))
                });
            let mouthy = nearest.is_some_and(|j| {
                j as u16 == jaw
                    || rig.roles[j] == JointRole::Tongue
                    || (j as u16 == head && length(sub(c, jp)) < length(sub(c, hp)))
            });
            if in_head && mouthy && inside_body(c, 0.5 * size, &mut body_bvh, wd, shells, &roles) {
                roles[s] = ShellRole::Teeth;
                continue;
            }
        }
        if !rig.hair.is_empty() {
            // Hair if most sampled vertices are nearer a hair segment than any
            // body bone.
            let tri_ids = shells.shell_tris(s);
            let step = (tri_ids.len() / 64).max(1);
            let (mut hair, mut total, mut root) = (0usize, 0usize, 0usize);
            for &t in tri_ids.iter().step_by(step) {
                let p = wd.positions[wd.tris[t as usize][0] as usize];
                let db = rig
                    .bones
                    .iter()
                    .map(|b| b.closest(p).1)
                    .fold(f32::INFINITY, f32::min);
                let (dh, seg) = rig
                    .hair
                    .iter()
                    .map(|h| {
                        let (i, _, d2) = h.project(p);
                        (d2, i)
                    })
                    .fold((f32::INFINITY, 0), |a, b| if b.0 < a.0 { b } else { a });
                total += 1;
                if dh < db {
                    hair += 1;
                    if seg == 0 {
                        root += 1;
                    }
                }
            }
            // Hair grows from the scalp: a hair shell reaches the chains'
            // first segments. A collar or hood near the chain tips (hair
            // hanging to the neck) is nearer the hair than any body bone,
            // but never reaches the roots.
            if 2 * hair > total && 10 * root >= hair {
                roles[s] = ShellRole::Hair;
                continue;
            }
        }
    }
    roles
}

// ---------------------------------------------------------------- heat solve

struct HeatResult {
    /// Per body vertex, up to 8 influences (not normalised).
    weights: SkinWeights,
    /// The heat system matrix `K + M·H`. Its off-diagonal is `K`'s, which is
    /// all that smoothing reads.
    stiffness: super::sparse::SymCsc,
}

/// Attachment of one vertex: its heat and the bones that share it.
#[derive(Clone, Default)]
struct Attach {
    /// `c / d²`, or 0 if unattached.
    h: f64,
    /// Bone indices (into `rig.bones`), up to 4, equal shares.
    bones: [u16; 4],
    count: u8,
}

/// The `c` nearest bones of `p`: `(squared distance, bone index)` ascending.
fn nearest_bones(p: Point3, rig: &Rig, c: usize, out: &mut Vec<(f32, u16)>) {
    out.clear();
    for (i, b) in rig.bones.iter().enumerate() {
        let d2 = b.closest(p).1;
        if out.len() < c {
            out.push((d2, i as u16));
            out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        } else if d2 < out[c - 1].0 {
            out[c - 1] = (d2, i as u16);
            out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        }
    }
}

/// `origin` is where the visibility rays start: the vertex pushed slightly
/// inside along its normal (see [`ray_origins`]).
#[allow(clippy::too_many_arguments)]
fn attach_vertex(
    p: Point3,
    origin: Point3,
    rig: &Rig,
    bvh: Option<&Bvh>,
    cands: usize,
    heat_c: f64,
    d_floor: f32,
) -> Attach {
    let mut near = Vec::with_capacity(cands);
    nearest_bones(p, rig, cands.max(1), &mut near);
    let visible = |bi: u16| -> bool {
        let Some(bvh) = bvh else { return true };
        let b = &rig.bones[bi as usize];
        let (t, _) = b.closest(p);
        let c = add(b.a, scale(sub(b.b, b.a), t));
        // The far end stops just short of the bone: a bone point that lies
        // on the surface itself (a joint on a cap) still counts as seen.
        !bvh.intersect_any(origin, sub(c, origin), T_MIN, 1.0 - T_END)
    };
    let mut a = Attach::default();
    let mut best: Option<f32> = None;
    for &(d2, bi) in &near {
        if let Some(bd) = best {
            // Within 1% of the nearest visible distance: share (as [BP07]).
            if d2.sqrt() > 1.01 * bd {
                break;
            }
        }
        if !visible(bi) {
            continue;
        }
        let d = d2.sqrt();
        if best.is_none() {
            best = Some(d);
            let d = d.max(d_floor) as f64;
            a.h = heat_c / (d * d);
        }
        if (a.count as usize) < a.bones.len() {
            a.bones[a.count as usize] = bi;
            a.count += 1;
        }
    }
    a
}

/// Visibility ray origins: each vertex moved inside along its area-weighted
/// normal by `RAY_INSET × diag`, at most a quarter of its shortest edge
/// (design §4.1, `v − ε·n`). From the vertex itself a ray towards a bone
/// grazes the neighbouring triangles wherever the surface is concave (creases,
/// knuckles, the sides of the nose) and counts as blocked.
fn ray_origins(pos: &[Point3], tris: &[[u32; 3]], diag: f32) -> Vec<Point3> {
    let n = pos.len();
    let mut nrm = vec![[0f32; 3]; n];
    let mut short = vec![f32::INFINITY; n];
    for t in tris {
        let [a, b, c] = t.map(|i| pos[i as usize]);
        let f = cross(sub(b, a), sub(c, a));
        for k in 0..3 {
            let v = t[k] as usize;
            nrm[v] = add(nrm[v], f);
            let e1 = length(sub(pos[t[(k + 1) % 3] as usize], pos[v]));
            let e2 = length(sub(pos[t[(k + 2) % 3] as usize], pos[v]));
            short[v] = short[v].min(e1).min(e2);
        }
    }
    (0..n)
        .map(|v| {
            let l = length(nrm[v]);
            if l <= 0.0 || !short[v].is_finite() {
                return pos[v];
            }
            let eps = (RAY_INSET * diag).min(0.25 * short[v]);
            sub(pos[v], scale(nrm[v], eps / l))
        })
        .collect()
}

/// See [`ray_origins`].
const RAY_INSET: f32 = 5e-4;

fn heat_solve(
    body: &SubMesh,
    rig: &Rig,
    opts: &AutoWeightsOptions,
    report: &mut WeightsReport,
    clock: &mut Clock,
) -> Result<HeatResult, WeightsError> {
    let n = body.positions.len();
    let lap = robust_laplacian(&body.positions, &body.tris, &LaplacianOptions::default());
    clock.lap(report, "laplacian");

    // Attachment with visibility.
    let diag = Aabb::from_points(body.positions.iter().copied())
        .map(|b| length(b.size()))
        .unwrap_or(1.0);
    let d_floor = 1e-4 * diag.max(1e-12);
    let cands = (opts.visibility_candidates as usize).clamp(1, 32);
    let heat_c = if opts.heat_c > 0.0 && opts.heat_c.is_finite() {
        opts.heat_c as f64
    } else {
        1.0
    };
    let bvh = Bvh::new(&body.positions, &body.tris);
    // Leaf bones (no tip joint) end inside the body, not through it.
    let mut fitted = rig.clone();
    fitted.fit_leaf_bones(&bvh, LEAF_FIT);
    let rig = &fitted;
    let origins = ray_origins(&body.positions, &body.tris, diag);
    clock.lap(report, "bvh");
    let mut att: Vec<Attach> = par_map(n, |v| {
        attach_vertex(
            body.positions[v],
            origins[v],
            rig,
            Some(&bvh),
            cands,
            heat_c,
            d_floor,
        )
    });
    // The reach cap reads the BVH and the ray origins again.
    let bvh = opts.locality.map(|_| bvh);
    // Shells with no attached vertex, and (Method::Heat) unattached vertices,
    // attach to their nearest bone without the visibility test.
    let sub_shells = Shells::new(&body.positions, &body.tris);
    let mut shell_attached = vec![false; sub_shells.count()];
    for v in 0..n {
        let s = sub_shells.vert_shell[v];
        if s != u32::MAX && att[v].h > 0.0 {
            shell_attached[s as usize] = true;
        }
    }
    let mut unattached = 0usize;
    let mut forced_shells = 0usize;
    for v in 0..n {
        if att[v].h > 0.0 {
            continue;
        }
        let s = sub_shells.vert_shell[v];
        let shell_ok = s != u32::MAX && shell_attached[s as usize];
        if shell_ok {
            unattached += 1;
        }
        if !shell_ok || opts.method == Method::Heat {
            let p = body.positions[v];
            att[v] = attach_vertex(p, p, rig, None, 1, heat_c, d_floor);
        }
    }
    for (s, &a) in shell_attached.iter().enumerate() {
        if !a && sub_shells.vertex_count[s] > 0 {
            forced_shells += 1;
        }
    }
    drop(sub_shells);
    report.unattached_vertices = unattached;
    if forced_shells > 0 {
        report.warnings.push(format!(
            "{forced_shells} body shell(s) see no bone; attached to the nearest bone without visibility"
        ));
    }
    let ratio = unattached as f32 / n.max(1) as f32;
    if ratio > opts.unattached_fallback_ratio {
        report.fallback_used = true;
        report.warnings.push(format!(
            "{:.1}% of body vertices see no bone; they were inpainted by the diffusion",
            100.0 * ratio
        ));
    }
    clock.lap(report, "attach");

    // System matrix K + M·H, in place.
    let mut a = lap.stiffness;
    let mh: Vec<f64> = (0..n).map(|v| lap.mass[v] * att[v].h).collect();
    a.add_diag(&mh);
    drop(lap.mass);
    // Right-hand sides per bone: (vertex, value) lists.
    let nb = rig.bones.len();
    let mut start = vec![0u32; nb + 1];
    for at in &att {
        for &b in &at.bones[..at.count as usize] {
            start[b as usize + 1] += 1;
        }
    }
    for b in 0..nb {
        start[b + 1] += start[b];
    }
    let mut fill = start.clone();
    let mut entries = vec![(0u32, 0f64); start[nb] as usize];
    for (v, at) in att.iter().enumerate() {
        let share = 1.0 / at.count.max(1) as f64;
        for &b in &at.bones[..at.count as usize] {
            entries[fill[b as usize] as usize] = (v as u32, mh[v] * share);
            fill[b as usize] += 1;
        }
    }
    let owners: Vec<([u16; 4], u8)> = if opts.locality.is_some() {
        att.iter().map(|a| (a.bones, a.count)).collect()
    } else {
        Vec::new()
    };
    drop(att);
    drop(mh);
    drop(fill);
    let solver = Solver::new(
        &a,
        &SolverOptions {
            max_factor_bytes: opts.max_factor_bytes,
            ..Default::default()
        },
    )?;
    clock.lap(report, "factor");

    // Bones that attach to at least one vertex; the rest have zero columns.
    let active: Vec<u16> = (0..nb)
        .filter(|&b| start[b + 1] > start[b])
        .map(|b| b as u16)
        .collect();
    #[cfg(feature = "rayon")]
    let group = rayon::current_num_threads().clamp(1, 4);
    #[cfg(not(feature = "rayon"))]
    let group = 1usize;
    let per = RHS_BATCH * group;
    let mut topk = TopK::new(n, MAX_INFLUENCES);
    let mut buf = vec![0f64; n * per.min(active.len().max(1))];
    for chunk in active.chunks(per) {
        let cols = &mut buf[..n * chunk.len()];
        cols.fill(0.0);
        for (c, &b) in chunk.iter().enumerate() {
            let col = &mut cols[c * n..(c + 1) * n];
            for &(v, x) in &entries[start[b as usize] as usize..start[b as usize + 1] as usize] {
                col[v as usize] = x;
            }
        }
        solver.solve_in_place(cols, chunk.len());
        let joints: Vec<u16> = chunk.iter().map(|&b| rig.bones[b as usize].joint).collect();
        topk.fold_batch(&joints, cols, None);
    }
    drop(buf);
    drop(solver);
    report.negative_clamped += topk.negative_clamped;
    let mut weights = topk.into_skin_weights();
    locality_cut(&mut weights, &body.positions, rig);
    if let (Some(loc), Some(bvh)) = (opts.locality, bvh.as_ref()) {
        let hidden = reach_cap(
            &mut weights,
            &body.positions,
            &body.tris,
            rig,
            bvh,
            &origins,
            &owners,
            &loc,
        );
        // Soften the visibility cut: two smoothing steps over the rows it
        // changed and their one-ring, then the hidden joints are taken off
        // those rows again, so no weight comes back where its bone is not
        // seen.
        if hidden.iter().any(|h| !h.is_empty()) {
            let mut mask: Vec<bool> = hidden.iter().map(|h| !h.is_empty()).collect();
            for t in &body.tris {
                if t.iter().any(|&v| !hidden[v as usize].is_empty()) {
                    for &v in t {
                        mask[v as usize] = true;
                    }
                }
            }
            smooth(&mut weights, &a, LOCALITY_SMOOTH, 0.5, Some(&mask));
            for (v, h) in hidden.iter().enumerate() {
                if h.is_empty() {
                    continue;
                }
                let row: Vec<Influence> = weights
                    .get(v)
                    .iter()
                    .filter(|i| !h.contains(&i.bone))
                    .copied()
                    .collect();
                if !row.is_empty() {
                    set_row(&mut weights, v, &row);
                } else {
                    // Only hidden joints left: the attachment bones.
                    let (bs, c) = owners[v];
                    let r: Vec<Influence> = bs[..c as usize]
                        .iter()
                        .map(|&b| Influence {
                            bone: rig.bones[b as usize].joint,
                            weight: 1.0 / c.max(1) as f32,
                        })
                        .collect();
                    if !r.is_empty() {
                        set_row(&mut weights, v, &r);
                    }
                }
            }
        }
        clock.lap(report, "locality");
    }
    clock.lap(report, "solve");
    Ok(HeatResult {
        weights,
        stiffness: a,
    })
}

/// The reach cap and visibility rule of [`AutoWeightsOptions::locality`]
/// (design §21). `owners` are the attachment bones of each vertex (indices
/// into `rig.bones`). A row that would lose all its weight keeps its
/// attachment bones; an unattached one is filled from its neighbours.
/// Returns, per row, the joints the visibility rule took off it.
#[allow(clippy::too_many_arguments)]
fn reach_cap(
    w: &mut SkinWeights,
    pos: &[Point3],
    tris: &[[u32; 3]],
    rig: &Rig,
    bvh: &Bvh,
    origins: &[Point3],
    owners: &[([u16; 4], u8)],
    loc: &super::api::Locality,
) -> Vec<Vec<u16>> {
    let n = pos.len();
    let nb = rig.bones.len();
    if n == 0 || nb == 0 || owners.len() != n || w.len() != n {
        return vec![Vec::new(); n];
    }
    let mut seg_of = vec![u32::MAX; rig.pos.len()];
    for (i, b) in rig.bones.iter().enumerate() {
        seg_of[b.joint as usize] = i as u32;
    }
    let owns = |v: usize, b: usize| {
        let (bs, c) = owners[v];
        bs[..c as usize].contains(&(b as u16))
    };
    // Edge graph (CSR), lengths as weights.
    let mut deg = vec![0u32; n + 1];
    for t in tris {
        for k in 0..3 {
            deg[t[k] as usize + 1] += 2;
        }
    }
    for v in 0..n {
        deg[v + 1] += deg[v];
    }
    let mut fill = deg.clone();
    let mut adj = vec![(0u32, 0f32); deg[n] as usize];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
            let l = length(sub(pos[a], pos[b]));
            adj[fill[a] as usize] = (b as u32, l);
            fill[a] += 1;
            adj[fill[b] as usize] = (a as u32, l);
            fill[b] += 1;
        }
    }
    // Per bone: its own vertices, their median distance to it (radius),
    // and the vertices whose row it is in.
    let mut own: Vec<Vec<u32>> = vec![Vec::new(); nb];
    let mut rows_of: Vec<Vec<u32>> = vec![Vec::new(); nb];
    for v in 0..n {
        let (bs, c) = owners[v];
        for &b in &bs[..c as usize] {
            own[b as usize].push(v as u32);
        }
        for i in w.get(v) {
            if let Some(&b) = seg_of.get(i.bone as usize) {
                if b != u32::MAX {
                    rows_of[b as usize].push(v as u32);
                }
            }
        }
    }
    // Factor per (vertex, bone) below 1, sparse: (vertex, bone, factor).
    let mut factors: Vec<(u32, u16, f32)> = Vec::new();
    let mut dist = vec![f32::INFINITY; n];
    let mut touched: Vec<u32> = Vec::new();
    let mut heap = std::collections::BinaryHeap::new();
    for b in 0..nb {
        if rows_of[b].is_empty() {
            continue;
        }
        let bone = &rig.bones[b];
        let min_radius = LOCALITY_MIN_RADIUS * length(sub(bone.b, bone.a));
        // Weight but no own vertex (no vertex attached to the bone): measure
        // from the weighted vertices nearest the bone (within 1.5 x the
        // nearest's distance), with the radius from the bone's length.
        let (sources, radius) = if own[b].is_empty() {
            let d: Vec<(f32, u32)> = rows_of[b]
                .iter()
                .map(|&v| (bone.closest(pos[v as usize]).1.sqrt(), v))
                .collect();
            let near = d.iter().map(|x| x.0).fold(f32::INFINITY, f32::min);
            let src: Vec<u32> = d.iter().filter(|x| x.0 <= 1.5 * near).map(|x| x.1).collect();
            (src, min_radius.max(1e-6))
        } else {
            let mut r: Vec<f32> = own[b]
                .iter()
                .map(|&v| bone.closest(pos[v as usize]).1.sqrt())
                .collect();
            r.sort_by(f32::total_cmp);
            // At least a fifth of the bone's length, so a part holding only
            // a sliver of the bone's region (a hand without its sleeve)
            // still blends across the joint.
            (own[b].clone(), r[r.len() / 2].max(min_radius).max(1e-6))
        };
        let (r0, r1) = (loc.start * radius, loc.end.max(loc.start + 1e-3) * radius);
        for &v in &sources {
            dist[v as usize] = 0.0;
            touched.push(v);
            heap.push(std::cmp::Reverse((0u32, v)));
        }
        while let Some(std::cmp::Reverse((dk, v))) = heap.pop() {
            let dv = f32::from_bits(dk);
            if dv > dist[v as usize] || dv > r1 {
                continue;
            }
            for &(u, l) in &adj[deg[v as usize] as usize..deg[v as usize + 1] as usize] {
                let nd = dv + l;
                if nd < dist[u as usize] && nd <= r1 {
                    if dist[u as usize] == f32::INFINITY {
                        touched.push(u);
                    }
                    dist[u as usize] = nd;
                    heap.push(std::cmp::Reverse((nd.to_bits(), u)));
                }
            }
        }
        for &v in &rows_of[b] {
            let d = dist[v as usize];
            let f = if d <= r0 {
                1.0
            } else if d >= r1 {
                0.0
            } else {
                1.0 - smoothstep((d - r0) / (r1 - r0))
            };
            if f < 1.0 {
                factors.push((v, b as u16, f));
            }
        }
        for &v in &touched {
            dist[v as usize] = f32::INFINITY;
        }
        touched.clear();
    }
    // Visibility: a bone no point of which a ray from just inside the
    // vertex reaches without crossing the surface gives no weight there.
    let hidden: Vec<Vec<u16>> = if loc.visibility {
        par_map(n, |v| {
            let mut out = Vec::new();
            for i in w.get(v) {
                let Some(&b) = seg_of.get(i.bone as usize) else {
                    continue;
                };
                if b == u32::MAX || owns(v, b as usize) {
                    continue;
                }
                let bone = &rig.bones[b as usize];
                let (t, _) = bone.closest(pos[v]);
                let o = origins[v];
                let seen = [t.clamp(0.1, 0.9), 0.25, 0.5, 0.75].iter().any(|&t| {
                    let c = add(bone.a, scale(sub(bone.b, bone.a), t));
                    !bvh.intersect_any(o, sub(c, o), T_MIN, 1.0 - T_END)
                });
                if !seen {
                    out.push(b as u16);
                }
            }
            out
        })
    } else {
        vec![Vec::new(); n]
    };
    let mut fac_of: Vec<Vec<(u16, f32)>> = vec![Vec::new(); n];
    for (v, b, f) in factors {
        fac_of[v as usize].push((b, f));
    }
    for v in 0..n {
        if fac_of[v].is_empty() && hidden[v].is_empty() {
            continue;
        }
        let row: Vec<Influence> = w
            .get(v)
            .iter()
            .map(|i| {
                let b = seg_of.get(i.bone as usize).copied().unwrap_or(u32::MAX);
                if b == u32::MAX {
                    return *i;
                }
                let b = b as u16;
                let mut f = fac_of[v].iter().find(|x| x.0 == b).map_or(1.0, |x| x.1);
                if hidden[v].contains(&b) {
                    f = 0.0;
                }
                Influence {
                    bone: i.bone,
                    weight: i.weight * f,
                }
            })
            .collect();
        if row.iter().any(|i| i.weight > 0.0) {
            set_row(w, v, &row);
        } else {
            let (bs, c) = owners[v];
            let r: Vec<Influence> = bs[..c as usize]
                .iter()
                .map(|&b| Influence {
                    bone: rig.bones[b as usize].joint,
                    weight: 1.0 / c.max(1) as f32,
                })
                .collect();
            // Unattached rows that lost every joint are filled below.
            set_row(w, v, &r);
        }
    }
    // Rows left empty take the mean of their filled neighbours, ring by
    // ring along the surface (never across a gap).
    let mut empty: Vec<u32> = (0..n as u32).filter(|&v| w.get(v as usize).is_empty()).collect();
    let mut acc: Vec<Influence> = Vec::new();
    while !empty.is_empty() {
        let mut filled = Vec::new();
        let mut rest = Vec::new();
        for &v in &empty {
            acc.clear();
            let mut k = 0usize;
            for &(u, _) in &adj[deg[v as usize] as usize..deg[v as usize + 1] as usize] {
                let row = w.get(u as usize);
                if row.is_empty() {
                    continue;
                }
                k += 1;
                let sum: f32 = row.iter().map(|i| i.weight).sum::<f32>().max(1e-20);
                for i in row {
                    match acc.iter_mut().find(|a| a.bone == i.bone) {
                        Some(a) => a.weight += i.weight / sum,
                        None => acc.push(Influence {
                            bone: i.bone,
                            weight: i.weight / sum,
                        }),
                    }
                }
            }
            if k > 0 {
                filled.push((v, acc.clone()));
            } else {
                rest.push(v);
            }
        }
        if filled.is_empty() {
            // Every shell has attached vertices (heat_solve attaches a shell
            // that sees no bone without the visibility test, which needs
            // finite distances: `auto_weights_with` rejects coordinates
            // beyond MAX_COORDINATE), so every empty row has a filled one
            // in its component. Should one not, it takes its nearest bone.
            debug_assert!(rest.is_empty(), "{} rows left empty", rest.len());
            for &v in &rest {
                let (j, _) = nearest_bone_row(pos[v as usize], rig);
                let row = [Influence {
                    bone: j[0],
                    weight: 1.0,
                }];
                set_row(w, v as usize, &row);
            }
            break;
        }
        for (v, r) in filled {
            set_row(w, v as usize, &r);
        }
        empty = rest;
    }
    hidden
        .into_iter()
        .map(|h| h.into_iter().map(|b| rig.bones[b as usize].joint).collect())
        .collect()
}

/// See [`LOCAL_SMALL`].
fn locality_cut(w: &mut SkinWeights, pos: &[Point3], rig: &Rig) {
    let mut seg_of = vec![u32::MAX; rig.pos.len()];
    for (i, b) in rig.bones.iter().enumerate() {
        seg_of[b.joint as usize] = i as u32;
    }
    let rows: Vec<Option<Vec<Influence>>> = par_map(w.len(), |v| {
        let row = w.get(v);
        if !row.iter().any(|i| i.weight < LOCAL_SMALL) {
            return None;
        }
        let p = pos[v];
        let dmin = rig
            .bones
            .iter()
            .map(|b| b.closest(p).1)
            .fold(f32::INFINITY, f32::min)
            .sqrt();
        let far2 = (LOCAL_FAR * dmin) * (LOCAL_FAR * dmin);
        let keep: Vec<Influence> = row
            .iter()
            .filter(|i| {
                i.weight >= LOCAL_SMALL
                    || seg_of[i.bone as usize] == u32::MAX
                    || rig.bones[seg_of[i.bone as usize] as usize].closest(p).1 <= far2
            })
            .copied()
            .collect();
        (keep.len() < row.len() && !keep.is_empty()).then_some(keep)
    });
    for (v, r) in rows.into_iter().enumerate() {
        if let Some(r) = r {
            set_row(w, v, &r);
        }
    }
}

// ---------------------------------------------------------------- row helpers

/// Writes up to 8 influences (largest kept), merging duplicate joints.
pub(super) fn set_row(w: &mut SkinWeights, v: usize, infl: &[Influence]) {
    let mut buf: Vec<Influence> = Vec::with_capacity(infl.len());
    for i in infl {
        if !(i.weight > 0.0) || !i.weight.is_finite() {
            continue;
        }
        if let Some(e) = buf.iter_mut().find(|e| e.bone == i.bone) {
            e.weight += i.weight;
        } else {
            buf.push(*i);
        }
    }
    buf.sort_unstable_by(|a, b| b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone)));
    buf.truncate(MAX_INFLUENCES);
    let _ = w.set(v, &buf);
}

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Finger vertices with a cosine to the palm direction above this (all but
/// the back of the finger) are smoothed by
/// `finger_smoothing` (see [`finger_pass`]).
const FINGER_PALM_COS: f32 = -0.4;

/// The grip options of [`finger_pass`] (see [`AutoWeightsOptions`]).
#[derive(Clone, Copy)]
struct GripOpts {
    palm_shift: f32,
    root_smooth: u32,
    root_cos: f32,
    palm_widen: f32,
    axial_widen: f32,
    axial_widen_distal: f32,
    sparse_tip_lag: f32,
    sparse_base_shift: f32,
    sparse_root_smooth: u32,
    thumb_base: f32,
}

/// Rings per phalanx from which a finger chain counts as dense for the
/// grip options (`finger_palm_widen`, `finger_root_smoothing`).
const FINGER_DENSE_RINGS: f32 = 3.0;

// ---------------------------------------------------------------- twist pass

/// Upper-arm twist ramp of [`ShoulderStyle::Correctives`], as measured on reference character
/// weights (design §12.2).
/// Masked smoothing iterations after [`shoulder_hlab_pass`].
const HLAB_SHOULDER_SMOOTH: usize = 4;

const HLAB_ARM_TWIST_RAMP: (f32, f32) = (-0.05, 0.5);

/// [`ShoulderStyle::Correctives`] (design §12.2): the wider shoulder falloff, built
/// from the rig's shoulder joints. Per arm, with L the upper-arm length,
/// s the position along the upper arm from the shoulder joint in units of
/// L and the side around the arm axis (glTF +Y up, +Z front): the clavicle
/// keeps a fraction k(s) of its heat weight (0.1 far behind the joint, 0.5
/// over the clavicle, falling to 0.1 down the arm). The moved weight goes
/// to the upper arm in proportion to how far up/front the vertex is and
/// how near the joint, the rest to the neck far behind the joint and
/// otherwise to the upper spine. Then the armpit near the joint (s −0.25 …
/// 0.3, full over −0.1 … 0.15) shares the upper arm with the spine: a torso
/// share up to 0.5 underneath, 0.45 behind, about 0.05 in front, none on
/// top. Faded out from 0.4 to 0.55 L off the arm axis, so the chest, back
/// and neck keep the heat result. Returns which rows it changed.
fn shoulder_hlab_pass(w: &mut SkinWeights, pos: &[Point3], rig: &Rig) -> Vec<bool> {
    let mut touched = vec![false; w.len()];
    const KNOTS: [(f32, f32); 5] = [
        (-0.75, 0.1),
        (-0.55, 0.5),
        (-0.15, 0.5),
        (0.1, 0.2),
        (0.3, 0.1),
    ];
    let keep = |s: f32| -> f32 {
        if s <= KNOTS[0].0 {
            return KNOTS[0].1;
        }
        for k in 1..KNOTS.len() {
            let ((x0, y0), (x1, y1)) = (KNOTS[k - 1], KNOTS[k]);
            if s <= x1 {
                return y0 + (y1 - y0) * (s - x0) / (x1 - x0);
            }
        }
        KNOTS[KNOTS.len() - 1].1
    };
    let (up, front) = ([0.0f32, 1.0, 0.0], [0.0f32, 0.0, 1.0]);
    let mut buf: Vec<Influence> = Vec::with_capacity(8);
    for sh in &rig.shoulders {
        let (a, e) = (rig.pos[sh.arm as usize], rig.pos[sh.elbow as usize]);
        let l = length(sub(e, a));
        if l <= 0.0 {
            continue;
        }
        let d = scale(sub(e, a), 1.0 / l);
        for v in 0..w.len() {
            let row = w.get(v);
            let c: f32 = row
                .iter()
                .filter(|i| i.bone == sh.clavicle)
                .map(|i| i.weight)
                .sum();
            if c <= 0.0 {
                continue;
            }
            let rel = sub(pos[v], a);
            let s = dot(rel, d) / l;
            let rv = sub(rel, scale(d, s * l));
            let radial = length(rv) / l;
            let g = 1.0 - smoothstep((radial - 0.4) / 0.15);
            if g <= 0.0 {
                continue;
            }
            let k = 1.0 - g * (1.0 - keep(s));
            let moved = c * (1.0 - k);
            let (uc, fc) = if radial > 1e-6 {
                let n = scale(rv, 1.0 / (radial * l));
                (dot(n, up), dot(n, front))
            } else {
                (0.0, 0.0)
            };
            let side_u = (0.45 + 0.55 * uc + 0.15 * fc).clamp(0.0, 1.0);
            let fu = side_u * smoothstep((s + 0.7) / 0.7);
            let fneck = if sh.neck.is_some() {
                smoothstep((-s - 0.45) / 0.3)
            } else {
                0.0
            };
            let rest = moved * (1.0 - fu);
            buf.clear();
            buf.extend(row.iter().map(|i| {
                let mut i = *i;
                if i.bone == sh.clavicle {
                    i.weight *= k;
                }
                i
            }));
            buf.push(Influence {
                bone: sh.arm,
                weight: moved * fu,
            });
            if let Some(n) = sh.neck {
                buf.push(Influence {
                    bone: n,
                    weight: rest * fneck,
                });
            }
            buf.push(Influence {
                bone: sh.spine,
                weight: rest * (1.0 - fneck),
            });
            let b = buf.clone();
            set_row(w, v, &b);
            touched[v] = true;
        }
        // The armpit near the joint shares the
        // upper arm with the spine (hlab: torso 0.2–0.5 on the underside
        // and behind near the joint, little in front, none on top), taken
        // from the upper arm and its twist joints in proportion. A larger
        // front share makes a fin at the front of the armpit with hlab's
        // correctives.
        let arm_group = |j: u16| {
            j == sh.arm
                || rig
                    .twists
                    .iter()
                    .any(|g| g.owner == sh.arm && g.twists.contains(&j))
        };
        for v in 0..w.len() {
            let row = w.get(v);
            let wa: f32 = row
                .iter()
                .filter(|i| arm_group(i.bone))
                .map(|i| i.weight)
                .sum();
            if wa <= 0.0 {
                continue;
            }
            let rel = sub(pos[v], a);
            let s = dot(rel, d) / l;
            let rv = sub(rel, scale(d, s * l));
            let radial = length(rv) / l;
            let g = (1.0 - smoothstep((radial - 0.4) / 0.15))
                * smoothstep((s + 0.25) / 0.15)
                * (1.0 - smoothstep((s - 0.15) / 0.15));
            if g <= 0.0 || radial <= 1e-6 {
                continue;
            }
            let n = scale(rv, 1.0 / (radial * l));
            let side_t = (0.25 - 0.25 * dot(n, up) - 0.2 * dot(n, front)).clamp(0.0, 0.5);
            let target = g * side_t;
            let other: f32 = row
                .iter()
                .filter(|i| !arm_group(i.bone) && i.bone != sh.clavicle)
                .map(|i| i.weight)
                .sum();
            if other >= target {
                continue;
            }
            let moved = (target - other).min(wa);
            let f = 1.0 - moved / wa;
            buf.clear();
            buf.extend(row.iter().map(|i| {
                let mut i = *i;
                if arm_group(i.bone) {
                    i.weight *= f;
                }
                i
            }));
            buf.push(Influence {
                bone: sh.spine,
                weight: moved,
            });
            let b = buf.clone();
            set_row(w, v, &b);
            touched[v] = true;
        }
    }
    touched
}

/// Rows smoothed by `shoulder_smoothing`: per shoulder, with L the upper-arm
/// length and s the position along the upper arm from the shoulder joint in
/// units of L, s in [−0.6, 0.45] and within 0.6 L of the arm axis.
fn shoulder_region(pos: &[Point3], rig: &Rig, f: f32) -> Vec<bool> {
    let mut m = vec![false; pos.len()];
    for sh in &rig.shoulders {
        let (a, e) = (rig.pos[sh.arm as usize], rig.pos[sh.elbow as usize]);
        let l = length(sub(e, a));
        if l <= 0.0 {
            continue;
        }
        let d = scale(sub(e, a), 1.0 / l);
        for (v, &p) in pos.iter().enumerate() {
            let rel = sub(p, a);
            let s = dot(rel, d) / l;
            if !(-0.6 * f..=0.45 * f).contains(&s) {
                continue;
            }
            if length(sub(rel, scale(d, s * l))) < 0.6 * l * (0.5 + 0.5 * f) {
                m[v] = true;
            }
        }
    }
    m
}

/// Splits each twist group owner's weight along the limb (design §4.3):
/// with ramp `r(t)` from 0 at `t0` to 1 at `t1`, and `m` twist joints in
/// series, the owner's weight goes to the chain `owner, T1, …, Tm` by linear
/// interpolation at position `r(t)·m`. For one twist joint that is exactly
/// `w_T = w·r(t)`, `w_owner = w·(1 − r(t))`.
fn twist_pass(
    w: &mut SkinWeights,
    pos: &[Point3],
    rig: &Rig,
    ramp: (f32, f32),
    arm_ramp: Option<(f32, f32)>,
) {
    if rig.twists.is_empty() {
        return;
    }
    let is_arm = |j: u16| rig.shoulders.iter().any(|s| s.arm == j);
    let (t0, t1) = if ramp.1 > ramp.0 && ramp.0.is_finite() && ramp.1.is_finite() {
        ramp
    } else {
        (0.15, 0.85)
    };
    let mut buf: Vec<Influence> = Vec::with_capacity(16);
    for v in 0..w.len() {
        let row = w.get(v);
        if !rig
            .twists
            .iter()
            .any(|g| row.iter().any(|i| i.bone == g.owner))
        {
            continue;
        }
        buf.clear();
        for i in row {
            let Some(g) = rig.twists.iter().find(|g| g.owner == i.bone) else {
                buf.push(*i);
                continue;
            };
            let (t, _) = super::skeleton_roles::seg_closest(g.a, g.b, pos[v]);
            let (t0, t1) = match arm_ramp {
                Some(r) if is_arm(g.owner) => r,
                _ => (t0, t1),
            };
            let r = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
            let m = g.twists.len();
            let s = r * m as f32;
            let k = (s.floor() as usize).min(m);
            let f = s - k as f32;
            let chain = |idx: usize| if idx == 0 { g.owner } else { g.twists[idx - 1] };
            buf.push(Influence {
                bone: chain(k),
                weight: i.weight * (1.0 - f),
            });
            if k < m && f > 0.0 {
                buf.push(Influence {
                    bone: chain(k + 1),
                    weight: i.weight * f,
                });
            }
        }
        let b = buf.clone();
        set_row(w, v, &b);
    }
}

// ---------------------------------------------------------------- finger pass

/// Weights of chain joints along arc length `s` with knuckles at `knots`
/// (start of segments 1..m) and half-widths `h`: smoothstep blends centred
/// on each knuckle, moved by `shift[k]` towards the tip when given.
/// Returns one weight per chain joint (sums to 1).
fn chain_profile(s: f32, knots: &[f32], h: &[f32], shift: Option<&[f32]>, out: &mut Vec<f32>) {
    let m = knots.len() + 1;
    out.clear();
    out.resize(m, 0.0);
    let step = |k: usize| -> f32 {
        let hk = h[k].max(1e-12);
        let c = knots[k] + shift.map_or(0.0, |d| d[k]);
        smoothstep((s - c + hk) / (2.0 * hk))
    };
    // Monotone steps (a vertex is never further past knuckle k than past
    // k − 1), so the weights telescope to exactly 1 even where shifted
    // blends overlap.
    let mut prev = 1.0;
    for k in 0..m - 1 {
        let sk = step(k).min(prev);
        out[k] = prev - sk;
        prev = sk;
    }
    out[m - 1] = prev;
}

/// Arc-length position of `p` on `chain`, and its squared distance. Near an
/// interior joint the position is the joint's arc length plus the signed
/// distance to the joint's bisector plane, so it is continuous across a bent
/// knuckle (plain closest-point projection maps the whole outside wedge of a
/// bend onto the corner).
fn chain_arc(chain: &Chain, p: Point3) -> (f32, f32) {
    let (i, t, d2) = chain.project(p);
    let m = chain.joints.len();
    // Behind the first joint the position is signed (negative), so a base
    // blend centred on the first joint sees the palm as behind it.
    if i == 0 && t <= 0.0 {
        let l0 = chain.seg_len(0);
        if l0 > 0.0 {
            let d = scale(sub(chain.points[1], chain.points[0]), 1.0 / l0);
            return (dot(sub(p, chain.points[0]), d).min(0.0), d2);
        }
    }
    let start: f32 = (0..i).map(|k| chain.seg_len(k)).sum();
    let plain = start + t * chain.seg_len(i);
    // Knuckle nearest in arc terms: the start of segment i, or of i + 1.
    let (k, sk) = if t < 0.5 {
        (i, start)
    } else {
        (i + 1, start + chain.seg_len(i))
    };
    if k == 0 || k >= m {
        return (plain, d2);
    }
    let pts = &chain.points;
    let d0 = sub(pts[k], pts[k - 1]);
    let d1 = sub(pts[k + 1], pts[k]);
    let (l0, l1) = (length(d0), length(d1));
    if l0 <= 0.0 || l1 <= 0.0 {
        return (plain, d2);
    }
    let n = add(scale(d0, 1.0 / l0), scale(d1, 1.0 / l1));
    let ln = length(n);
    if ln <= 1e-6 {
        return (plain, d2);
    }
    let s = sk + dot(sub(p, pts[k]), scale(n, 1.0 / ln));
    (s.clamp(sk - 0.5 * l0, sk + 0.5 * l1), d2)
}

/// Finger chains (design §4.2, revised in W6 §12). A vertex is re-split when
/// its significant bones (> 0.05) include one finger chain and otherwise
/// only that chain's base (the hand) or bones outside every finger: the
/// sum of its chain and base weights is redistributed over `[base, F1 …
/// Fm]` by a smoothstep profile along the chain's arc length, and its other
/// bones keep their heat weights.
///
/// The profile is broad, as in heat diffusion itself [BP07] and in
/// hand-painted rigs: each knuckle blend has half-width `β·min(Lk, Lk+1)`
/// (capped at half the shorter phalanx, so with the default `β = 0.5` the
/// weight of a phalanx is a hat that peaks at its middle), and the base
/// blend sits on the first joint (fingers: the knuckle, half-width `β·L1`)
/// or, for the thumb, whose first bone is the metacarpal inside the palm,
/// on the middle of that bone (half-width `L1/2`): the thenar skin follows
/// the hand and the thumb in proportion. Narrow blends (W5's `β = 0.15`,
/// nearly rigid phalanges) kept the knuckle radius but crumpled and
/// interpenetrated the fold and tore the thumb base under LBS (the W5
/// council, design §12).
///
/// Where the rig shows the palm side ([`Rig::finger_palm`]), the knuckle
/// blend is centred `dorsal` finger radii towards the tip on the back of
/// the finger (see [`AutoWeightsOptions::finger_dorsal_shift`]). Then
/// `smooth_iters` Jacobi steps of cotan smoothing over the finger vertices
/// (and their neighbours), and weight from other fingers' joints is removed
/// from every vertex dominated by a finger joint.
#[allow(clippy::too_many_arguments)]
fn finger_pass(
    w: &mut SkinWeights,
    body: &SubMesh,
    rig: &Rig,
    beta: f32,
    dorsal: f32,
    stiffness: &super::sparse::SymCsc,
    smooth_iters: u32,
    tip_lag: f32,
    g: &GripOpts,
) {
    if rig.fingers.is_empty() {
        return;
    }
    let GripOpts {
        palm_shift,
        root_smooth,
        root_cos,
        palm_widen,
        axial_widen,
        axial_widen_distal,
        sparse_tip_lag,
        sparse_base_shift,
        sparse_root_smooth,
        thumb_base,
    } = *g;
    let n = w.len();
    let nj = rig.pos.len();
    let beta = beta.clamp(0.0, 0.5);
    // Chain of each finger joint, and whether a joint is some chain's base.
    let mut chain_of = vec![u32::MAX; nj];
    for (c, ch) in rig.fingers.iter().enumerate() {
        for &j in &ch.joints {
            chain_of[j as usize] = c as u32;
        }
    }
    let thumb: Vec<bool> = (0..rig.fingers.len())
        .map(|c| rig.finger_thumb.get(c).copied().unwrap_or(false))
        .collect();
    // Eligible vertices and their chain / arc position.
    let mut vchain = vec![u32::MAX; n];
    let mut varc = vec![0f32; n];
    let mut vrad = vec![0f32; n];
    let mut multi: Vec<u32> = Vec::new();
    for v in 0..n {
        let row = w.get(v);
        let mut chain = u32::MAX;
        let mut ok = true;
        for i in row.iter().filter(|i| i.weight > 0.05) {
            let c = chain_of[i.bone as usize];
            if c != u32::MAX {
                if chain != u32::MAX && chain != c {
                    ok = false;
                    break;
                }
                chain = c;
            }
        }
        if !ok {
            // Two chains: clearly on one finger (its axis nearer than 0.6×
            // any other's) makes it that finger's vertex; diffusion fills
            // unattached fingertips from whatever is attached nearby, which
            // can be the neighbouring finger.
            let p = body.positions[v];
            let mut d: Vec<(f32, u32)> = row
                .iter()
                .filter(|i| i.weight > 0.05 && chain_of[i.bone as usize] != u32::MAX)
                .map(|i| chain_of[i.bone as usize])
                .collect::<std::collections::BTreeSet<u32>>()
                .into_iter()
                .map(|c| (rig.fingers[c as usize].project(p).2, c))
                .collect();
            d.sort_by(|a, b| a.0.total_cmp(&b.0));
            let base0 = rig.fingers[d[0].1 as usize].base;
            if d.len() >= 2
                && d[0].0 < 0.36 * d[1].0
                && d.iter().all(|x| rig.fingers[x.1 as usize].base == base0)
            {
                chain = d[0].1;
            } else {
                multi.push(v as u32);
                continue;
            }
        }
        if chain == u32::MAX {
            continue;
        }
        // Other fingers' joints (below 0.05) are dropped by the leakage
        // step; any other significant bone that is some other chain's base
        // (a second hand) disqualifies the vertex.
        let base = rig.fingers[chain as usize].base;
        let foreign_base = row
            .iter()
            .filter(|i| i.weight > 0.05)
            .any(|i| Some(i.bone) != base && rig.fingers.iter().any(|ch| ch.base == Some(i.bone)));
        if foreign_base {
            continue;
        }
        vchain[v] = chain;
        let (s, d2) = chain_arc(&rig.fingers[chain as usize], body.positions[v]);
        varc[v] = s;
        vrad[v] = d2.sqrt();
    }
    // Knots per chain: the base blend first, then the knuckles (start of
    // segments 1..m), with half-widths.
    let mut knots: Vec<Vec<f32>> = Vec::with_capacity(rig.fingers.len());
    let mut halfw: Vec<Vec<f32>> = Vec::with_capacity(rig.fingers.len());
    for (c, ch) in rig.fingers.iter().enumerate() {
        let m = ch.joints.len();
        let lens: Vec<f32> = (0..m).map(|i| ch.seg_len(i)).collect();
        let (b0, h0) = if thumb[c] {
            (0.5 * lens[0], 0.5 * lens[0])
        } else {
            (0.0, (beta * lens[0]).min(0.5 * lens[0]))
        };
        let mut kn = vec![b0];
        let mut h = vec![h0.max(1e-6)];
        let mut acc = 0.0;
        for k in 0..m.saturating_sub(1) {
            acc += lens[k];
            kn.push(acc);
            h.push((beta * lens[k].min(lens[k + 1])).max(1e-6));
        }
        knots.push(kn);
        halfw.push(h);
    }
    // Sparse rings: a knuckle blend at least 0.6 ring spacings wide (the
    // median axial edge length near the knuckle), so a ring-per-phalanx
    // finger still blends. Capped at half the shorter phalanx.
    let mut spacing: Vec<Vec<Vec<f32>>> = knots.iter().map(|k| vec![Vec::new(); k.len()]).collect();
    for t in &body.tris {
        for e in 0..3 {
            let (u, v) = (t[e] as usize, t[(e + 1) % 3] as usize);
            if u > v || vchain[u] == u32::MAX || vchain[u] != vchain[v] {
                continue;
            }
            let c = vchain[u] as usize;
            let ds = (varc[u] - varc[v]).abs();
            let el = length(sub(body.positions[u], body.positions[v]));
            if ds < 0.5 * el {
                continue;
            }
            let ch = &rig.fingers[c];
            for k in 1..knots[c].len() {
                let lim = 0.5 * ch.seg_len(k - 1).min(ch.seg_len(k));
                let mid = 0.5 * (varc[u] + varc[v]);
                if (mid - knots[c][k]).abs() < lim {
                    spacing[c][k].push(ds);
                }
            }
        }
    }
    // Rings per phalanx per chain (the shorter phalanx at each knuckle over
    // the ring spacing there, median over the knuckles): the grip options
    // (`palm_widen`, `root_smooth`) act only on dense chains, at least
    // FINGER_DENSE_RINGS rings per phalanx (game/full hands; phone hands
    // have 1–2 and gain nothing from a wider blend).
    let mut dense = vec![false; rig.fingers.len()];
    for (c, ch) in rig.fingers.iter().enumerate() {
        let mut rings = Vec::new();
        for k in 1..knots[c].len() {
            let sp = &mut spacing[c][k];
            let ring = if sp.is_empty() {
                0.0
            } else {
                sp.sort_by(f32::total_cmp);
                sp[sp.len() / 2]
            };
            let cap = 0.5 * ch.seg_len(k - 1).min(ch.seg_len(k));
            halfw[c][k] = halfw[c][k].max(0.6 * ring).min(cap).max(1e-6);
            if ring > 0.0 {
                rings.push(2.0 * cap / ring);
            }
        }
        if !rings.is_empty() {
            rings.sort_by(f32::total_cmp);
            dense[c] = rings[rings.len() / 2] >= FINGER_DENSE_RINGS;
        }
    }
    // Axial widen (dense chains): every knuckle blend past the base is
    // (1 + axial_widen) as wide, the same all round the finger, at most the
    // shorter phalanx. Sparse base shift (sparse chains, not the thumb): the
    // base blend moves `sparse_base_shift` × the first phalanx towards the
    // tip, so the palm ring behind the knuckle stays with the hand.
    for (c, ch) in rig.fingers.iter().enumerate() {
        let distal = if axial_widen_distal >= 0.0 { axial_widen_distal } else { axial_widen };
        if dense[c] && (axial_widen > 0.0 || distal > 0.0) {
            for k in 1..knots[c].len() {
                let wk = if k == 1 { axial_widen } else { distal };
                if wk <= 0.0 {
                    continue;
                }
                let lim = ch.seg_len(k - 1).min(ch.seg_len(k));
                halfw[c][k] = (halfw[c][k] * (1.0 + wk)).min(lim).max(1e-6);
            }
        }
        if !dense[c] && !thumb[c] && sparse_base_shift > 0.0 {
            knots[c][0] += sparse_base_shift.min(0.5) * ch.seg_len(0);
        }
        // Thumb base (dense chains): the hand → metacarpal blend is centred
        // `thumb_base` × the metacarpal from the root joint (default 0.5).
        if dense[c] && thumb[c] && thumb_base < 0.5 {
            knots[c][0] = thumb_base.max(0.0) * ch.seg_len(0);
        }
    }
    // Dorsal shift per knuckle: `dorsal` × the finger radius there (median
    // distance of the chain's vertices near the knuckle to its polyline),
    // limited so the shifted blend centre stays in the first half of the
    // distal phalanx. The base blend is never shifted.
    // Palm shift (`palm_shift` > 0): on the palm side the knuckle blend is
    // centred `palm_shift` finger radii towards the base instead, limited
    // to the second half of the proximal segment.
    let mut shift: Vec<Option<Vec<f32>>> = vec![None; rig.fingers.len()];
    let mut pshift: Vec<Option<Vec<f32>>> = vec![None; rig.fingers.len()];
    let dorsal_on = dorsal > 0.0 && dorsal.is_finite();
    let palm_on = palm_shift > 0.0 && palm_shift.is_finite();
    if dorsal_on || palm_on {
        let mut near: Vec<Vec<Vec<f32>>> =
            knots.iter().map(|k| vec![Vec::new(); k.len()]).collect();
        for v in 0..n {
            let c = vchain[v];
            if c == u32::MAX || rig.finger_palm[c as usize].is_none() {
                continue;
            }
            let ch = &rig.fingers[c as usize];
            for k in 1..knots[c as usize].len() {
                if (varc[v] - knots[c as usize][k]).abs()
                    < 0.5 * ch.seg_len(k - 1).min(ch.seg_len(k))
                {
                    near[c as usize][k].push(vrad[v]);
                }
            }
        }
        for (c, ch) in rig.fingers.iter().enumerate() {
            if rig.finger_palm[c].is_none() {
                continue;
            }
            let r: Vec<f32> = (0..knots[c].len())
                .map(|k| {
                    if k == 0 {
                        return 0.0;
                    }
                    let r = &mut near[c][k];
                    if r.is_empty() {
                        return 0.0;
                    }
                    r.sort_by(f32::total_cmp);
                    r[r.len() / 2]
                })
                .collect();
            if dorsal_on {
                shift[c] = Some(
                    (0..r.len())
                        .map(|k| {
                            if k == 0 {
                                0.0
                            } else {
                                (dorsal * r[k]).min(0.5 * ch.seg_len(k)).max(0.0)
                            }
                        })
                        .collect(),
                );
            }
            if palm_on && !thumb[c] {
                pshift[c] = Some(
                    (0..r.len())
                        .map(|k| {
                            if k == 0 {
                                0.0
                            } else {
                                (palm_shift * r[k]).min(0.5 * ch.seg_len(k - 1)).max(0.0)
                            }
                        })
                        .collect(),
                );
            }
        }
    }
    // Finger radius per chain: 1.2 × the median axis distance of the
    // chain's vertices over the middle of the second phalanx (finger skin
    // only; all the chain's vertices if fewer than 4).
    // Skin farther than `RADIAL_IN` radii from the axis is not finger skin
    // (the palm under a resting, slightly curled finger sees the proximal
    // phalanx as its nearest bone); its finger share fades to the base by
    // `RADIAL_IN + RADIAL_W` radii.
    const RADIAL_IN: f32 = 2.0;
    const RADIAL_W: f32 = 0.8;
    let mut radii: Vec<Vec<f32>> = vec![Vec::new(); rig.fingers.len()];
    let mut radii_all: Vec<Vec<f32>> = vec![Vec::new(); rig.fingers.len()];
    for v in 0..n {
        let c = vchain[v];
        if c == u32::MAX {
            continue;
        }
        let ch = &rig.fingers[c as usize];
        radii_all[c as usize].push(vrad[v]);
        if ch.joints.len() >= 2 {
            let (l0, l1) = (ch.seg_len(0), ch.seg_len(1));
            if varc[v] > l0 + 0.2 * l1 && varc[v] < l0 + 0.8 * l1 {
                radii[c as usize].push(vrad[v]);
            }
        }
    }
    let radius: Vec<f32> = radii
        .iter_mut()
        .zip(radii_all.iter_mut())
        .map(|(r, a)| {
            let r = if r.len() >= 4 { r } else { a };
            if r.is_empty() {
                return f32::INFINITY;
            }
            r.sort_by(f32::total_cmp);
            // The proximal phalanx is thicker than the middle one.
            1.2 * r[r.len() / 2]
        })
        .collect();
    // 1 on finger skin; towards 0 beyond `RADIAL_IN` radii, only over the
    // palm and the first phalanx (gated off by its end).
    // Cosine of the vertex's offset from chain `c`'s axis to the palm
    // direction (1 = palm side), when the rig shows it.
    let palm_cos_of = |c: usize, p: Point3| -> Option<f32> {
        let palm = rig.finger_palm[c]?;
        let ch = &rig.fingers[c];
        let (i, t, _) = ch.project(p);
        let (a, b) = (ch.points[i], ch.points[i + 1]);
        let axis = add(a, scale(sub(b, a), t));
        let d = sub(b, a);
        let ld = length(d);
        let off = sub(p, axis);
        let lo = length(off);
        if ld <= 0.0 || lo <= 0.0 {
            return Some(0.0);
        }
        let d = scale(d, 1.0 / ld);
        let pl = sub(palm, scale(d, dot(palm, d)));
        let lp = length(pl);
        if lp <= 1e-6 {
            return Some(0.0);
        }
        Some((dot(off, pl) / (lo * lp)).clamp(-1.0, 1.0))
    };
    // Applies on the palm side only (the back of the knuckle is finger
    // skin however far it bulges); everywhere for the thumb.
    let radial_keep = |c: usize, s: f32, d: f32, p: Point3| -> f32 {
        let r = radius[c];
        if !r.is_finite() || r <= 0.0 {
            return 1.0;
        }
        let l0 = rig.fingers[c].seg_len(0);
        let gate = 1.0 - smoothstep((s - 0.5 * l0) / (0.5 * l0).max(1e-6));
        let side = palm_cos_of(c, p).map_or(1.0, |cs| smoothstep((cs + 0.7) / 0.5));
        1.0 - gate * side * smoothstep((d / r - RADIAL_IN) / RADIAL_W)
    };
    // Vertices on two chains (palm between the thumb and the index, the
    // webs): no re-split, but each chain's weight fades to its base by the
    // same radial rule.
    for &v in &multi {
        let v = v as usize;
        let p = body.positions[v];
        let row = w.get(v).to_vec();
        let mut out: Vec<Influence> = Vec::with_capacity(row.len() + 2);
        for i in &row {
            let c = chain_of[i.bone as usize];
            if c == u32::MAX {
                out.push(*i);
                continue;
            }
            let ch = &rig.fingers[c as usize];
            let (sa, d2) = chain_arc(ch, p);
            let k = radial_keep(c as usize, sa, d2.sqrt(), p);
            out.push(Influence {
                bone: i.bone,
                weight: i.weight * k,
            });
            if k < 1.0 {
                out.push(Influence {
                    bone: ch.base.unwrap_or(ch.joints[0]),
                    weight: i.weight * (1.0 - k),
                });
            }
        }
        set_row(w, v, &out);
    }
    // Rebuild the chain + base share.
    // Cosine of each finger vertex's offset from its chain axis to the palm
    // direction (1 palm side, −1 back of the finger, 0 unknown).
    let mut palm_cos = vec![0f32; n];
    let mut prof = Vec::new();
    let mut shift_buf: Vec<f32> = Vec::new();
    let mut widen_buf: Vec<f32> = Vec::new();
    let mut buf: Vec<Influence> = Vec::with_capacity(12);
    for v in 0..n {
        let c = vchain[v];
        if c == u32::MAX {
            continue;
        }
        let ci = c as usize;
        let ch = &rig.fingers[ci];
        let row = w.get(v);
        // Every finger of this hand (other chains' weight on a vertex that is
        // clearly on this finger) and the base.
        let same_hand = |b: u16| {
            let cb = chain_of[b as usize];
            cb != u32::MAX && rig.fingers[cb as usize].base == ch.base
        };
        let in_share = |i: &&Influence| same_hand(i.bone) || Some(i.bone) == ch.base;
        let share: f32 = row.iter().filter(in_share).map(|i| i.weight).sum();
        // Back of the finger (cosine to the palm direction below 0) takes
        // the dorsal shift in proportion.
        let side = rig.finger_palm[ci].map_or(0.0, |palm| {
            let p = body.positions[v];
            let (i, t, _) = ch.project(p);
            let (a, b) = (ch.points[i], ch.points[i + 1]);
            let axis = add(a, scale(sub(b, a), t));
            let d = sub(b, a);
            let ld = length(d);
            let off = sub(p, axis);
            let lo = length(off);
            if ld <= 0.0 || lo <= 0.0 {
                return 0.0;
            }
            let d = scale(d, 1.0 / ld);
            let pl = sub(palm, scale(d, dot(palm, d)));
            let lp = length(pl);
            if lp <= 1e-6 {
                return 0.0;
            }
            dot(off, pl) / (lo * lp)
        });
        palm_cos[v] = side;
        let back = (-side).clamp(0.0, 1.0);
        let front = side.clamp(0.0, 1.0);
        shift_buf.clear();
        if shift[ci].is_some() || pshift[ci].is_some() {
            let nk = knots[ci].len();
            shift_buf.resize(nk, 0.0);
            if let Some(d) = &shift[ci] {
                for (o, x) in shift_buf.iter_mut().zip(d) {
                    *o += x * back;
                }
            }
            if let Some(d) = &pshift[ci] {
                for (o, x) in shift_buf.iter_mut().zip(d) {
                    *o -= x * front;
                }
            }
        }
        let sh = (!shift_buf.is_empty()).then_some(&shift_buf[..]);
        // Palm widen: the knuckle blends past the base are up to
        // (1 + palm_widen) as wide on the palm side (at most the shorter
        // phalanx), spreading the inner fold of a closed grip over more rows.
        let hw: &[f32] = if palm_widen > 0.0 && front > 0.0 && !thumb[ci] && dense[ci] {
            widen_buf.clear();
            widen_buf.extend(halfw[ci].iter().enumerate().map(|(k, &h)| {
                if k == 0 {
                    h
                } else {
                    (h * (1.0 + palm_widen * front)).min(ch.seg_len(k - 1).min(ch.seg_len(k)))
                }
            }));
            &widen_buf
        } else {
            &halfw[ci]
        };
        chain_profile(varc[v], &knots[ci], hw, sh, &mut prof);
        // Tip lag: the distal phalanx keeps a share of the middle one, so a
        // curled fingertip trails its joint a little instead of driving
        // straight into the palm (design §12).
        let m = prof.len();
        let tip_lag = if !dense[ci] && sparse_tip_lag >= 0.0 {
            sparse_tip_lag
        } else {
            tip_lag
        }
        .clamp(0.0, 0.5);
        if tip_lag > 0.0 && ch.joints.len() >= 2 {
            let moved = prof[m - 1] * tip_lag;
            prof[m - 1] -= moved;
            prof[m - 2] += moved;
        }
        let keep = radial_keep(ci, varc[v], vrad[v], body.positions[v]);
        if keep < 1.0 {
            let moved: f32 = prof[1..].iter().map(|x| x * (1.0 - keep)).sum();
            for x in prof[1..].iter_mut() {
                *x *= keep;
            }
            prof[0] += moved;
        }
        buf.clear();
        buf.extend(
            row.iter()
                .filter(|i| !same_hand(i.bone) && Some(i.bone) != ch.base)
                .copied(),
        );
        if let Some(b) = ch.base {
            buf.push(Influence {
                bone: b,
                weight: share * prof[0],
            });
        } else {
            // No base joint: its part goes to the first finger joint.
            buf.push(Influence {
                bone: ch.joints[0],
                weight: share * prof[0],
            });
        }
        for (k, &j) in ch.joints.iter().enumerate() {
            buf.push(Influence {
                bone: j,
                weight: share * prof[k + 1],
            });
        }
        let b = buf.clone();
        set_row(w, v, &b);
    }
    // Smoothing over the fingers and their one-ring (design §13). It evens
    // out the knuckle folds that crumple in a grip (W6: `finger_smoothing`
    // 2 → 4), but on the back of the finger it also blurs the dorsal
    // knuckle ring towards 50/50, which collapses in a fist on sparse hands
    // (phone and game, 1–2 rings per phalanx: fist min 0.49–0.67 at 4
    // steps). So only finger vertices off the back of the finger (cosine to
    // the palm direction above FINGER_PALM_COS) and the hand vertices around
    // the finger bases move; the back holds, as boundary values.
    if smooth_iters > 0 && stiffness.n() == n {
        let mut mask = vec![false; n];
        for v in 0..n {
            mask[v] = vchain[v] != u32::MAX && palm_cos[v] > FINGER_PALM_COS;
        }
        for t in &body.tris {
            if t.iter().any(|&v| vchain[v as usize] != u32::MAX) {
                for &v in t {
                    if vchain[v as usize] == u32::MAX {
                        mask[v as usize] = true;
                    }
                }
            }
        }
        smooth(w, stiffness, smooth_iters as usize, 0.5, Some(&mask));
    }
    // Finger roots (`finger_root_smoothing`): more smoothing on the palm
    // side (cosine to the palm above `root_cos`) of each finger's base knuckle, over the first 0.6 of the
    // proximal phalanx and the palm skin up to 0.6 of it behind the
    // knuckle (within `RADIAL_IN` finger radii of the axis, webs included).
    // A closed grip folds the skin there into rows of creases.
    let mut root_smoothed = false;
    for (iters, want_dense) in [(root_smooth, true), (sparse_root_smooth, false)] {
        if iters == 0 || stiffness.n() != n || !dense.contains(&want_dense) {
            continue;
        }
        let mut mask = vec![false; n];
        for v in 0..n {
            let c = vchain[v];
            if c != u32::MAX {
                let ci = c as usize;
                mask[v] = !thumb[ci]
                    && dense[ci] == want_dense
                    && varc[v] < 0.6 * rig.fingers[ci].seg_len(0)
                    && palm_cos[v] > root_cos;
                continue;
            }
            let p = body.positions[v];
            let row = w.get(v);
            for (ci, ch) in rig.fingers.iter().enumerate() {
                if thumb[ci] || dense[ci] != want_dense || ch.base.is_none() || !radius[ci].is_finite() {
                    continue;
                }
                let on = row.iter().any(|i| {
                    i.weight > 0.05
                        && (Some(i.bone) == ch.base || chain_of[i.bone as usize] == ci as u32)
                });
                if !on {
                    continue;
                }
                let l0 = ch.seg_len(0);
                let (sa, d2) = chain_arc(ch, p);
                if sa > -0.6 * l0
                    && sa < 0.6 * l0
                    && d2.sqrt() < RADIAL_IN * radius[ci]
                    && palm_cos_of(ci, p).is_some_and(|x| x > root_cos)
                {
                    mask[v] = true;
                    break;
                }
            }
        }
        if mask.iter().any(|&m| m) {
            smooth(w, stiffness, iters as usize, 0.5, Some(&mask));
            root_smoothed = true;
        }
    }
    // Leakage: on vertices dominated by a finger joint, drop other fingers.
    // After root smoothing also on every vertex of a finger chain (the
    // smoothing reaches across the webs into the next finger).
    for v in 0..n {
        let row = w.get(v);
        let Some(top) = row.iter().max_by(|a, b| a.weight.total_cmp(&b.weight)) else {
            continue;
        };
        let mut c = chain_of[top.bone as usize];
        if root_smoothed && vchain[v] != u32::MAX {
            c = vchain[v];
        }
        if c == u32::MAX {
            continue;
        }
        if row
            .iter()
            .any(|i| chain_of[i.bone as usize] != u32::MAX && chain_of[i.bone as usize] != c)
        {
            let kept: Vec<Influence> = row
                .iter()
                .filter(|i| chain_of[i.bone as usize] == u32::MAX || chain_of[i.bone as usize] == c)
                .copied()
                .collect();
            set_row(w, v, &kept);
        }
    }
}

// ---------------------------------------------------------------- other shells

/// Chain weights with a blend into `base` over the first `base_frac` of the
/// first segment (hair, tongue).
fn chain_weights(ch: &Chain, p: Point3, blend: f32, base_frac: f32, out: &mut Vec<Influence>) {
    let m = ch.joints.len();
    let lens: Vec<f32> = (0..m).map(|i| ch.seg_len(i)).collect();
    let mut kn = Vec::new();
    let mut acc = 0.0;
    for len in lens.iter().take(m.saturating_sub(1)) {
        acc += len;
        kn.push(acc);
    }
    let h: Vec<f32> = (0..kn.len())
        .map(|k| (blend * lens[k].min(lens[k + 1])).max(1e-6))
        .collect();
    let (s, _) = chain_arc(ch, p);
    let mut prof = Vec::new();
    chain_profile(s, &kn, &h, None, &mut prof);
    let base_w = match ch.base {
        Some(_) if base_frac > 0.0 && lens[0] > 0.0 => 1.0 - smoothstep(s / (base_frac * lens[0])),
        _ => 0.0,
    };
    for (k, &j) in ch.joints.iter().enumerate() {
        out.push(Influence {
            bone: j,
            weight: prof[k] * (1.0 - base_w),
        });
    }
    if let Some(b) = ch.base {
        if base_w > 0.0 {
            out.push(Influence {
                bone: b,
                weight: base_w,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn weight_other_shell(
    s: usize,
    role: ShellRole,
    wd: &Weld,
    shells: &Shells,
    rig: &Rig,
    opts: &AutoWeightsOptions,
    body: &SubMesh,
    body_w: &SkinWeights,
    bvh: &std::cell::OnceCell<Bvh>,
    teeth: (Point3, usize),
    out: &mut SkinWeights,
) -> ShellMethod {
    let bvh = || bvh.get_or_init(|| Bvh::new(&body.positions, &body.tris));
    let verts: Vec<u32> = {
        let mut v: Vec<u32> = shells
            .shell_tris(s)
            .iter()
            .flat_map(|&t| wd.tris[t as usize])
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let c = shell_centroid(s, wd, shells);
    let one = |j: u16| {
        [Influence {
            bone: j,
            weight: 1.0,
        }]
    };
    match role {
        ShellRole::Eye => {
            let e = rig
                .eyes
                .iter()
                .copied()
                .min_by(|&a, &b| {
                    length(sub(c, rig.pos[a as usize]))
                        .total_cmp(&length(sub(c, rig.pos[b as usize])))
                })
                .unwrap_or(0);
            for &v in &verts {
                set_row(out, v as usize, &one(e));
            }
            ShellMethod::Rigid
        }
        ShellRole::Teeth => {
            let (Some(head), Some(jaw)) = (rig.head, rig.jaw) else {
                return closest_point_shell(&verts, wd, body, body_w, bvh(), out);
            };
            // Upper rows go to Head, lower rows to Jaw. With several teeth
            // shells the mouth plane passes through their joint centroid
            // (normal = neck→head); a single shell holding both rows is split
            // per vertex at its own centroid.
            let up = match neck_of_head(rig) {
                Some(n) => sub(rig.pos[head as usize], n),
                None => sub(rig.pos[head as usize], rig.pos[jaw as usize]),
            };
            let (plane, count) = teeth;
            for &v in &verts {
                let p = wd.positions[v as usize];
                let side = if count <= 1 {
                    dot(sub(p, c), up)
                } else {
                    dot(sub(c, plane), up)
                };
                set_row(out, v as usize, &one(if side >= 0.0 { head } else { jaw }));
            }
            ShellMethod::Rigid
        }
        ShellRole::Tongue => {
            let Some(ch) = rig.tongues.first() else {
                return closest_point_shell(&verts, wd, body, body_w, bvh(), out);
            };
            let mut buf = Vec::new();
            for &v in &verts {
                buf.clear();
                chain_weights(ch, wd.positions[v as usize], opts.hair_blend, 0.3, &mut buf);
                set_row(out, v as usize, &buf);
            }
            ShellMethod::Chain
        }
        ShellRole::Hair => {
            let mut buf = Vec::new();
            let mut tmp = Vec::new();
            for &v in &verts {
                let p = wd.positions[v as usize];
                let mut d: Vec<(f32, usize)> = rig
                    .hair
                    .iter()
                    .enumerate()
                    .map(|(i, h)| (h.project(p).2.sqrt(), i))
                    .collect();
                d.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                buf.clear();
                let (d0, c0) = d[0];
                if d.len() > 1 && d[1].0 < 1.3 * d0 {
                    // Two chains about equally near: inverse-distance split.
                    let (d1, c1) = d[1];
                    let (a0, a1) = (1.0 / d0.max(1e-9), 1.0 / d1.max(1e-9));
                    for (c, wgt) in [(c0, a0 / (a0 + a1)), (c1, a1 / (a0 + a1))] {
                        tmp.clear();
                        chain_weights(&rig.hair[c], p, opts.hair_blend, 0.3, &mut tmp);
                        buf.extend(tmp.iter().map(|i| Influence {
                            bone: i.bone,
                            weight: i.weight * wgt,
                        }));
                    }
                } else {
                    chain_weights(&rig.hair[c0], p, opts.hair_blend, 0.3, &mut buf);
                }
                set_row(out, v as usize, &buf);
            }
            ShellMethod::Chain
        }
        _ => closest_point_shell(&verts, wd, body, body_w, bvh(), out),
    }
}

/// Weights for the `Other` shells by [`super::transfer::transfer_weights_prepared`]
/// from the weighted body (design §4.4, §4.6), with hair, eye and tongue
/// joints excluded. Returns `(welded vertex, influences)`.
fn transfer_from_body(
    shell_ids: &[usize],
    wd: &Weld,
    shells: &Shells,
    rig: &Rig,
    opts: &AutoWeightsOptions,
    body: &SubMesh,
    body_w: &SkinWeights,
) -> Result<Vec<(u32, Vec<Influence>)>, WeightsError> {
    use super::api::SkinnedMeshRef;
    use super::transfer::{transfer_weights_prepared, TransferSource};
    let (rows, _) = finalize4(
        body_w,
        &FinalizeOptions {
            max_influences: 4,
            min_weight: opts.min_weight,
        },
    );
    let src_mesh = TriMeshRef::new(&body.positions, body.tris.as_flattened());
    let src = TransferSource::new(&SkinnedMeshRef {
        mesh: src_mesh,
        weights: &rows,
    })?;
    let tri_ids: Vec<u32> = shell_ids
        .iter()
        .flat_map(|&s| shells.shell_tris(s).iter().copied())
        .collect();
    let dst = extract(&wd.positions, &wd.tris, &tri_ids);
    let mut topts = opts.transfer.clone();
    // The garment shells are capped by `sleeve_hand_cap` below, once.
    topts.cuff_cap = None;
    for (j, r) in rig.roles.iter().enumerate() {
        if matches!(r, JointRole::Hair | JointRole::Eye | JointRole::Tongue)
            && !topts.exclude_joints.contains(&(j as u16))
        {
            topts.exclude_joints.push(j as u16);
        }
    }
    let (out, _) = transfer_weights_prepared(
        &src,
        &TriMeshRef::new(&dst.positions, dst.tris.as_flattened()),
        &topts,
    )?;
    Ok(out
        .weights
        .iter()
        .zip(&dst.vert_of)
        .map(|((j, w), &wv)| {
            let infl = (0..4)
                .filter(|&k| w[k] > 0.0)
                .map(|k| Influence {
                    bone: j[k],
                    weight: w[k],
                })
                .collect();
            (wv, infl)
        })
        .collect())
}

/// Sleeve cuffs (design §12): on transferred shells around a wrist, the
/// total weight of the hand and its fingers is capped at `cap`, the excess
/// going to the hand's parent joint (the forearm or its twist joint). The
/// transfer copies the hand weight of the skin under the cuff, so a cuff
/// would roll with the hand and shear under a forearm twist; cloth rests
/// on the wrist instead. The cap applies up to 10 % of the forearm length
/// past the wrist joint and fades out over the next 20 %, so a glove's
/// hand still follows the hand. `cap >= 1` disables it. Shared with the
/// transfer path ([`super::api::CuffCap`], design §15).
pub(super) fn cuff_cap(
    rows: &mut [(u32, Vec<Influence>)],
    pos: &[Point3],
    rig: &Rig,
    skel: &Skeleton,
    cap: f32,
) {
    if !(cap < 1.0) || rig.fingers.is_empty() {
        return;
    }
    let cap = cap.max(0.0);
    // Per hand: (hand joint, its parent, forearm start, hand joints).
    let mut hands: Vec<(u16, u16, Point3, Vec<u16>)> = Vec::new();
    for ch in &rig.fingers {
        let Some(h) = ch.base else { continue };
        let Some(par) = skel.bones.get(h as usize).and_then(|b| b.parent) else {
            continue;
        };
        // The forearm start: the first ancestor that is not a twist joint.
        let mut a = par;
        while rig.roles.get(a as usize) == Some(&JointRole::Twist) {
            match skel.bones[a as usize].parent {
                Some(p) => a = p,
                None => break,
            }
        }
        match hands.iter_mut().find(|x| x.0 == h) {
            Some(e) => e.3.extend(ch.joints.iter().copied()),
            None => {
                let mut js = vec![h];
                js.extend(ch.joints.iter().copied());
                hands.push((h, par, rig.pos[a as usize], js));
            }
        }
    }
    for (wv, row) in rows.iter_mut() {
        let p = pos[*wv as usize];
        for (h, par, a, js) in &hands {
            let share: f32 = row
                .iter()
                .filter(|i| js.contains(&i.bone))
                .map(|i| i.weight)
                .sum();
            if share <= cap {
                continue;
            }
            let b = rig.pos[*h as usize];
            let d = sub(b, *a);
            let l2 = dot(d, d);
            if l2 <= 0.0 {
                continue;
            }
            let t = dot(sub(p, *a), d) / l2;
            let lim = cap + (1.0 - cap) * smoothstep((t - 1.1) / 0.2);
            if share <= lim {
                continue;
            }
            let k = lim / share;
            let mut moved = 0.0;
            for i in row.iter_mut() {
                if js.contains(&i.bone) {
                    moved += i.weight * (1.0 - k);
                    i.weight *= k;
                }
            }
            row.push(Influence {
                bone: *par,
                weight: moved,
            });
        }
    }
}

/// Closest point on the body, barycentric blend of its corner weights.
fn closest_point_shell(
    verts: &[u32],
    wd: &Weld,
    body: &SubMesh,
    body_w: &SkinWeights,
    bvh: &Bvh,
    out: &mut SkinWeights,
) -> ShellMethod {
    let mut buf: Vec<Influence> = Vec::with_capacity(24);
    for &v in verts {
        let p = wd.positions[v as usize];
        let Some(hit) = bvh.closest_point(p, f32::INFINITY) else {
            continue;
        };
        buf.clear();
        let t = body.tris[hit.tri as usize];
        for k in 0..3 {
            for i in body_w.get(t[k] as usize) {
                buf.push(Influence {
                    bone: i.bone,
                    weight: i.weight * hit.bary[k],
                });
            }
        }
        set_row(out, v as usize, &buf);
    }
    ShellMethod::ClosestPoint
}

/// Area-weighted mean of the shell's rows, given to every vertex.
fn make_rigid(s: usize, wd: &Weld, shells: &Shells, w: &mut SkinWeights) {
    let mut acc: Vec<Influence> = Vec::new();
    let mut verts = Vec::new();
    for &t in shells.shell_tris(s) {
        let tri = wd.tris[t as usize];
        let p = tri.map(|v| wd.positions[v as usize]);
        let a = 0.5 * length(cross(sub(p[1], p[0]), sub(p[2], p[0]))) / 3.0 + 1e-20;
        for &v in &tri {
            verts.push(v);
            let row = w.get(v as usize);
            let sum: f32 = row.iter().map(|i| i.weight).sum::<f32>().max(1e-20);
            for i in row {
                if let Some(e) = acc.iter_mut().find(|e| e.bone == i.bone) {
                    e.weight += a * i.weight / sum;
                } else {
                    acc.push(Influence {
                        bone: i.bone,
                        weight: a * i.weight / sum,
                    });
                }
            }
        }
    }
    verts.sort_unstable();
    verts.dedup();
    for v in verts {
        set_row(w, v as usize, &acc);
    }
}

// ---------------------------------------------------------------- fallbacks

/// Nearest bone (by segment distance) as a full-weight row.
fn nearest_bone_row(p: Point3, rig: &Rig) -> Influences4 {
    // The first bone if no distance is below infinity (overflow, NaN).
    let mut best = (f32::INFINITY, rig.bones.first().map_or(0, |b| b.joint));
    for b in &rig.bones {
        let d = b.closest(p).1;
        if d < best.0 {
            best = (d, b.joint);
        }
    }
    ([best.1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
}

fn nearest_bone_rows(pos: &[Point3], rig: &Rig) -> Vec<Influences4> {
    pos.iter().map(|&p| nearest_bone_row(p, rig)).collect()
}

fn fill_empty(rows: &mut [Influences4], pos: &[Point3], rig: &Rig) {
    for (r, &p) in rows.iter_mut().zip(pos) {
        if !(r.1[0] > 0.0) {
            *r = nearest_bone_row(p, rig);
        }
    }
}

/// Row for an input vertex no welded triangle uses: the row of the nearest
/// corner of the closest welded triangle, else the nearest bone.
fn nearest_welded_row(
    p: Point3,
    wd: &Weld,
    bvh: Option<&Bvh>,
    rows: &[Influences4],
    rig: &Rig,
) -> Influences4 {
    if !p.iter().all(|c| c.is_finite()) || rows.is_empty() {
        return nearest_bone_row(p, rig);
    }
    let Some(hit) = bvh.and_then(|b| b.closest_point(p, f32::INFINITY)) else {
        return nearest_bone_row(p, rig);
    };
    let t = wd.tris[hit.tri as usize];
    let k = (0..3)
        .max_by(|&a, &b| hit.bary[a].total_cmp(&hit.bary[b]).then(b.cmp(&a)))
        .unwrap_or(0);
    rows[t[k] as usize]
}

/// Never-panic fallback of [`auto_weights`]: nearest deforming bone per
/// vertex, or joint 0 when the skeleton is unusable.
fn nearest_bone_fallback(pos: &[Point3], skel: &Skeleton) -> Vec<Influences4> {
    let ok = skel.validate().is_ok() && !skel.is_empty();
    let rig = if ok {
        Rig::new(skel, &default_roles(skel))
    } else {
        Rig::default()
    };
    pos.iter()
        .map(|&p| {
            if rig.bones.is_empty() || !p.iter().all(|c| c.is_finite()) {
                ([0; 4], [1.0, 0.0, 0.0, 0.0])
            } else {
                nearest_bone_row(p, &rig)
            }
        })
        .collect()
}

mod clavicle;
mod face;
mod hip;

#[cfg(test)]
mod tests;
