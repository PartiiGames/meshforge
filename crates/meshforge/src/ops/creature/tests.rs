use super::*;
use crate::anim::{Path, Target, Trs};
use crate::math::{cross, length, Mat4};
use crate::ops::creature_ranges::{DIAL, EAR_SIZE, EYE_SIZE, HEAD_SIZE, HEIGHT, TAIL_LENGTH};
use crate::skin::skin_positions;

/// The build with a small texture: same shape, faster.
fn quick(s: &AnimalSpec) -> AnimalOutput {
    build(s, 64).unwrap_or_else(|e| panic!("{s:?}: {e}"))
}

type Dial = (&'static str, fn(&mut AnimalSpec, f32), f32, f32);
const fn dial(name: &'static str, set: fn(&mut AnimalSpec, f32), r: (f64, f64)) -> Dial {
    (name, set, r.0 as f32, r.1 as f32)
}
const DIALS: [Dial; 12] = [
    dial("leg_length", |s, v| s.leg_length = v, DIAL),
    dial("body_length", |s, v| s.body_length = v, DIAL),
    dial("girth", |s, v| s.girth = v, DIAL),
    dial("chest_depth", |s, v| s.chest_depth = v, DIAL),
    dial("neck_length", |s, v| s.neck_length = v, DIAL),
    dial("muzzle_length", |s, v| s.muzzle_length = v, DIAL),
    dial("head_size", |s, v| s.head_size = v, HEAD_SIZE),
    dial("eye_size", |s, v| s.eye_size = v, EYE_SIZE),
    dial("ear_size", |s, v| s.ear_size = v, EAR_SIZE),
    dial("tail_length", |s, v| s.tail_length = v, TAIL_LENGTH),
    dial("tail_curl", |s, v| s.tail_curl = Some(v), DIAL),
    dial("height", |s, v| s.height = Some(v), HEIGHT),
];

/// Everything wrong with one mesh, as text (empty = fine).
fn mesh_faults(m: &Mesh, height: f32) -> Vec<String> {
    let mut bad = Vec::new();
    if let Err(e) = m.validate() {
        return vec![format!("{e:?}")];
    }
    if m.halfedge_slots() != 3 * m.num_faces() {
        bad.push("open edges or polygons".into());
    }
    let nl = m.attr(AttrDomain::Corner, crate::attr::NORMAL).and_then(|a| a.as_vec3()).expect("normals");
    let uv = m.attr(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2()).expect("uvs");
    let (mut flipped, mut thin, mut nan, mut off) = (0, 0, 0, 0);
    for f in m.faces() {
        let h: Vec<_> = m.face_halfedges(f).collect();
        let p: Vec<Vec3> = h.iter().map(|&h| m.position(m.from_vertex(h))).collect();
        nan += usize::from(!p.iter().flatten().all(|x| x.is_finite()));
        let c = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        thin += usize::from(length(c).is_nan() || length(c) / (height * height) <= 1e-9);
        let mut n = [0.0; 3];
        for &h in &h {
            let k = nl[h.index()];
            off += usize::from((dot(k, k) - 1.0).abs() > 1e-2 || !uv[h.index()].iter().all(|x| (-1e-4..=1.0001).contains(x)));
            n = add(n, k);
        }
        flipped += usize::from(dot(n, c) < 0.0);
    }
    for (what, n) in [("flipped", flipped), ("degenerate", thin), ("NaN", nan), ("bad normal or uv", off)] {
        if n > 0 {
            bad.push(format!("{n} {what}"));
        }
    }
    let w = m.skin_weights().expect("skinned");
    let sound = |i: &[Influence]| {
        let s: f32 = i.iter().map(|i| i.weight).sum();
        (1..=4).contains(&i.len()) && (s - 1.0).abs() < 1e-4 && i.iter().all(|i| i.weight > 0.0 && i.bone != 0)
    };
    let n = w.iter().filter(|(_, i)| !sound(i)).count();
    if n > 0 {
        bad.push(format!("{n} vertices with bad weights"));
    }
    bad
}

/// The triangles of the largest connected piece, and how many pieces.
fn piece_of(n: usize, tris: &[[u32; 3]]) -> (usize, Vec<[u32; 3]>) {
    let mut up: Vec<usize> = (0..n).collect();
    fn root(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    for t in tris {
        for k in 1..3 {
            let (a, b) = (root(&mut up, t[0] as usize), root(&mut up, t[k] as usize));
            up[a.max(b)] = a.min(b);
        }
    }
    let mut size = vec![0; n];
    tris.iter().for_each(|t| size[root(&mut up, t[0] as usize)] += 1);
    let big = (0..n).max_by_key(|&i| size[i]).expect("triangles");
    let tris = tris.iter().filter(|t| root(&mut up, t[0] as usize) == big).copied().collect();
    (size.iter().filter(|&&s| s > 0).count(), tris)
}

/// Lids: closed, facing out, over the eyeball at the edge and under the
/// skin at the rim, for every mix.
fn lid_faults(s: &AnimalSpec) -> Vec<String> {
    let l = layout::layout(&s.validated().unwrap().0);
    let Some(f) = &l.face else { return Vec::new() };
    let d = face::lids(&l, f);
    let mut bad = Vec::new();
    let flat: Vec<u32> = d.tris.iter().flatten().copied().collect();
    match Mesh::from_triangles(&d.pos, &flat) {
        Ok(m) if m.halfedge_slots() == 3 * m.num_faces() => {}
        _ => bad.push("lids are not closed".into()),
    }
    let p = |i: u32| d.pos[i as usize];
    // Rows 1 to 5 are seen; the way back under the skin is not.
    let volume: f32 = d.tris.iter().map(|t| dot(sub(p(t[0]), f.eye.0), cross(sub(p(t[1]), f.eye.0), sub(p(t[2]), f.eye.0)))).sum();
    if volume <= 0.0 {
        bad.push("lids are inside out".into());
    }
    let turned: Vec<_> = d.tris.iter().enumerate().filter(|(i, _)| (1..=5).contains(&(i / 48))).filter(|(_, t)| {
        let c = cross(sub(p(t[1]), p(t[0])), sub(p(t[2]), p(t[0])));
        dot(c, t.iter().fold([0.0; 3], |a, &i| add(a, d.nrm[i as usize]))) <= 0.0
    }).map(|(i, _)| i / 48).collect();
    if !turned.is_empty() {
        bad.push(format!("lid triangles turned over, rows {turned:?}"));
    }
    let skin = face::whole(&l);
    let n = d.pos.len() / 8;
    for (i, q) in d.pos.iter().enumerate() {
        let (r, h) = (length(sub(*q, f.eye.0)) / f.eye.1, skin.eval(*q) / f.eye.1);
        let ok = match i / n {
            0 => r < 0.97,
            1 | 2 => r > 1.0,
            3..=5 => r > 1.0 && h > -0.01,
            _ => h < -0.02,
        };
        if !ok {
            bad.push(format!("lid row {} corner {}: {r:.3} eye radii out, {h:.3} over the skin", i / n, i % n));
            break;
        }
    }
    bad
}

/// Triangles that face into the body they were made from: against the
/// surface normals at their corners and centre together (one alone can sit
/// on the other wall of a crease).
fn inside_out(s: &AnimalSpec, o: &AnimalOutput) -> Vec<String> {
    let l = layout::layout(&s.validated().unwrap().0);
    let mut bad = Vec::new();
    let mut n_bad = 0;
    // The skin; eyes and lids are pieces of their own.
    let tris = o.mesh.to_triangles();
    let (_, tris) = piece_of(o.mesh.vertex_slots(), &tris);
    for t in tris {
        let p = t.map(|i| scale(o.mesh.positions()[i as usize], 1.0 / l.unit));
        let c = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let mid = scale(add(add(p[0], p[1]), p[2]), 1.0 / 3.0);
        let n = [p[0], p[1], p[2], l.field.project(mid, 4, NORMAL_STEP)].iter().fold([0.0; 3], |s, &q| add(s, l.field.normal(q, NORMAL_STEP)));
        if length(c) > 2e-6 && dot(c, n) < 0.0 {
            n_bad += 1;
            if n_bad <= 2 {
                bad.push(format!("inside out at {mid:.3?} size {:.1e}", length(c)));
            }
        }
    }
    if n_bad > 2 {
        bad.push(format!("{n_bad} inside out in all"));
    }
    bad
}

fn faults(s: &AnimalSpec, o: &AnimalOutput) -> Vec<String> {
    let mut bad = mesh_faults(&o.mesh, o.height);
    let through = crate::ops::self_intersect::self_intersections(&o.mesh, usize::MAX);
    if !through.complete || through.within_shell > 0 {
        bad.push(format!("passes through itself: {through:?}"));
    }
    bad.extend(inside_out(s, o));
    bad.extend(lid_faults(s));
    let pieces = piece_of(o.mesh.vertex_slots(), &o.mesh.to_triangles()).0;
    if pieces != if layout::layout(&s.validated().unwrap().0).face.is_some() { 5 } else { 3 } {
        bad.push(format!("{pieces} pieces"));
    }
    bad.extend(mesh_faults(&o.far, o.height).iter().map(|f| format!("far: {f}")));
    let (n, f) = (o.mesh.num_faces(), o.far.num_faces());
    if n > NEAR_TRIANGLES || f > FAR_TRIANGLES || n < NEAR_TRIANGLES / 2 || f < FAR_TRIANGLES / 2 {
        bad.push(format!("{n} and {f} triangles"));
    }
    let low = o.mesh.positions().iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    if low.abs() > 0.012 * o.height {
        bad.push(format!("stands at {low}"));
    }
    for a in &o.actions {
        for c in &a.channels {
            if let Err(e) = c.curve.validate() {
                bad.push(format!("{}: {e:?}", a.name));
            }
        }
    }
    bad.extend(walk_faults(o));
    bad
}

/// Skinning matrices and joint positions at time `t` of a clip.
fn pose(o: &AnimalOutput, clip: &str, t: f32) -> (Vec<Mat4>, Vec<Vec3>) {
    let a = o.actions.iter().find(|a| a.name == clip).expect("clip");
    let mut trs = vec![Trs::IDENTITY; o.skeleton.len()];
    for c in &a.channels {
        let Target::Joint { joint, .. } = c.target else {
            panic!("a joint channel")
        };
        let mut v = [0.0f32; 4];
        c.curve.sample(t, c.path == Path::Rotation, &mut v[..c.path.width()]);
        if c.path == Path::Rotation {
            trs[joint].rotation = v;
        } else {
            trs[joint].translation = [v[0], v[1], v[2]];
        }
    }
    let local: Vec<Option<Mat4>> = trs.iter().map(|t| Some(t.to_mat4())).collect();
    let at = o.skeleton.pose_world(&local).iter().map(|m| [m[12], m[13], m[14]]).collect();
    (o.skeleton.skin_matrices(&local), at)
}

/// Planted feet move back at the stated speed and stay on the ground,
/// nothing sinks, no edge is torn long.
fn walk_faults(o: &AnimalOutput) -> Vec<String> {
    let mut bad = Vec::new();
    let secs = o.actions.iter().find(|a| a.name == "walk").expect("walk").duration();
    if o.walk_speed.is_nan() || o.walk_speed <= 0.05 * o.height {
        bad.push(format!("walk speed {}", o.walk_speed));
    }
    let n = 128;
    let frames: Vec<_> = (0..n).map(|i| pose(o, "walk", secs * i as f32 / n as f32)).collect();
    // The ground covered in one frame.
    let step = o.walk_speed * secs / n as f32;
    for (role, off) in [("hind_toes.L", 0.0f32), ("fore_toes.L", 0.25), ("hind_toes.R", 0.5), ("fore_toes.R", 0.75)] {
        let j = o.skeleton.find_role(role).expect("toe joint") as usize;
        let rest = o.skeleton.bones[j].bind[13];
        let (mut lift, mut slide) = (0.0f32, 0.0f32);
        // How far the planted foot has slid on the ground since it came down.
        let mut drift = [(f32::MAX, f32::MIN); 2];
        for i in 0..n {
            let u = i as f32 / n as f32 - off;
            let u = u - u.floor();
            if !(0.02..0.58).contains(&u) {
                continue;
            }
            let (a, b) = (frames[i].1[j], frames[(i + 1) % n].1[j]);
            lift = lift.max((a[1] - rest).abs());
            slide = slide.max(((b[2] - a[2]) + step).abs()).max((b[0] - a[0]).abs());
            for (d, v) in drift.iter_mut().zip([a[0], a[2] + o.walk_speed * secs * u]) {
                *d = (d.0.min(v), d.1.max(v));
            }
        }
        // A tenth of a frame's step, and a twentieth of the whole step.
        let drift = drift.iter().map(|d| d.1 - d.0).fold(0.0, f32::max);
        let whole = o.walk_speed * secs * 0.56;
        if lift > 0.006 * o.height || slide > 0.1 * step || drift > 0.05 * whole {
            bad.push(format!("{role}: planted foot lifts {lift}, slides {slide} of {step} per frame, {drift} of {whole} in all"));
        }
    }
    let rest = o.mesh.positions();
    let edges: Vec<(usize, usize, f32)> = (0..o.mesh.halfedge_slots())
        .map(|h| crate::HalfEdgeId(h as u32))
        .map(|h| (o.mesh.from_vertex(h).index(), o.mesh.to_vertex(h).index()))
        .map(|(a, b)| (a, b, length(sub(rest[a], rest[b]))))
        .collect();
    for i in (0..n).step_by(8) {
        let mut p = rest.to_vec();
        skin_positions(&mut p, o.mesh.skin_weights().expect("skinned"), &frames[i].0);
        let low = p.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        if low.is_nan() || low <= -0.035 * o.height {
            bad.push(format!("frame {i}: sinks to {low}"));
        }
        let torn: Vec<_> = edges.iter().filter(|&&(a, b, l)| length(sub(p[a], p[b])) > 3.0 * l + 0.03 * o.height).collect();
        if let Some(&&(a, b, l)) = torn.first() {
            let w = |v: usize| {
                let w = o.mesh.skin_weights().expect("skinned").get(v);
                let at = scale(rest[v], 1.0 / o.height);
                let w: Vec<_> = w.iter().map(|i| format!("{} {:.2}", o.skeleton.bones[i.bone as usize].name, i.weight)).collect();
                format!("{at:.3?} [{}]", w.join(", "))
            };
            let now = length(sub(p[a], p[b]));
            bad.push(format!("frame {i}: {} stretched edges, first {:.3} to {:.3}: {} - {}", torn.len(), l / o.height, now / o.height, w(a), w(b)));
        }
    }
    bad
}

/// Builds every spec and reports all faults at once.
fn check_all(specs: Vec<(String, AnimalSpec)>) {
    let mut out = String::new();
    for (what, s) in specs {
        let f = faults(&s, &quick(&s));
        if !f.is_empty() {
            out += &format!("{what}: {}\n", f.join("; "));
        }
    }
    assert!(out.is_empty(), "\n{out}");
}

#[test]
fn every_species_is_whole_and_walks() {
    check_all(Species::ALL.iter().map(|&s| (s.name().into(), AnimalSpec::new(s))).collect());
}

#[test]
fn every_dial_at_both_ends() {
    let mut v = Vec::new();
    for (i, (name, set, lo, hi)) in DIALS.iter().enumerate() {
        for (k, x) in [*lo, *hi].into_iter().enumerate() {
            let mut s = AnimalSpec::new(Species::ALL[(i + k) % 3]);
            set(&mut s, x);
            v.push((format!("{} {name} {x}", s.species.name()), s));
        }
    }
    if cfg!(debug_assertions) {
        v.truncate(4);
    }
    check_all(v);
}

/// The same for every species, with every ear shape too: 81 animals. In the
/// normal run each dial end meets one species, or it would take minutes.
#[test]
#[ignore = "slow: run it when a shape changes"]
fn every_dial_of_every_species() {
    let mut v = Vec::new();
    for &sp in Species::ALL {
        for (name, set, lo, hi) in &DIALS {
            for x in [*lo, *hi] {
                let mut s = AnimalSpec::new(sp);
                set(&mut s, x);
                v.push((format!("{} {name} {x}", sp.name()), s));
            }
        }
        for &ears in EarShape::ALL {
            let mut s = AnimalSpec::new(sp);
            s.ear_shape = Some(ears);
            v.push((format!("{} {} ears", sp.name(), ears.name()), s));
        }
    }
    assert_eq!(v.len(), 81);
    check_all(v);
}

/// One place where a mesh passes through itself.
struct Crossing {
    /// Middle of the place, and the joint that moves it most.
    at: Vec3,
    joint: String,
    /// The skin, not an eye's lids.
    skin: bool,
    pairs: usize,
    /// How far a corner is on the wrong side, at most, metres.
    depth: f32,
    /// Share of the directions in which nothing hides it (0: inside).
    open: f32,
}

/// Every place where a piece of `m` passes through itself. Eyes and lids are
/// pieces of their own that sit in the skin; those are not counted.
fn crossings(m: &Mesh, skeleton: &Skeleton, height: f32) -> Vec<Crossing> {
    use crate::ops::self_intersect::{pierce_point, self_intersections};
    let found = self_intersections(m, usize::MAX);
    assert!(found.complete);
    if found.within_shell == 0 {
        return Vec::new();
    }
    let shell = m.shell_ids().0;
    let faces_of = |s: u32| shell.iter().filter(|&&x| x == s).count();
    let tris: Vec<(u32, [usize; 3], [Vec3; 3])> = m.faces().map(|f| {
        let v: Vec<_> = m.face_vertices(f).collect();
        let v: [_; 3] = v.try_into().expect("triangles");
        (shell[f.index()], v.map(|v| v.index()), v.map(|v| m.position(v)))
    }).collect();
    let eps = f64::from(length(m.bounding_box().unwrap().size())) * 1e-5;
    let wide = |p: &[Vec3; 3]| p.map(|q| q.map(f64::from));
    // How far `b` reaches through the plane of `a`, on its shorter side.
    let past = |a: &[Vec3; 3], b: &[Vec3; 3]| {
        let n = cross(sub(a[1], a[0]), sub(a[2], a[0]));
        let d = b.map(|q| dot(n, sub(q, a[0])) / length(n));
        d.iter().fold(0.0f32, |m, x| m.max(*x)).min(d.iter().fold(0.0f32, |m, x| m.max(-x)))
    };
    let mut hits: Vec<(Vec3, f32, usize, u32)> = Vec::new();
    for (i, (sa, va, a)) in tris.iter().enumerate() {
        for (sb, vb, b) in &tris[i + 1..] {
            let apart = |k: usize| {
                a.iter().all(|p| b.iter().all(|q| p[k] < q[k])) || a.iter().all(|p| b.iter().all(|q| p[k] > q[k]))
            };
            if sa != sb || (0..3).any(apart) || va.iter().any(|v| vb.contains(v)) {
                continue;
            }
            let (wa, wb) = (wide(a), wide(b));
            if let Some(p) = pierce_point(wa, wb, eps).or_else(|| pierce_point(wb, wa, eps)) {
                hits.push((p.map(|x| x as f32), past(a, b).min(past(b, a)), va[0], *sa));
            }
        }
    }
    assert_eq!(hits.len(), found.within_shell);
    // Does a ray from `p` meet a triangle?
    let hidden = |p: Vec3, d: Vec3| {
        tris.iter().any(|(_, _, t)| {
            let (u, v) = (sub(t[1], t[0]), sub(t[2], t[0]));
            let h = cross(d, v);
            let det = dot(u, h);
            let s = sub(p, t[0]);
            let q = cross(s, u);
            let (x, y) = (dot(s, h) / det, dot(d, q) / det);
            det != 0.0 && x >= 0.0 && y >= 0.0 && x + y <= 1.0 && dot(v, q) / det > 2e-4 * height
        })
    };
    let mut out: Vec<(Vec3, Crossing)> = Vec::new();
    for (p, depth, v, piece) in hits {
        let n = 100;
        let open = (0..n).filter(|&i| {
            let y = 1.0 - (2 * i + 1) as f32 / n as f32;
            let (a, r) = (i as f32 * 2.399_963, (1.0 - y * y).sqrt());
            !hidden(p, [r * a.cos(), y, r * a.sin()])
        }).count() as f32 / n as f32;
        let skin = 2 * faces_of(piece) > tris.len();
        if let Some((_, c)) = out.iter_mut().find(|(q, c)| c.skin == skin && length(sub(*q, p)) < 0.03 * height) {
            c.pairs += 1;
            c.depth = c.depth.max(depth);
            c.open = c.open.max(open);
        } else {
            let w = m.skin_weights().expect("skinned").get(v);
            let w = w.iter().max_by(|a, b| a.weight.total_cmp(&b.weight)).expect("weights");
            let joint = skeleton.bones[w.bone as usize].name.clone();
            out.push((p, Crossing { at: p, joint, skin, pairs: 1, depth, open }));
        }
    }
    out.into_iter().map(|(_, c)| c).collect()
}

/// Each species as it comes, then with ears, eyes, head, legs and tail at
/// both ends of their dials: each end on one species, or on `every` one with
/// all dials, ear shapes and mixes.
fn reshaped(every: bool) -> Vec<(String, AnimalSpec)> {
    let mut v: Vec<_> = Species::ALL.iter().map(|&s| (s.name().to_string(), AnimalSpec::new(s))).collect();
    let moved = ["leg_length", "head_size", "eye_size", "ear_size", "tail_length", "tail_curl"];
    for (i, (name, set, lo, hi)) in DIALS.iter().enumerate() {
        for (k, x) in [*lo, *hi].into_iter().enumerate() {
            for (j, &sp) in Species::ALL.iter().enumerate() {
                if every || (moved.contains(name) && j == (i + k) % Species::ALL.len()) {
                    let mut s = AnimalSpec::new(sp);
                    set(&mut s, x);
                    v.push((format!("{} {name} {x}", sp.name()), s));
                }
            }
        }
    }
    for &sp in Species::ALL.iter().filter(|_| every) {
        for &ears in EarShape::ALL {
            let mut s = AnimalSpec::new(sp);
            s.ear_shape = Some(ears);
            v.push((format!("{} {} ears", sp.name(), ears.name()), s));
        }
        for high in [false, true] {
            let mut s = AnimalSpec::new(sp);
            for (_, set, lo, hi) in &DIALS[..11] {
                set(&mut s, if high { *hi } else { *lo });
            }
            v.push((format!("{} all high={high}", sp.name()), s));
        }
    }
    v
}

/// The far versions with a place that isn't quite hidden, and how many.
const FAR_SEEN: [(&str, usize); 5] = [
    ("fox muzzle_length 0", 2),
    ("fox eye_size 0.7", 1),
    ("fox tail_length 0.3", 1),
    ("dog head_size 1.6", 1),
    ("dog all high=true", 1),
];

/// The promise: a near version passes through itself nowhere, a far version
/// (simplified to a quarter) no worse than measured on the 90 animals of
/// `reshaped(true)`. There thin sheets around the eyes cross, all hidden but
/// those of [`FAR_SEEN`]: at most 17 places in one animal, 0.43% of the height
/// deep (0.59% in a fox's ear edge, one of `FAR_SEEN`). Returns what breaks it.
fn check_crossings(what: &str, s: &AnimalSpec, list: bool) -> String {
    let o = quick(s);
    let near = crossings(&o.mesh, &o.skeleton, o.height);
    let far = crossings(&o.far, &o.skeleton, o.height);
    for (which, all) in [("near", &near), ("far", &far)] {
        for c in all.iter().filter(|_| list) {
            println!(
                "CROSS {what} {which}: {} pairs, {}, near {} at {:.3?} m, {:.2} mm deep of {:.3} m, open {:.2}",
                c.pairs, if c.skin { "skin" } else { "lids" }, c.joint, c.at, 1000.0 * c.depth, o.height, c.open
            );
        }
    }
    let deep = far.iter().map(|c| c.depth / o.height).fold(0.0, f32::max);
    let seen = far.iter().filter(|c| c.open > 0.0).count();
    let sum = format!(
        "{what}: near {} places, far {} places, {seen} in the open, {:.2}% of the height deep",
        near.len(), far.len(), 100.0 * deep
    );
    println!("CROSS-SUM {sum}");
    let known = FAR_SEEN.iter().find(|(name, _)| *name == what).map(|x| x.1);
    let deepest = if known.is_some() { 0.0065 } else { 0.005 };
    if near.is_empty() && far.len() <= 20 && deep <= deepest && seen <= known.unwrap_or(0) {
        String::new()
    } else {
        sum + "\n"
    }
}

#[test]
fn far_versions_hardly_pass_through_themselves() {
    let mut v = reshaped(false);
    assert_eq!(v.len(), 15);
    v.extend(reshaped(true).into_iter().filter(|(what, _)| FAR_SEEN.iter().any(|(name, _)| name == what)));
    assert_eq!(v.len(), 15 + FAR_SEEN.len());
    if cfg!(debug_assertions) {
        v.truncate(2);
    }
    let out: String = v.iter().map(|(what, s)| check_crossings(what, s, false)).collect();
    assert!(out.is_empty(), "\n{out}");
}

/// All 90, and prints every place, for whoever mends the far versions.
#[test]
#[ignore = "about five minutes"]
fn where_animals_pass_through_themselves() {
    let v = reshaped(true);
    assert_eq!(v.len(), 90);
    let out: String = v.iter().map(|(what, s)| check_crossings(what, s, true)).collect();
    assert!(out.is_empty(), "\n{out}");
}

/// A dog's dark back is part of its pattern: gone at amount 0, tinted by
/// `coat2`, and the same when the default `coat2` is said outright.
#[test]
fn a_dogs_dark_back_follows_its_pattern() {
    let dog = AnimalSpec::new(Species::Dog);
    let l = layout::layout(&dog);
    // Added up over a few places high on the trunk, facing up.
    let at = |s: &AnimalSpec| {
        let y = l.mid[0] + 0.9 * (l.mid[1] - l.mid[0]);
        let c = coat::coat(s);
        [-0.3, -0.2, -0.1, 0.0, 0.1].iter().fold([0.0; 3], |sum, &z| {
            add(sum, coat2::skin_color(&l, &c, [0.0, y, z], [0.0, 1.0, 0.0], 1.0))
        })
    };
    let light = |c: [f32; 3]| c.iter().sum::<f32>();
    let with = |f: &dyn Fn(&mut AnimalSpec)| {
        let mut s = dog.clone();
        f(&mut s);
        at(&s)
    };
    let own = at(&dog);
    let plain = with(&|s| s.pattern = Some(CoatPattern::Solid));
    assert!(light(own) < 0.7 * light(plain), "{own:?} {plain:?}");
    assert_eq!(with(&|s| s.pattern_amount = 0.0), plain);
    let half = light(with(&|s| s.pattern_amount = 0.5));
    assert!(light(own) < half && half < light(plain));
    assert_eq!(with(&|s| s.coat2 = Some([0xf0, 0xe4, 0xd0])), own);
    let blue = with(&|s| s.coat2 = Some([0x20, 0x40, 0xd0]));
    assert!(blue[0] < 0.7 * own[0] && blue[2] == own[2], "{blue:?} {own:?}");
}

#[test]
fn all_dials_low_or_high() {
    let mut v = Vec::new();
    for &sp in Species::ALL {
        for high in [false, true] {
            let mut s = AnimalSpec::new(sp);
            for (_, set, lo, hi) in &DIALS[..11] {
                set(&mut s, if high { *hi } else { *lo });
            }
            v.push((format!("{} all high={high}", sp.name()), s));
        }
    }
    if cfg!(debug_assertions) {
        v.truncate(2);
    }
    check_all(v);
}

fn mixes(count: usize) -> Vec<(String, AnimalSpec)> {
    let mut x = 0x1234_5678u32;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    };
    let mut v = Vec::new();
    for i in 0..count {
        let mut s = AnimalSpec::new(Species::ALL[i % 3]);
        for (_, set, lo, hi) in &DIALS {
            // Half the draws sit on an end, where trouble is.
            let f = ((next() >> 8) as f32 / 16_777_216.0 * 2.0 - 0.5).clamp(0.0, 1.0);
            set(&mut s, lo + (hi - lo) * f);
        }
        s.ear_shape = Some(EarShape::ALL[next() as usize % EarShape::ALL.len()]);
        s.pattern = Some(CoatPattern::ALL[next() as usize % CoatPattern::ALL.len()]);
        s.seed = next();
        v.push((format!("mix {i} {}", s.species.name()), s));
    }
    v
}

#[test]
fn random_mixes() {
    check_all(mixes(if cfg!(debug_assertions) { 2 } else { 36 }));
}

/// A vertex that the builder has to copy keeps its place in both copies.
#[test]
fn copied_skin_vertices_keep_their_place() {
    let lens = Lens::new(&layout::layout(&AnimalSpec::new(Species::Dog)), 1.75);
    // Two tetrahedra that share the vertex 0.
    let a = [0.3f32, 0.4, 0.5];
    let mut pos = vec![a];
    for s in [1.0f32, -1.0] {
        pos.extend([[s, 0.0, 0.0], [0.0, s, 0.0], [0.0, 0.0, s]].map(|d| add(a, scale(d, 0.1))));
    }
    let tet = |[a, b, c, d]: [u32; 4]| [[a, c, b], [a, b, d], [b, c, d], [c, a, d]];
    let tris = [tet([0, 1, 2, 3]), tet([0, 5, 4, 6])].concat();
    let m = magnified(&lens, &pos, &tris).unwrap();
    assert_eq!(m.vertex_slots(), 8);
    let Some(AttrData::Vec3(rest)) = m.attr(AttrDomain::Vertex, "rest") else { panic!("rest") };
    assert_eq!(rest[..7], pos[..]);
    assert_eq!(rest[7], a);
    assert!((0..8).all(|v| m.positions()[v] == lens.apply(rest[v])));
}

/// Whether any animal has such a vertex: none of these does, nor did any of
/// the first 300, which take some ten minutes.
#[test]
fn skins_need_no_copied_vertices() {
    let mut copied = Vec::new();
    let all = mixes(if cfg!(debug_assertions) { 2 } else { 12 });
    for (i, (name, mut s)) in all.into_iter().enumerate() {
        s.version = 1 + (i / 3 % 2) as u32;
        let (s, _) = s.validated().unwrap();
        let l = layout::layout(&s);
        let soup = field::extract(&l.field, CELL);
        let (pos, tris) = largest_piece(soup.pos, soup.tris);
        let m = magnified(&Lens::new(&l, 1.75), &pos, &tris).unwrap();
        if m.vertex_slots() != pos.len() {
            copied.push(format!("{name}, version {}: {}", s.version, m.vertex_slots() - pos.len()));
        }
    }
    assert!(copied.is_empty(), "{copied:?}");
}

/// The horse is not on offer until this passes: tiny folds at the ear base,
/// mane and tail tips, and a few stretched edges in the walk.
#[test]
#[ignore = "the horse is not finished"]
fn horse_is_ready() {
    let mut v = vec![("horse".to_string(), AnimalSpec::new(Species::Horse))];
    for (name, set, lo, hi) in &DIALS {
        for x in [*lo, *hi] {
            let mut s = AnimalSpec::new(Species::Horse);
            set(&mut s, x);
            v.push((format!("horse {name} {x}"), s));
        }
    }
    check_all(v);
}

#[test]
fn roles_are_complete_and_placed() {
    let o = quick(&AnimalSpec::new(Species::Dog));
    let sk = &o.skeleton;
    let bone = |r: &str| &sk.bones[sk.find_role(r).unwrap_or_else(|| panic!("no {r}")) as usize];
    let parent = |r: &str| bone(r).parent.map(|p| sk.bones[p as usize].role.clone().expect("role"));
    let at = |r: &str| [bone(r).bind[12], bone(r).bind[13], bone(r).bind[14]];
    assert_eq!(parent("root"), None);
    assert_eq!(at("root"), [0.0; 3]);
    let mut want: Vec<(String, String)> = [("pelvis", "root"), ("spine.1", "pelvis"), ("tail.1", "pelvis"), ("neck.1", "spine.3"), ("head", "neck.2")]
        .map(|(a, b)| (a.into(), b.into()))
        .into();
    for s in ["L", "R"] {
        for (a, b) in [
            ("scapula", "spine.3"),
            ("shoulder", "scapula"),
            ("elbow", "shoulder"),
            ("wrist", "elbow"),
            ("fore_toes", "wrist"),
            ("hip", "pelvis"),
            ("knee", "hip"),
            ("ankle", "knee"),
            ("hind_toes", "ankle"),
            ("eye", "head"),
            ("ear", "head"),
        ] {
            let mid = ["spine.3", "pelvis", "head"].contains(&b);
            want.push((format!("{a}.{s}"), if mid { b.into() } else { format!("{b}.{s}") }));
        }
    }
    for (r, p) in &want {
        assert_eq!(parent(r).as_deref(), Some(p.as_str()), "{r}");
    }
    let mut seen: Vec<_> = sk.bones.iter().map(|b| b.role.clone().expect("role")).collect();
    let n = seen.len();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), n, "a role appears twice");
    // Left is +X, forward +Z, and the legs bend the way a dog's do.
    assert!(at("hip.L")[0] > 0.0 && at("hip.R")[0] < 0.0 && at("head")[2] > at("pelvis")[2]);
    assert!(at("knee.L")[2] > at("hip.L")[2] && at("ankle.L")[2] < at("knee.L")[2]);
    assert!(at("elbow.L")[2] < at("shoulder.L")[2]);
}

/// A walk whose feet cannot get to their place, and a skin or far version
/// that stays over its triangles, are said, not kept quiet.
#[test]
fn misses_are_warned_about() {
    let mut l = layout::layout(&AnimalSpec::new(Species::Dog));
    let sound = gait::clips(&l);
    assert!(sound.short < gait::REACHED, "{}", sound.short);
    assert_eq!(feet_miss(sound.short, l.unit), None);
    // A knee far below the ankle: however short the step, the leg cannot
    // fold up enough.
    let at = |l: &Layout, r: &str| l.joints.iter().position(|j| j.role == r).expect("joint");
    let (hip, knee, ankle) = (at(&l, "hip.L"), at(&l, "knee.L"), at(&l, "ankle.L"));
    let (h, a) = (l.joints[hip].pos, l.joints[ankle].pos);
    l.joints[knee].pos = add(h, scale(sub(a, h), 1.5));
    let broken = gait::clips(&l);
    assert!(broken.short >= gait::REACHED, "{}", broken.short);
    let w = feet_miss(broken.short, l.unit).expect("a warning");
    assert!(w.contains("feet miss") && w.contains("leg_length"), "{w}");
    assert!(feet_miss(f32::NAN, 1.0).is_some());

    assert_eq!(too_many("its far version", FAR_TRIANGLES, FAR_TRIANGLES), None);
    let w = too_many("its far version", FAR_TRIANGLES + 1, FAR_TRIANGLES).expect("a warning");
    assert!(w.contains("its far version has 2401 triangles") && w.contains("2400"), "{w}");
    // The ordinary animals miss nothing.
    for &sp in Species::ALL {
        assert_eq!(quick(&AnimalSpec::new(sp)).warnings, Vec::<String>::new(), "{}", sp.name());
    }
}

std::thread_local! {
    static MISSED: std::cell::Cell<(usize, usize, f32)> = const { std::cell::Cell::new((0, 0, 0.0)) };
}

/// See the other `missed`.
pub(super) fn missed() -> (usize, usize, f32) {
    MISSED.get()
}

/// `build` passes on what the helpers above say.
#[test]
fn build_warns_about_misses() {
    let dog = AnimalSpec::new(Species::Dog);
    for (miss, says) in [
        ((100_000, 0, 0.0), "the animal has 10"),
        ((0, 100_000, 0.0), "its far version has 10"),
        ((0, 0, 1.0), "feet miss their place"),
    ] {
        MISSED.set(miss);
        let w = quick(&dog).warnings;
        MISSED.set((0, 0, 0.0));
        assert!(w.len() == 1 && w[0].contains(says), "{miss:?}: {w:?}");
    }
}

#[test]
fn clamps_and_refuses() {
    for (name, set, lo, hi) in &DIALS {
        for (v, to) in [(f32::MAX, *hi), (-f32::MAX, *lo), (1e-45, *lo)] {
            let mut s = AnimalSpec::new(Species::Cat);
            set(&mut s, v);
            let (c, notes) = s.validated().unwrap();
            let mut want = AnimalSpec::new(Species::Cat);
            set(&mut want, v.clamp(*lo, *hi));
            assert_eq!(c, want, "{name} {to}");
            if v != v.clamp(*lo, *hi) {
                assert_eq!(notes.len(), 1, "{name}");
                assert!(notes[0].starts_with(name), "{notes:?}");
            }
        }
        for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut s = AnimalSpec::new(Species::Cat);
            set(&mut s, v);
            assert_eq!(s.validated().unwrap_err().field, *name);
        }
    }
    for v in [0, 3, u32::MAX] {
        let mut s = AnimalSpec::new(Species::Cat);
        s.version = v;
        assert_eq!(s.validated().unwrap_err().field, "version");
    }
    let e = Species::parse("species", "wolf").unwrap_err();
    assert!(e.expected.contains("dog, cat, fox") && !e.expected.contains("horse"), "{e:?}");
    for e in [Species::parse("species", "horse").unwrap_err(), animal(&AnimalSpec::new(Species::Horse)).unwrap_err()] {
        assert!(e.reason.contains("not available yet") && e.expected.contains("dog, cat, fox"), "{e:?}");
    }
    for bad in ["brown", "", "#", "#fff", "#12345g", "#1234567", "\u{e9}\u{e9}\u{e9}"] {
        assert!(parse_hex_color("coat", bad).is_err(), "{bad}");
    }
    assert_eq!(parse_hex_color("coat", "#0a0B0c").unwrap(), [10, 11, 12]);
}

#[test]
fn same_spec_same_bytes_and_the_seed_matters() {
    let mut s = AnimalSpec::new(Species::Cat);
    s.pattern = Some(CoatPattern::Patches);
    let (a, b) = (quick(&s), quick(&s));
    assert_eq!(a.texture_png, b.texture_png);
    assert_eq!(a.mesh.positions(), b.mesh.positions());
    assert_eq!(a.far.positions(), b.far.positions());
    assert_eq!(a.actions, b.actions);
    s.seed = u32::MAX;
    let c = quick(&s);
    assert_ne!(a.texture_png, c.texture_png);
    assert_eq!(a.mesh.positions(), c.mesh.positions());
}
