//! Slides, proportional turns, bridges and dissolves: faces with very many
//! corners, refusals, and random meshes (`PROPTEST_CASES` sets how many).

use super::*;
use crate::attr::{AttrData, AttrDomain, UV0};
use crate::ops::{bridge_chains, bridge_faces, bridge_loops, BridgeError, BridgeOptions};
use crate::skin::{Influence, SkinWeights};
use proptest::collection::vec;
use proptest::prelude::*;
use serde_json::Value;

fn run(s: &mut Session, cmd: &Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, &cmd);
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

fn mesh(s: &Session) -> &Mesh {
    &s.objects()[0].mesh
}

/// `cases` in the suite, `PROPTEST_CASES` when that is set.
fn config(cases: u32) -> ProptestConfig {
    let n = std::env::var("PROPTEST_CASES").ok();
    ProptestConfig {
        cases: n.and_then(|x| x.parse().ok()).unwrap_or(cases),
        max_global_rejects: 1 << 20,
        ..Default::default()
    }
}

// ----- faces with very many corners ------------------------------------

/// One face (`rows` 1) or two facing ones (`rows` 2) of `4096 * count + 2`
/// corners each, selected.
fn long_faces(count: u32, rows: u32) -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":2048,"ny":1,"size_x":2048,"size_y":1}),
    );
    let mut a =
        json!({"op":"array","object":"g","count":count,"offset":[2048,0,0],"merge_distance":0.001});
    if rows > 1 {
        a["count2"] = json!(rows);
        a["offset2"] = json!([0, 0, 1]);
    }
    ok(&mut s, a);
    ok(
        &mut s,
        json!({"op":"select","object":"g","select":{"all":true}}),
    );
    ok(&mut s, json!({"op":"dissolve","object":"g"}));
    assert_eq!(mesh(&s).num_faces(), rows as usize);
    s
}

fn slide_long(s: &mut Session) {
    let r = ok(
        s,
        json!({"op":"edge_slide","object":"g","factor":0.1,"reply":"full"}),
    );
    assert_eq!(r["moved_vertices"], mesh(s).num_vertices(), "{r}");
}

fn bridge_long(s: &mut Session) {
    let n = mesh(s).num_vertices() / 2;
    ok(
        s,
        json!({"op":"bridge","object":"g","cuts":1,"interpolation":"surface"}),
    );
    // A band of two rows round the outline.
    assert!(mesh(s).num_faces() >= 2 * n);
}

/// 397,314 corners: walking the face once per vertex takes 1.6e11 steps
/// (minutes), once in all takes no time.
#[test]
fn slides_a_face_of_400_000_corners() {
    slide_long(&mut long_faces(97, 1));
}

#[test]
fn bridges_faces_of_100_000_corners() {
    bridge_long(&mut long_faces(24, 2));
}

/// A flat face with `100 * count` notches, a quad across the mouth of each:
/// quad and face touch on two sides of a hole, so none of them merges.
fn notches(count: u32) -> Session {
    let n = 100 * count;
    let w = (3 * n) as f32;
    let mut p = vec![[0.0, 0.0, 0.0], [w, 0.0, 0.0]];
    let mut faces = vec![Vec::new()];
    for i in (0..n).rev() {
        let (b, x) = (p.len() as u32, (3 * i) as f32);
        for (dx, y) in [
            (2.0, 2.0),
            (2.0, 1.5),
            (2.0, 1.0),
            (1.0, 1.0),
            (1.0, 1.5),
            (1.0, 2.0),
        ] {
            p.push([x + dx, y, 0.0]);
        }
        faces.push(vec![b + 4, b + 1, b, b + 5]);
    }
    faces[0] = (0..p.len() as u32).collect();
    session_of(&Mesh::from_polygons(&p, &faces).unwrap())
}

fn limited_long(s: &mut Session) {
    let n = mesh(s).num_faces();
    ok(s, json!({"op":"limited_dissolve","object":"g"}));
    assert_eq!(mesh(s).num_faces(), n);
}

/// Times all at 6, 12 and 24 copies (release, `--ignored --nocapture`).
#[test]
#[ignore]
fn long_face_growth() {
    type Case = (&'static str, fn(u32) -> Session, fn(&mut Session));
    let cases: [Case; 3] = [
        ("slide", |n| long_faces(n, 1), slide_long),
        ("bridge", |n| long_faces(n, 2), bridge_long),
        ("limited_dissolve", |n| notches(4 * n), limited_long),
    ];
    for (what, make, go) in cases {
        let best = |count: u32| {
            let s = make(count);
            (0..3)
                .map(|_| {
                    let mut s = Session {
                        objects: s.objects.clone(),
                        ..Session::new()
                    };
                    let t = std::time::Instant::now();
                    go(&mut s);
                    t.elapsed().as_secs_f64() * 1e3
                })
                .fold(f64::INFINITY, f64::min)
        };
        let t = [6, 12, 24].map(best);
        println!(
            "GROWTH {what}: {:.1} {:.1} {:.1} ms at 6, 12, 24 copies: x{:.2}, x{:.2}",
            t[0],
            t[1],
            t[2],
            t[1] / t[0],
            t[2] / t[1]
        );
    }
}

// ----- turns above 180 degrees -----------------------------------------

/// Turns vertex 12 (the origin) of a 4 x 4 grid; vertex 13 at (1, 0, 0)
/// follows at half weight. Returns where it goes.
fn half_turn(deg: [f32; 3]) -> [f32; 3] {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":4,"ny":4,"size_x":4,"size_y":4}),
    );
    ok(
        &mut s,
        json!({"op":"transform","object":"g","vertices":[12],"rotate_deg":deg,"pivot":"origin","proportional":{"radius":2,"falloff":"linear"}}),
    );
    mesh(&s).position(VertId::new(13))
}

#[test]
fn half_weight_turns_by_half_the_angle() {
    let h = std::f32::consts::FRAC_1_SQRT_2;
    for (deg, want) in [
        ([0.0, 0.0, 90.0], [h, h, 0.0]),
        ([0.0, 0.0, 180.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, 270.0], [-h, h, 0.0]),
        ([0.0, 0.0, -270.0], [-h, -h, 0.0]),
        ([0.0, 0.0, 360.0], [-1.0, 0.0, 0.0]),
        ([0.0, 0.0, 450.0], [-h, -h, 0.0]),
        ([0.0, 0.0, 720.0], [1.0, 0.0, 0.0]),
        ([0.0, 270.0, 0.0], [-h, 0.0, -h]),
    ] {
        let p = half_turn(deg);
        assert!(
            (0..3).all(|k| (p[k] - want[k]).abs() < 1e-5),
            "{deg:?}: {p:?}, not {want:?}"
        );
    }
}

/// Each angle counts by the weight, then X, Y, Z in turn: no jump when a
/// second angle is not quite 0.
#[test]
fn several_axes_follow_one_rule() {
    let p = half_turn([0.0, 90.0, 270.0]);
    // (1,0,0) turned 45 about Y is (h, 0, -h); 135 about Z then.
    let h = std::f32::consts::FRAC_1_SQRT_2;
    let want = [-0.5, 0.5, -h];
    assert!((0..3).all(|k| (p[k] - want[k]).abs() < 1e-5), "{p:?}");
    let (a, b) = (half_turn([0.0, 0.0, 270.0]), half_turn([0.001, 0.0, 270.0]));
    assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-4), "{a:?} {b:?}");
}

// ----- warnings and budgets --------------------------------------------

/// A border vertex that cannot merge counts once in the warning, not once
/// for its faces and once for itself, nor once per mention.
#[test]
fn a_border_vertex_that_stays_counts_once() {
    // Two faces around vertex 0 that also touch at vertex 3, round a hole.
    let mut m = Mesh::new();
    for p in [
        [0.0, 0.0],
        [0.0, 1.0],
        [-0.5, 1.5],
        [0.0, 2.0],
        [-2.0, 1.0],
        [2.0, 1.0],
        [0.5, 1.5],
    ] {
        m.add_vertex([p[0], p[1], 0.0]);
    }
    for f in [[0, 1, 2, 3, 4], [1, 0, 5, 3, 6]] {
        m.add_face(&f.map(VertId::new)).unwrap();
    }
    m.validate().unwrap();
    let m0 = m.clone();
    let v = VertId::new(0);
    let r = crate::ops::dissolve_verts(&mut m, &[v, v]);
    assert_eq!((r.skipped, r.removed_vertices), (1, 0), "{r:?}");
    assert_eq!(m, m0);
    // All eight inner border vertices of 3 x 3 faces: a ring that stays.
    let mut m = Mesh::grid(3, 3, 3.0, 3.0);
    let vs = [1, 2, 4, 7, 8, 11, 13, 14].map(VertId::new);
    let r = crate::ops::dissolve_verts(&mut m, &vs);
    assert_eq!((r.skipped, r.removed_vertices), (8, 0), "{r:?}");
}

/// Only the chosen runs count, not every border of the object.
#[test]
fn a_short_bridge_on_long_borders_fits_the_budget() {
    let mut s = Session::with_options(SessionOptions {
        max_faces: 5_000,
        ..Default::default()
    });
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":500,"ny":2}),
    );
    // The two ends of the strip, two edges each.
    let b =
        |cuts: u32| json!({"op":"bridge","object":"g","chains":[[0,1002],[500,1502]],"cuts":cuts});
    let c: Command = serde_json::from_value(b(20)).unwrap();
    assert_eq!(s.predict_faces(&c), Some(1000 + 2 * 21));
    ok(&mut s, b(20));
    assert_eq!(mesh(&s).num_faces(), 1000 + 2 * 21);
    ok(&mut s, json!({"op":"undo"}));
    // A long one is still refused.
    let out = run(
        &mut s,
        &json!({"op":"bridge","object":"g","chains":[[0,400],[1002,1402]],"cuts":20}),
    );
    assert_eq!(out["error"]["code"], "budget_exceeded", "{out}");
}

/// A refusal after faces were taken out puts back the same mesh: ids,
/// seams, sharp edges, UVs.
#[test]
fn a_refused_bridge_leaves_the_mesh_as_it_was() {
    let mut m = Mesh::grid(6, 4, 6.0, 4.0);
    let es: Vec<crate::EdgeId> = m.edges().collect();
    for &e in &es {
        m.set_seam(e, e.raw() % 2 == 0);
        m.set_sharp(e, e.raw() % 3 == 0);
    }
    let m0 = m.clone();
    let weld = BridgeOptions {
        merge: Some(0.5),
        ..Default::default()
    };
    // Faces 7 and 8 against face 10: 6 corners and 4.
    let fs = [7, 8, 10].map(FaceId::new);
    assert_eq!(
        bridge_faces(&mut m, &fs, &weld),
        Err(crate::ops::BridgeError::MergeCounts(6, 4))
    );
    assert_eq!(m, m0);
    // Two holes one face apart: some ways to pair them give the band edges
    // that are there already.
    let fs = [7, 9].map(FaceId::new);
    let mut refused = 0;
    for merge in [None, Some(0.5)] {
        for twist in 0..4 {
            let mut m = m0.clone();
            let o = BridgeOptions {
                merge,
                twist,
                ..Default::default()
            };
            if let Err(e) = bridge_faces(&mut m, &fs, &o) {
                assert_eq!(e, crate::ops::BridgeError::Topology);
                assert_eq!(m, m0, "merge {merge:?}, twist {twist}");
                refused += 1;
            }
        }
    }
    assert!(refused >= 2, "{refused}");
}

// ----- random meshes ---------------------------------------------------

/// Appends an `nx` x `ny` sheet of quads or triangles, its vertices moved by
/// up to 0.2 (`jit`, in hundredths).
fn sheet(
    pos: &mut Vec<[f32; 3]>,
    faces: &mut Vec<Vec<u32>>,
    [nx, ny]: [u32; 2],
    tri: bool,
    jit: &[(i8, i8, i8)],
    z: f32,
) {
    let (b, k) = (pos.len() as u32, nx + 1);
    for j in 0..=ny {
        for i in 0..=nx {
            let d = jit[(j * k + i) as usize % jit.len()];
            let d = [d.0, d.1, d.2].map(|x| x as f32 * 0.01);
            pos.push([i as f32 + d[0], j as f32 + d[1], z + d[2]]);
        }
    }
    for j in 0..ny {
        for i in 0..nx {
            let q = [
                j * k + i,
                j * k + i + 1,
                (j + 1) * k + i + 1,
                (j + 1) * k + i,
            ]
            .map(|v| v + b);
            if tri {
                faces.push(vec![q[0], q[1], q[2]]);
                faces.push(vec![q[0], q[2], q[3]]);
            } else {
                faces.push(q.to_vec());
            }
        }
    }
}

fn set_uvs(m: &mut Mesh, f: impl Fn(&Mesh, crate::HalfEdgeId) -> [f32; 2]) {
    let uv: Vec<[f32; 2]> = (0..m.halfedge_slots() as u32)
        .map(|h| match crate::HalfEdgeId::new(h) {
            h if m.is_halfedge_alive(h) => f(m, h),
            _ => [0.0; 2],
        })
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
        .unwrap();
}

fn set_weights(m: &mut Mesh, bones: &[u8]) {
    let mut w = SkinWeights::new(m.vertex_slots());
    for v in 0..m.vertex_slots() {
        let x = bones[v % bones.len()] as f32 / 255.0;
        let i = |bone: usize, weight: f32| Influence {
            bone: (bone % 5) as u16,
            weight,
        };
        w.set(v, &[i(v, x), i(v + 1, 1.0 - x)]).unwrap();
    }
    m.set_skin_weights(w).unwrap();
}

fn session_of(m: &Mesh) -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g"}),
    );
    s.obj_mut(0).mesh = m.clone();
    s
}

fn weights_sum_to_one(m: &Mesh) {
    for (v, i) in m.skin_weights().unwrap().iter() {
        let s: f32 = i.iter().map(|x| x.weight).sum();
        assert!((s - 1.0).abs() < 1e-5, "vertex {v}: {i:?}");
    }
}

fn same_topology(a: &Mesh, b: &Mesh) {
    assert_eq!((&a.he, &a.f_he, &a.v_he), (&b.he, &b.f_he, &b.v_he));
}

/// A path over the sheet's edges that meets no vertex twice (closed if it
/// comes back to its start), 1 to `turns.len()` edges long.
fn walk([nx, ny]: [u32; 2], tri: bool, start: u16, turns: &[u8]) -> Vec<u32> {
    let k = nx + 1;
    let at = |v: u32| ((v % k) as i32, (v / k) as i32);
    let mut path = vec![start as u32 % (k * (ny + 1))];
    for &t in turns {
        let (i, j) = at(path[path.len() - 1]);
        let d = [(1, 0), (0, 1), (-1, 0), (0, -1), (1, 1), (-1, -1)]
            [t as usize % if tri { 6 } else { 4 }];
        let (i, j) = (i + d.0, j + d.1);
        if i < 0 || j < 0 || i > nx as i32 || j > ny as i32 {
            continue;
        }
        let v = j as u32 * k + i as u32;
        if path.len() > 2 && v == path[0] {
            path.push(v);
            return path;
        }
        if !path.contains(&v) {
            path.push(v);
        }
    }
    if path.len() == 1 {
        let v = path[0];
        path.push(if at(v).0 < nx as i32 { v + 1 } else { v - 1 });
    }
    path
}

fn dir(m: &Mesh, a: u32, b: u32) -> f64 {
    let (p, q) = (m.position(VertId::new(a)), m.position(VertId::new(b)));
    libm::atan2((q[1] - p[1]) as f64, (q[0] - p[0]) as f64)
}

/// `v` on its way to `w`, `f` of it.
fn on_edge(m0: &Mesh, m: &Mesh, v: u32, w: u32, f: f32) {
    let (a, b, p) = (
        m0.position(VertId::new(v)),
        m0.position(VertId::new(w)),
        m.position(VertId::new(v)),
    );
    for k in 0..3 {
        let want = a[k] as f64 + f as f64 * (b[k] as f64 - a[k] as f64);
        assert!(
            (p[k] as f64 - want).abs() < 1e-5,
            "vertex {v} to {w} by {f}: {p:?}"
        );
    }
}

proptest! {
    #![proptest_config(config(96))]
    #[test]
    fn random_slides_keep_values_in_place(
        n in [2u32..7, 2u32..7], tri in any::<bool>(),
        jit in vec((-20i8..=20, -20i8..=20, Just(0i8)), 1..20),
        start in any::<u16>(), turns in vec(any::<u8>(), 1..14),
        seam in 0u32..8, bones in vec(any::<u8>(), 1..12),
        f in -100i32..=100, even in any::<bool>(), flipped in any::<bool>(),
    ) {
        let (mut pos, mut faces) = (Vec::new(), Vec::new());
        sheet(&mut pos, &mut faces, n, tri, &jit, 0.0);
        let mut m0 = Mesh::from_polygons(&pos, &faces).unwrap();
        // UV = position; right of a seam another island, twice as large.
        let per_col = if tri { 2 } else { 1 };
        let right = |m: &Mesh, h: crate::HalfEdgeId| {
            m.face(h).is_some_and(|x| x.raw() / per_col % n[0] >= seam)
        };
        let uv = |m: &Mesh, h: crate::HalfEdgeId| {
            let p = m.position(m.from_vertex(h));
            if right(m, h) { [10.0 + 2.0 * p[0], 2.0 * p[1]] } else { [p[0], p[1]] }
        };
        set_uvs(&mut m0, uv);
        set_weights(&mut m0, &bones);
        let f = f as f32 / 100.0;
        let path = walk(n, tri, start, &turns);
        let es: Vec<[u32; 2]> = path.windows(2).map(|w| [w[0], w[1]]).collect();
        let mut s = session_of(&m0);
        let check = |s: &Session, moving: &[u32]| {
            let m = mesh(s);
            m.validate().unwrap();
            same_topology(m, &m0);
            weights_sum_to_one(m);
            for v in (0..m.vertex_slots() as u32).filter(|v| !moving.contains(v)) {
                assert_eq!(m.position(VertId::new(v)), m0.position(VertId::new(v)));
                let w = |m: &Mesh| m.skin_weights().unwrap().get(v as usize).to_vec();
                assert_eq!(w(m), w(&m0));
            }
            let got = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
            for x in m.faces() {
                for h in m.face_halfedges(x) {
                    let (a, b) = (got[h.index()], uv(m, h));
                    assert!(
                        (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5,
                        "corner {h:?} at {:?}: {a:?}, not {b:?}", m.from_vertex(h)
                    );
                }
            }
        };
        ok(&mut s, json!({"op":"edge_slide","object":"g","edges":es,"factor":f,"even":even,"flipped":even && flipped}));
        check(&s, &path);
        if !even {
            // The side it goes to: left of the path for f > 0, unless the
            // whole path has nothing on its left.
            let open = es.iter().all(|e| {
                let h = m0.find_halfedge(VertId::new(e[0]), VertId::new(e[1])).unwrap();
                m0.is_boundary_halfedge(h)
            });
            let left = (f > 0.0) != open;
            let closed = path[0] == path[path.len() - 1];
            let k = path.len();
            for i in 0..k {
                let (u, v, w) = match i {
                    0 if closed => (path[k - 2], path[0], path[1]),
                    _ if i == 0 || i == k - 1 => continue,
                    _ => (path[i - 1], path[i], path[i + 1]),
                };
                let turn = |x: u32| (dir(&m0, v, x) - dir(&m0, v, w)).rem_euclid(std::f64::consts::TAU);
                let side: Vec<u32> = m0
                    .vertex_neighbors(VertId::new(v))
                    .map(|x| x.raw())
                    .filter(|&x| x != u && x != w && (turn(x) < turn(u)) == left)
                    .collect();
                if let [x] = side[..] {
                    on_edge(&m0, mesh(&s), v, x, f.abs());
                }
            }
        }
        ok(&mut s, json!({"op":"undo"}));
        prop_assert_eq!(mesh(&s), &m0);
        // Every other vertex of the path along its edge.
        let es: Vec<[u32; 2]> = es.into_iter().step_by(2).collect();
        ok(&mut s, json!({"op":"vertex_slide","object":"g","edges":es,"factor":f.abs()}));
        check(&s, &es.iter().map(|e| e[0]).collect::<Vec<_>>());
        for e in &es {
            on_edge(&m0, mesh(&s), e[0], e[1], f.abs());
        }
        ok(&mut s, json!({"op":"undo"}));
        prop_assert_eq!(mesh(&s), &m0);
    }
}

/// What `random_bridge` got from the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Refused,
    /// Refused with the band or weld half done, so it had to be taken back.
    TakenBack,
    Bridged,
    BridgedFaces,
    Welded,
}

/// One random bridge. `plan` 0 to 2 takes everything as drawn; the others
/// shape the input so that rare outcomes come up often: 3 welds two equal
/// outlines or runs, 4 and 5 bridge patches inside larger sheets, 6 and 7
/// two narrow holes (or patches) one cell apart, whose band would need the
/// edges that are there already.
#[derive(Clone, Debug)]
struct RandomBridge {
    plan: u8,
    n: [u32; 2],
    n2: [u32; 2],
    tri: bool,
    jit: Vec<(i8, i8, i8)>,
    holes: Vec<u16>,
    marks: Vec<u16>,
    bones: Vec<u8>,
    mode: u8,
    picks: [u16; 4],
    lens: [usize; 2],
    cuts: u32,
    curve: usize,
    shape: usize,
    twist: i32,
    smooth: u32,
    profile: i32,
    merge: u32,
}

prop_compose! {
    fn random_bridge_input()(
        plan in 0u8..8, n in [2u32..7, 2u32..6], n2 in [1u32..6, 1u32..6], tri in any::<bool>(),
        jit in vec((-20i8..=20, -20i8..=20, -20i8..=20), 1..20),
        holes in vec(any::<u16>(), 0..12), marks in vec(any::<u16>(), 0..12),
        bones in vec(any::<u8>(), 1..12),
        mode in 0u8..3, picks in [any::<u16>(), any::<u16>(), any::<u16>(), any::<u16>()],
        lens in [1usize..7, 1usize..7],
        cuts in 0u32..=8, curve in 0usize..3, shape in 0usize..7, twist in -3i32..=3,
        smooth in 0u32..=20, profile in -10i32..=10, merge in 0u32..12,
    ) -> RandomBridge {
        let mut b = RandomBridge {
            plan, n, n2, tri, jit, holes, marks, bones, mode, picks, lens, cuts, curve, shape,
            twist, smooth, profile, merge,
        };
        match plan {
            0..=2 => {}
            3 => {
                b.n2 = n;
                b.holes.clear();
                b.mode = mode.min(1);
                b.lens[1] = lens[0];
                b.merge = merge % 4;
            }
            4 | 5 => {
                b.n = n.map(|x| x + 2);
                b.n2 = n2.map(|x| x + 2);
                b.holes.truncate(2);
                b.mode = 2;
            }
            _ => {
                b.n = [n[0].max(5), n[1].max(4)];
                b.holes.clear();
                b.mode = if mode == 2 { 2 } else { 0 };
                if cuts % 2 == 0 {
                    b.cuts = 0;
                }
                if twist.abs() < 3 {
                    b.twist = 0;
                }
            }
        }
        b
    }
}

fn random_bridge(b: &RandomBridge) -> Result<Outcome, TestCaseError> {
    let RandomBridge {
        plan,
        n,
        n2,
        tri,
        mode,
        picks,
        lens,
        cuts,
        curve,
        shape,
        twist,
        smooth,
        profile,
        merge,
        ..
    } = *b;
    let (mut pos, mut faces) = (Vec::new(), Vec::new());
    sheet(&mut pos, &mut faces, n, tri, &b.jit, 0.0);
    let first = faces.len();
    sheet(&mut pos, &mut faces, n2, false, &b.jit, 1.0);
    let mut m0 = Mesh::from_polygons(&pos, &faces).unwrap();
    for &h in &b.holes {
        let _ = m0.delete_face(FaceId::new(h as u32 % faces.len() as u32), false);
    }
    // Plans 6 and 7: two inner patches of 1 x 2 cells, one cell apart; and
    // a vertex of each.
    let near = (plan > 5).then(|| {
        let (i, j) = (
            1 + picks[0] as u32 % (n[0] - 4),
            1 + picks[1] as u32 % (n[1] - 3),
        );
        [i, i + 2].map(|i| {
            let cells = [j * n[0] + i, (j + 1) * n[0] + i];
            let fs: Vec<FaceId> = if tri {
                cells
                    .iter()
                    .flat_map(|&c| [2 * c, 2 * c + 1])
                    .map(FaceId::new)
                    .collect()
            } else {
                cells.map(FaceId::new).to_vec()
            };
            (fs, j * (n[0] + 1) + i)
        })
    });
    if let (Some(near), true) = (&near, mode == 0) {
        for &f in near.iter().flat_map(|(fs, _)| fs) {
            m0.delete_face(f, false).unwrap();
        }
    }
    prop_assume!(m0.num_faces() > 1);
    set_uvs(&mut m0, |m, h| {
        let p = m.position(m.from_vertex(h));
        [p[0] + p[2], p[1]]
    });
    set_weights(&mut m0, &b.bones);
    let es: Vec<crate::EdgeId> = m0.edges().collect();
    for &e in &b.marks {
        m0.set_seam(es[e as usize % es.len()], true);
        m0.set_sharp(es[(e / 7) as usize % es.len()], true);
    }
    let name = |i: usize, l: &[&'static str]| l[i];
    let welds = merge < 4;
    let mut c = json!({
        "op":"bridge","object":"g",
        "interpolation": name(curve, &["linear", "path", "surface"]),
        "smoothness": smooth as f32 * 0.1, "profile": profile as f32 * 0.1,
        "profile_shape": name(shape, &["smooth", "sphere", "root", "inverse_square", "sharp", "linear", "constant"]),
    });
    if welds {
        c["merge"] = json!(true);
        c["merge_at"] = json!(merge as f32 / 3.0);
    } else {
        c["cuts"] = json!(cuts);
    }
    if mode != 1 {
        c["twist"] = json!(twist);
    }
    let opts = BridgeOptions {
        cuts: if welds { 0 } else { cuts },
        twist,
        curve: [
            crate::ops::BridgeCurve::Linear,
            crate::ops::BridgeCurve::Path,
            crate::ops::BridgeCurve::Surface,
        ][curve],
        smoothness: smooth as f32 * 0.1,
        profile: profile as f32 * 0.1,
        merge: welds.then_some(merge as f32 / 3.0),
        ..Default::default()
    };
    let mut lib = m0.clone();
    let loops = m0.boundary_loops();
    let pick = |i: usize| picks[i] as usize;
    let undone = crate::ops::rewind_undone();
    let r = if mode == 2 {
        // Two patches grown from two faces, off the borders if there are
        // such faces (others are refused before anything is changed).
        let inner = |f: FaceId| {
            m0.is_face_alive(f) && !m0.face_vertices(f).any(|v| m0.is_boundary_vertex(v))
        };
        let mut live: Vec<FaceId> = m0.faces().filter(|&f| inner(f)).collect();
        if live.len() < 2 {
            live = m0.faces().collect();
        }
        let mut fs: Vec<FaceId> = Vec::new();
        for k in 0..2 {
            // Plan 4: one patch on each sheet.
            let mine: Vec<FaceId> = live
                .iter()
                .copied()
                .filter(|f| plan != 4 || (f.index() < first) == (k == 0))
                .collect();
            let start = if mine.is_empty() { &live } else { &mine };
            let mut p = vec![start[pick(k) % start.len()]];
            let mut i = 0;
            while i < p.len() && p.len() < lens[k] {
                let near: Vec<FaceId> = m0
                    .face_halfedges(p[i])
                    .filter_map(|h| m0.face(h.twin()))
                    .collect();
                let new: Vec<FaceId> = near
                    .into_iter()
                    .filter(|f| live.contains(f) && !fs.contains(f) && !p.contains(f))
                    .collect();
                p.extend(new);
                i += 1;
            }
            p.truncate(lens[k]);
            fs.extend(p);
        }
        if let Some([a, b]) = &near {
            fs = [&a.0[..], &b.0].concat();
        }
        fs.sort_unstable();
        fs.dedup();
        c["faces"] = json!(fs.iter().map(|f| f.raw()).collect::<Vec<_>>());
        bridge_faces(&mut lib, &fs, &opts)
    } else {
        let run = |k: usize| -> Vec<crate::HalfEdgeId> {
            let l = match &near {
                // The hole at the vertex.
                Some(x) => loops
                    .iter()
                    .find(|l| l.iter().any(|&h| m0.from_vertex(h).raw() == x[k].1))
                    .unwrap(),
                None if plan == 3 => &loops[k],
                None => &loops[pick(k) % loops.len()],
            };
            (0..l.len())
                .map(|i| l[(i + pick(k + 2)) % l.len()])
                .collect()
        };
        let (a, b) = (run(0), run(1));
        let from = |h: crate::HalfEdgeId| m0.from_vertex(h).raw();
        if mode == 0 {
            c["loops"] = json!([from(a[0]), from(b[0])]);
            bridge_loops(&mut lib, a[0], b[0], &opts)
        } else {
            let cut = |l: &[crate::HalfEdgeId], n: usize| l[..n.min(l.len() - 1)].to_vec();
            let (a, b) = (cut(&a, lens[0]), cut(&b, lens[1]));
            let ends = |l: &[crate::HalfEdgeId]| -> Vec<u32> {
                let last = m0.to_vertex(l[l.len() - 1]).raw();
                l.iter().map(|&h| from(h)).chain([last]).collect()
            };
            c["chains"] = json!([ends(&a), ends(&b)]);
            bridge_chains(&mut lib, &a, &b, &opts)
        }
    };
    let outcome = match &r {
        Err(BridgeError::Topology) if crate::ops::rewind_undone() > undone => Outcome::TakenBack,
        Err(_) => Outcome::Refused,
        Ok(r) if r.merged > 0 => Outcome::Welded,
        Ok(_) if mode == 2 => Outcome::BridgedFaces,
        Ok(_) => Outcome::Bridged,
    };
    lib.validate().unwrap();
    weights_sum_to_one(&lib);
    if r.is_err() {
        prop_assert_eq!(&lib, &m0, "refused with {:?}", r);
    }
    let mut s = session_of(&m0);
    let cmd: Command = serde_json::from_value(c.clone()).unwrap();
    let most = s.predict_faces(&cmd);
    if run(&mut s, &c)["ok"] == true {
        let m = mesh(&s);
        m.validate().unwrap();
        weights_sum_to_one(m);
        for x in m.positions().iter().flatten() {
            prop_assert!(x.is_finite());
        }
        if !welds {
            let most = most.expect("a bridge has a budget");
            prop_assert!(
                m.num_faces() as u64 <= most,
                "{} faces, {} predicted",
                m.num_faces(),
                most
            );
            for v in m0.vertices() {
                // (Vertices inside the two patches go with them.)
                prop_assert!(m.is_vertex_alive(v) || mode == 2);
                prop_assert_eq!(m.position(v), m0.position(v));
            }
        }
        ok(&mut s, json!({"op":"undo"}));
    }
    prop_assert_eq!(mesh(&s), &m0);
    Ok(outcome)
}

proptest! {
    #![proptest_config(config(96))]
    #[test]
    fn random_bridges_stay_valid(b in random_bridge_input()) {
        random_bridge(&b)?;
    }
}

/// The same cases on every run (a fixed seed), so the outcomes they reach
/// can be asserted.
#[test]
fn random_bridges_reach_every_outcome() {
    use proptest::test_runner::{RngAlgorithm, TestRng, TestRunner};
    let rng = TestRng::deterministic_rng(RngAlgorithm::ChaCha);
    let config = config(96);
    let cases = config.cases as usize;
    let seen = std::cell::RefCell::new(Vec::new());
    TestRunner::new_with_rng(config, rng)
        .run(&random_bridge_input(), |b| {
            seen.borrow_mut().push((b.plan, random_bridge(&b)?));
            Ok(())
        })
        .unwrap();
    let seen = seen.into_inner();
    for o in [
        Outcome::Refused,
        Outcome::TakenBack,
        Outcome::Bridged,
        Outcome::BridgedFaces,
        Outcome::Welded,
    ] {
        let by: [usize; 8] =
            std::array::from_fn(|p| seen.iter().filter(|&&x| x == (p as u8, o)).count());
        let k: usize = by.iter().sum();
        println!("MIX {o:?}: {k} of {cases}, by plan {by:?}");
        assert!(k > 0, "no case reaches {o:?}");
    }
}
